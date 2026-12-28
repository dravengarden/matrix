import { expect, test } from "bun:test";
import { Both } from "./both.ts";
import { Matrix } from "./line.ts";
import { offered } from "./manage.ts";
import { inspect } from "./paths.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const row = (session: string, more: Json = {}): Json => ({
  session,
  provider: "codex",
  title: `Work ${session}`,
  created_ms: 1,
  changed_ms: 2,
  last: 0,
  activity: "idle",
  approvals: 0,
  questions: 0,
  queued: 0,
  start: { tag: "ready" },
  ...more,
});
const cut = (): Response => new Response("", { status: 502 });
const state = (more: Json): Response => Response.json({ gone: [], kept: [], ...more });
const gone = (...sessions: string[]): Json[] =>
  sessions.map((session) => ({ session, archived: false }));

/** A service with these rows, where these answers follow each other. */
function world(rows: Json[], replies: ((ask: Json) => Response)[] = [], offers: Json = { trash: true, delete_permanently: true, empty_trash: true }) {
  const asked: unknown[] = [];
  const told: Json[] = [];
  const service = new Service((path, init) => {
    const body = init.method === "POST" ? JSON.parse(String(init.body)) : undefined;
    if (path === "/v1/trash") {
      asked.push(body);
      return Promise.resolve(replies.shift()?.(body) ?? cut());
    }
    if (path === "/v1/transcript")
      return Promise.resolve(Response.json({ events: [], first: 0, last: 0 }));
    const found = rows.find((it) => it["session"] === body["session"]);
    if (body["tag"] === "list")
      return Promise.resolve(Response.json({ tag: "listing", sessions: rows }));
    return Promise.resolve(
      found === undefined ? cut() : Response.json({ tag: "record", summary: found, items: [] }),
    );
  });
  const line = new Matrix(service);
  const connect = (shelf: string[] = []) =>
    line.connect((message) => told.push(message), offers, shelf);
  const removed = () =>
    told.filter((it) => it["type"] === "session_removed").map((it) => it["session_id"]);
  const purge = (body: unknown, drafts?: Response) =>
    line.purge(body, () => Promise.resolve(drafts));
  return { line, asked, told, connect, removed, purge };
}
const trashed = (session: string, more: Json = {}): Json => row(session, { trashed_ms: 5, ...more });
const plan = (...ids: string[]): Json => ({
  folders: [],
  drafts: [],
  sessions: ids.map((id) => ({ id, expected_trashed_at_ms: 5 })),
});

test("a deleted session leaves the list only with the word of the service", async () => {
  const { purge, asked, connect, removed } = world(
    [trashed("n-a"), trashed("n-b")],
    [cut, () => state({ gone: gone("n-a", "n-child") })],
  );
  await connect();
  const reply = await purge(plan("n-a"));
  expect(reply.status).toBe(200);
  expect(await reply.json()).toEqual({ purged_drafts: [] });
  // The lost answer is asked for again with the very same question.
  const ask = { tag: "erase", sessions: [{ session: "n-a", since: 5 }] };
  expect(asked).toEqual([ask, ask]);
  expect(removed()).toEqual(["n-a", "n-child"]);

  const silent = world([trashed("n-a")], [cut, cut]);
  await silent.connect();
  const lost = await silent.purge(plan("n-a"));
  expect(lost.status).toBe(503);
  expect(await lost.json()).toEqual({
    error: "Not confirmed. Look at the Trash before you try again.",
  });
  expect(silent.removed()).toEqual([]);
});

