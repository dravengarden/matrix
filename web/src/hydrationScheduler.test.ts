import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import { createPrefetchRunner, isFreshHydration, prefetchCandidates } from "./hydrationScheduler.ts";
import type { Status } from "./protocol.ts";

function session(id: string, status: Status = "running"): { id: string; status: Status } {
  return { id, status };
}

test("busy sessions come first, then the MRU newest first, without the active or hydrated ones", () => {
  assertEquals(
    prefetchCandidates({
      sessions: [
        session("a"),
        session("b", "busy"),
        session("c"),
        session("d", "busy"),
        session("e"),
      ],
      activeId: "d",
      recent: ["c", "a", "e", "d"],
      hydrated: new Set(["e"]),
      limit: 5,
    }),
    ["b", "a", "c"],
  );
});

test("candidates are capped and never name a session the Hub no longer lists", () => {
  assertEquals(
    prefetchCandidates({
      sessions: [session("a"), session("b"), session("c")],
      activeId: undefined,
      recent: ["gone", "a", "b", "c"],
      hydrated: new Set(),
      limit: 2,
    }),
    ["c", "b"],
  );
  assertEquals(
    prefetchCandidates({
      sessions: [session("a", "busy")],
      activeId: "a",
      recent: ["a"],
      hydrated: new Set(),
      limit: 5,
    }),
    [],
  );
});

test("idle sessions without a stored tail are read last, and only a few of them", () => {
  const base = { activeId: "open", recent: ["open", "seen"], hydrated: new Set(["open"]), limit: 15, capacity: 16 };
  const sessions = [
    session("open"), session("stored"), session("new"), session("seen"), session("busy", "busy"),
    { ...session("trashed"), trashed_at_ms: 1 }, { ...session("closing"), closing: true },
    { ...session("child"), parent_session_id: "open" }, session("older"),
  ];
  assertEquals(prefetchCandidates({ ...base, sessions, stored: new Set(["stored"]) }), ["busy", "seen", "new", "older"]);
  assertEquals(prefetchCandidates({ ...base, sessions }), ["busy", "seen"]);
  const many = Array.from({ length: 30 }, (_, n) => session(`idle-${String(n)}`));
  assertEquals(
    prefetchCandidates({ ...base, sessions: many, recent: [], stored: new Set() }),
    many.slice(0, 12).map(({ id }) => id),
  );
  // Later rounds of the same page do not walk on through the whole list.
  assertEquals(
    prefetchCandidates({
      ...base, sessions: many, recent: many.slice(0, 12).map(({ id }) => id),
      hydrated: new Set(many.slice(0, 12).map(({ id }) => id)), stored: new Set(),
    }),
    [],
  );
});

test("prefetch only fills free cache slots and never evicts a cached transcript", () => {
  // Eight busy sessions, six slots, one opened: the cache is already full of
  // hydrated transcripts, so no busy session may push another one out.
  const busy = ["a", "b", "c", "d", "e", "f", "g", "h"].map((id) => session(id, "busy"));
  assertEquals(
    prefetchCandidates({
      sessions: busy,
      activeId: "a",
      recent: ["b", "c", "d", "e", "f", "a"],
      hydrated: new Set(["a", "b", "c", "d", "e", "f"]),
      limit: 5,
      capacity: 6,
    }),
    [],
  );
  // Two free slots, one of them held for the not-yet-touched opened session.
  assertEquals(
    prefetchCandidates({
      sessions: busy,
      activeId: "a",
      recent: ["b", "c", "d", "e"],
      hydrated: new Set(["b", "c", "d", "e"]),
      limit: 5,
      capacity: 6,
    }),
    ["f"],
  );
  // A cached entry whose fetch failed retries in its own slot.
  assertEquals(
    prefetchCandidates({
      sessions: busy,
      activeId: "a",
      recent: ["b", "c", "d", "e", "f", "a"],
      hydrated: new Set(["a", "b", "c", "d", "e"]),
      limit: 5,
      capacity: 6,
    }),
    ["f"],
  );
});

