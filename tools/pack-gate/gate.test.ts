import { test } from "bun:test";
import { resolve } from "node:path";
import { transition } from "../../contracts/actor-sdk-v1/transition.ts";
import { assert, assertEquals, assertRejects, assertThrows } from "../test-assert.ts";
import { build, digest, manifest } from "./build.ts";
import { preflight, readers } from "./preflight.ts";
import { FakeHost, loadWorker, replay } from "./replay.ts";
import samples from "../../actors/pack-example/tests/replay.json";
import stored from "../../actors/pack-example/tests/stored.json";

const dir = resolve("actors/pack-example");
const candidate = { name: stored.component, prefix: stored.prefix, contract: stored.active };

test("read-only manifest required before build", async () => {
  const valid = Bun.TOML.parse(await Bun.file(dir + "/actor.toml").text());
  assertEquals(manifest(valid), { name: stored.component, prefix: stored.prefix });
  for (const bad of [
    null,
    {},
    { ...valid, name: "../other" },
    { ...valid, capabilities: ["read", "deploy"] },
    { ...valid, receives: ["work"] },
  ])
    assertThrows(() => manifest(bad));
  await assertRejects(() => build("tools/pack-gate", "local"));
});

test("unchanged descriptor required even after multiple releases", async () => {
  const fits = await readers(dir, candidate.contract);
  assertEquals(preflight(candidate, stored, fits), { checked: 6, brokenParked: [] });
  for (const pin of ["active", "previous", "baseline", "previousHost"]) {
    assertThrows(
      () => preflight(candidate, { ...stored, [pin]: digest("different") }, fits),
      Error,
      pin,
    );
  }
  assertThrows(
    () =>
      preflight(
        candidate,
        { ...stored, rows: [{ kind: "parked", body: "x".repeat(1024 * 1024) }] },
        fits,
      ),
    Error,
    "oversized row",
  );
  for (const kind of ["state", "queued", "report", "openEffect", "wake", "other"]) {
    const error = assertThrows(() =>
      preflight(candidate, { ...stored, rows: [{ kind, body: "private-marker" }] }, fits),
    );
    assert(!error.message.includes("private-marker"));
  }
  assertEquals(preflight(candidate, { ...stored, rows: [{ kind: "parked", body: false }] }, fits), {
    checked: 1,
    brokenParked: [0],
  });
});

test("fake host advances on supplied time and commits proposed work only once", async () => {
  const host = new FakeHost("example:one", null);
  host.advanceClockAndFireWakes(8);
  const proposal = transition("example:one", 0, "op")
    .setState({ count: 1 })
    .scheduleWake({ atMs: 10, payload: "due" })
    .emitMessage({ recipient: "example:two", payload: 2 })
    .reserveEffect({ effectId: "one", class: "idempotent", payload: 3 })
    .build();
  assertThrows(() => host.commit({ ...proposal, expectedVersion: 1 }));
  assertEquals([host.snapshot.state, host.wakes, host.outbox, host.effects], [null, [], [], []]);
  host.commit(proposal);
  assert(host.commit(proposal).replay);
  assertEquals(host.snapshot.state, { count: 1 });
  assertEquals(
    host.effects.map((e) => e.outcome),
    ["not_sent"],
  );
  assertEquals(host.deliverPendingMessages(), proposal.messages);
  assertEquals(host.advanceClockAndFireWakes(9), []);
  assertEquals(host.advanceClockAndFireWakes(10), proposal.wakes);
  assertThrows(() => host.advanceClockAndFireWakes(9));
  const body: unknown = await host.request("next", { nowMs: 0 }).json();
  assertEquals(body, { snapshot: host.snapshot, op_id: "next", input: { nowMs: 10 } });
});

test("byte-stable v1 bundle answers fixed samples, including refusal", async () => {
  const first = await build(dir, "local");
  assertEquals(first, await build(dir, "local"));
  const fits = await readers(dir, first.contract);
  const dispatch = await loadWorker(first.source);
  assertEquals(await replay(first, samples, fits, dispatch), 3);
  await assertRejects(
    () => replay(first, samples, fits, async () => new Response("ok")),
    Error,
    "invalid_json",
  );
  await assertRejects(
    () => replay(first, samples, fits, async () => new Response(null, { status: 503 })),
    Error,
    "health",
  );
  await assertRejects(
    () => replay(first, { ...samples, turns: samples.turns.slice(0, 1) }, fits, dispatch),
    Error,
    "refusal",
  );
  await assertRejects(
    () =>
      replay(
        first,
        { ...samples, turns: samples.turns.map((t) => ({ ...t, expect: {} })) },
        fits,
        dispatch,
      ),
    Error,
    "replay differs",
  );
});

test("the gate selects known directories and never treats an arbitrary path as a pinned Pack", async () => {
  const { select } = await import("./layout.ts");
  const { pinnedDirectories, rebuild } = await import("./pinned.ts");
  const all = select("", "");
  assert(all.includes(dir));
  assertEquals(select(dir, "stored.json"), [dir]);
  assertThrows(() => select("", "stored.json"));
  assertThrows(() => select("tools/pack-gate", ""));
  await assertRejects(() => rebuild(dir), Error, "unknown pinned Pack");
  for (const pinned of pinnedDirectories) {
    assert(all.includes(pinned));
    assertEquals(select(pinned, ""), [pinned]);
    assertThrows(() => select(pinned, "stored.json"));
    await assertRejects(() => build(pinned, "local"));
  }
});