test("what stays in Trash is named with its reason", async () => {
  const kept = [{ session: "n-b", reason: "an outcome is unknown, review it first" }];
  const { purge, connect, removed } = world(
    [trashed("n-a"), trashed("n-b")],
    [() => state({ gone: gone("n-a"), kept }), () => state({ kept })],
  );
  await connect();
  const part = await purge(plan("n-a", "n-b"));
  expect(part.status).toBe(409);
  expect(await part.json()).toEqual({
    error: '1 of 2 deleted. "Work n-b": an outcome is unknown, review it first.',
  });
  expect(removed()).toEqual(["n-a"]);
  const none = await purge(plan("n-b"));
  expect(await none.json()).toEqual({
    error: 'Nothing was deleted. "Work n-b": an outcome is unknown, review it first.',
  });
});

test("a long Trash goes in parts, and a cut ends it there", async () => {
  const ids = Array.from({ length: 80 }, (_, n) => `n-${String(n)}`);
  const all = (ask: Json): Response => {
    const { sessions } = ask as { sessions: { session: string }[] };
    return state({ gone: gone(...sessions.map((it) => it.session)) });
  };
  const { purge, asked, connect, removed } = world([], [all, cut, cut, all]);
  await connect();
  const reply = await purge(plan(...ids));
  expect(await reply.json()).toEqual({
    error: "32 of 80 deleted. Not confirmed. Look at the Trash before you try again.",
  });
  expect(asked).toHaveLength(3);
  expect(removed()).toHaveLength(32);
});

test("a plan with anything else deletes nothing", async () => {
  const { purge, asked, connect } = world([trashed("n-a")]);
  await connect();
  for (const more of [
    { drafts: [{ id: "d", expected_revision: 1, expected_trashed_at_ms: 5 }] },
    { folders: [{ id: "f" }] },
    { sessions: [{ id: "n-a" }] },
    { sessions: "n-a" },
  ])
    expect((await purge({ ...plan("n-a"), ...more })).ok).toBe(false);
  expect(asked).toEqual([]);
});

test("drafts of the library go first, all or none", async () => {
  const drafts = [{ id: "d", expected_revision: 1, expected_trashed_at_ms: 5 }];
  const kept = [{ session: "n-a", reason: "its worker is still ending, try again" }];
  const { purge, asked, connect } = world(
    [trashed("n-a")],
    [() => state({ kept }), () => state({ gone: gone("n-a") })],
  );
  await connect();
  const refused = Response.json({ error: "Trash changed" }, { status: 409 });
  const first = await purge({ ...plan("n-a"), drafts }, refused);
  expect(await first.json()).toEqual({ error: "Trash changed" });
  expect(asked).toEqual([]);
  const row = { id: "d", revision: 2, purged: true };
  const done = () => Response.json({ purged: ["d"], entries: [row] });
  const part = await purge({ ...plan("n-a"), drafts }, done());
  expect(await part.json()).toEqual({
    error: 'The drafts are deleted. "Work n-a": its worker is still ending, try again.',
  });
  const whole = await purge({ ...plan("n-a"), drafts }, done());
  expect(await whole.json()).toEqual({ purged_drafts: [row] });
  // Without sessions the service is not asked.
  expect((await purge({ ...plan(), drafts }, done())).ok).toBe(true);
  expect(asked).toHaveLength(2);
});

test("a deletion on another device arrives here, and a failed read is none", async () => {
  const rows = [row("n-a"), row("n-b")];
  const { line, asked, told, connect, removed } = world(rows, [
    () => state({ gone: gone("n-old") }),
    () => state({ gone: gone("n-b") }),
    () => state({}),
    () => state({ gone: gone("n-a") }),
  ]);
  await connect(["n-a", "n-old", "n-lost"]);
  expect(asked).toEqual([{ tag: "gone", sessions: ["n-old", "n-lost"] }]);
  expect(told[0]).toEqual({ type: "session_removed", session_id: "n-old" });
  rows.splice(1, 1);
  await line.changed("n-b");
  expect(removed()).toEqual(["n-old", "n-b"]);
  rows.splice(0, 1);
  await expect(line.changed("n-a")).rejects.toThrow();
  await line.refresh(new AbortController().signal);
  expect(removed()).toEqual(["n-old", "n-b", "n-a"]);

  // The joined list keeps the other missing row as unreachable.
  const saved = new Map<string, readonly Json[]>([
    ["new", [{ id: "n-old" }, { id: "n-lost" }]],
    ["old", []],
  ]);
  const shown: Json[] = [];
  const both = new Both(
    { read: (side) => saved.get(side), write: (side, list) => void saved.set(side, list) },
    (message) => shown.push(message),
  );
  both.deviceOnly([]);
  for (const message of told.slice(0, 2)) both.receive("new", message);
  both.receive("new", { type: "bootstrap_complete" });
  const list = shown.find((it) => it["type"] === "sessions")?.["sessions"];
  expect(list).toMatchObject([{ id: "n-a" }, { id: "n-b" }, { id: "n-lost", status: "exited" }]);
});