test("the runner bounds concurrency, dedupes in-flight work and preempts on cancel", async () => {
  const started: string[] = [];
  const aborted: string[] = [];
  const resolvers = new Map<string, () => void>();
  const runner = createPrefetchRunner({
    concurrency: 2,
    start: (id) => {
      started.push(id);
      return new Promise<void>((resolve) => resolvers.set(id, resolve));
    },
    abort: (id) => aborted.push(id),
  });

  runner.schedule(["a", "b", "c"]);
  assertEquals(started, ["a", "b"]);
  assertEquals(runner.queued, ["c"]);

  // A re-schedule keeps in-flight fetches and replaces the queue.
  runner.schedule(["b", "d", "a"]);
  assertEquals(started, ["a", "b"]);
  assertEquals(runner.queued, ["d"]);

  resolvers.get("a")!();
  await Promise.resolve();
  await Promise.resolve();
  assertEquals(started, ["a", "b", "d"]);
  assertEquals(runner.inFlight.slice().sort(), ["b", "d"]);

  runner.cancel("d");
  assertEquals(aborted, ["b"], "the excepted fetch keeps running");
  assertEquals(runner.queued, []);
  runner.cancel();
  // Aborting an already aborted fetch again is harmless.
  assertEquals(aborted, ["b", "b", "d"]);
  resolvers.get("b")!();
  resolvers.get("d")!();
  await Promise.resolve();
  await Promise.resolve();
  assertEquals(started, ["a", "b", "d"], "a cancelled generation must not pump");

  runner.schedule(["e"]);
  assertEquals(started, ["a", "b", "d", "e"]);
});


test("a weak line reads one tail at a time and drops queued work immediately on a tap", async () => {
  let weak = true;
  const started: string[] = [];
  const aborted: string[] = [];
  const pending = new Map<string, () => void>();
  const runner = createPrefetchRunner({
    get concurrency() { return weak ? 1 : 2; },
    start(id) {
      started.push(id);
      return new Promise<void>((done) => pending.set(id, done));
    },
    abort(id) { aborted.push(id); },
  });
  runner.schedule(["last", "older", "oldest"]);
  assertEquals(started, ["last"]);
  pending.get("last")!();
  await Promise.resolve();
  await Promise.resolve();
  assertEquals(started, ["last", "older"]);
  runner.cancel();
  assertEquals(aborted, ["older"]);
  pending.get("older")!();
  await Promise.resolve();
  await Promise.resolve();
  assertEquals(started, ["last", "older"]);
  weak = false;
  runner.schedule(["a", "b"]);
  assertEquals(started.slice(-2), ["a", "b"]);
});

test("authoritative hydration freshness is bounded by generation, epoch, gap and age", () => {
  const stamp = { at: 100, generation: 2, epoch: 3, gap: 0 };
  assertEquals(isFreshHydration(stamp, { ...stamp, at: 101 }), true);
  for (const change of [{ generation: 3 }, { epoch: 4 }, { gap: 1 }, { at: 15_100 }]) {
    assertEquals(isFreshHydration(stamp, { ...stamp, ...change }), false);
  }
  assertEquals(isFreshHydration(undefined, stamp), false);
});

test("idle read-ahead follows creation time and never walks beyond its window on restart", () => {
  const sessions = Array.from({ length: 30 }, (_, i) => ({ ...session(String(i)), created_at_ms: i }));
  const base = { activeId: "29", sessions, recent: ["29"], hydrated: new Set(["29"]), limit: 15, capacity: 16 };
  const first = prefetchCandidates({ ...base, stored: new Set() });
  assertEquals(first, Array.from({ length: 11 }, (_, i) => String(28 - i)));
  assertEquals(prefetchCandidates({ ...base, stored: new Set(first) }), []);
  assertEquals(prefetchCandidates({ ...base, stored: new Set(), recent: ["closed"],
    sessions: [{ ...session("closed", "busy"), closing: true },
      { ...session("trash", "busy"), trashed_at_ms: 1 },
      { ...session("missing"), history_unavailable: "unavailable" }] }), []);
});