test("a copy keeps showing where its deleted source ended", async () => {
  const { line, asked, connect } = world(
    [row("n-c", { forked: { session: "n-b", before: 4 } })],
    [
      () => state({ gone: [{ session: "n-b", archived: true, forked: { session: "n-a", before: 3 } }] }),
      () => state({ gone: gone("n-a") }),
    ],
  );
  await connect();
  const hops = [
    { session_id: "n-b", before_seq: 4, parent_state: "purged", history_state: "archived" },
    { session_id: "n-a", before_seq: 3, parent_state: "purged", history_state: "unavailable" },
  ];
  expect(await line.lineage("n-c")).toMatchObject({ hops });
  expect(await line.lineage("n-c")).toMatchObject({ hops });
  expect(asked).toHaveLength(2);
  expect(await line.inherited("n-c", "n-b", 9)).toMatchObject({ session_id: "n-b", events: [] });
});

test("the waiting time is read and saved as the page knows it", async () => {
  const { line, asked } = world([], [
    () => state({ retention: { revision: 2, days: 30 } }),
    cut,
    () => state({ retention: { revision: 3, days: 7 } }),
    () => Response.json({ reason: "changed on another device" }, { status: 409 }),
    () => state({}),
  ]);
  const read = await line.trashWaits("d-1");
  expect(await read?.json()).toEqual({
    preferences: { revision: 2, values: { retention_days: 30 } },
    dataset: { dataset_id: "d-1" },
  });
  const wish = { operation: "o-1", scope: "trash", expected_revision: 2, changes: { retention_days: 7 } };
  const saved = await line.trashKeepFor(wish, "d-1");
  expect(await saved?.json()).toMatchObject({ preferences: { revision: 3 } });
  expect(asked.slice(1)).toEqual([
    { tag: "keep_for", operation: "o-1", revision: 2, days: 7 },
    { tag: "keep_for", operation: "o-1", revision: 2, days: 7 },
  ]);
  expect((await line.trashKeepFor(wish, "d-1"))?.status).toBe(409);
  expect((await line.trashKeepFor({ ...wish, changes: {} }, "d-1"))?.status).toBe(400);
  // A service that does not empty the Trash has no such time.
  expect(await line.trashWaits("d-1")).toBeUndefined();
});

test("deletion follows its offer, and one plan never names both sides", async () => {
  const on = { delete_permanently: true, empty_trash: true };
  expect(offered(on)).toMatchObject(on);
  expect(offered({})).not.toHaveProperty("delete_permanently");
  expect(offered(on, false)).not.toHaveProperty("delete_permanently");
  const { line, asked, connect } = world([], [], { trash: true });
  await connect(["n-lost"]);
  await expect(line.changed("n-lost")).rejects.toThrow();
  expect(asked).toEqual([]);
  const ask = (body: Json) =>
    inspect(
      new Request("https://fixture.invalid/api/trash/purge-plan", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(body),
      }),
    );
  expect(await ask(plan("n-a"))).toBe("new");
  expect(await ask(plan("sess-a"))).toBe("old");
  expect(await ask(plan("n-a", "sess-a"))).toBe("refused");
});
