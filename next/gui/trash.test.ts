import { expect, test } from "bun:test";
import { decodeSummary, Refusal } from "../crates/service/contract.generated.ts";
import { TrashView } from "./trash.ts";
import { Both } from "./both.ts";
import { Matrix } from "./line.ts";
import { offered } from "./manage.ts";
import { inspect } from "./paths.ts";
import { question } from "./question.ts";
import { Service } from "./service.ts";
import { learnDrafts } from "./trash.ts";
import { Library } from "./library.ts";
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

const ON = { trash: true, delete_permanently: true, empty_trash: true, draft_library: true };
/** A service with these rows, where these answers follow each other. */
function world(rows: Json[], replies: ((ask: Json) => Response)[] = [], offers: Json = ON, kept: [string, string][] = [], folders?: () => Json) {
  const asked: unknown[] = [];
  const told: Json[] = [];
  const commands: Json[] = [];
  const service = new Service((path, init) => {
    const body = init.method === "POST" ? JSON.parse(String(init.body)) : undefined;
    if (path === "/v1/folders" && folders) return Promise.resolve(Response.json(folders()));
    if (path === "/v1/trash") {
      asked.push(body);
      return Promise.resolve(replies.shift()?.(body) ?? cut());
    }
    if (path === "/v1/transcript")
      return Promise.resolve(Response.json({ events: [], first: 0, last: 0 }));
    const found = rows.find((it) => it["session"] === body["session"]);
    if (body["tag"] === "trash" || String(body["tag"]).startsWith("restore")) {
      commands.push(body);
      const { operation, session, tag } = body;
      const version = found?.["trash_version"];
      return Promise.resolve(
        Response.json({ tag: "stored", operation, session, ...(tag === "trash" && version !== undefined ? { trash_version: version } : {}) }),
      );
    }
    if (body["tag"] === "list")
      return Promise.resolve(Response.json({ tag: "listing", sessions: rows }));
    return Promise.resolve(
      found === undefined ? cut() : Response.json({ tag: "record", summary: found, items: [] }),
    );
  });
  const saved = new Map<string, string>(kept);
  const store = {
    getItem: (key: string) => saved.get(key) ?? null,
    setItem: (key: string, value: string) => void saved.set(key, value),
  };
  const line = new Matrix(service, store);
  const connect = (shelf: string[] = []) =>
    line.connect((message) => told.push(message), offers, shelf);
  const removed = () =>
    told.filter((it) => it["type"] === "session_removed").map((it) => it["session_id"]);
  /** The last row of this session as the page has it. */
  const shown = (id: string): Json | undefined =>
    told
      .flatMap((it) => (it["type"] === "sessions" ? (it["sessions"] as Json[]) : it["type"] === "session_updated" ? [it["session"] as Json] : []))
      .findLast((it) => it["id"] === id);
  const plan = (...ids: string[]): Json => ({
    folders: [],
    drafts: [],
    sessions: ids.map((id) => ({ id, expected_trashed_at_ms: shown(id)?.["trashed_at_ms"] ?? 0 })),
  });
  /** The person opens the confirmation and says yes to it. */
  const opens = (kind: "item" | "all" = "item") => question.opens(kind);
  const yes = (body: unknown) => {
    question.confirms();
    return line.purge(body);
  };
  const purge = (body: Json) => {
    const count = [body["sessions"], body["drafts"]].flat().length;
    opens(count === 1 ? "item" : "all");
    return yes(body);
  };
  return { line, asked, told, connect, removed, shown, plan, saved, commands, purge, opens, yes };
}
const trashed = (session: string, version: number, more: Json = {}): Json =>
  row(session, { trashed_ms: 5, trash_version: version, trash_content: version + 100, ...more });
const said = async (reply: Response): Promise<unknown> => [reply.status, await reply.json()];
const DRAFT = { id: "d", expected_revision: 1, expected_trashed_at_ms: 5 };
const drafts = (...revisions: number[]): void =>
  learnDrafts({ entries: revisions.map((revision) => ({ id: "d", revision, deleted: true, trashed_at_ms: 5 })), purged: [] });

test("a plan is what the person saw when the confirmation opened", async () => {
  for (const kind of ["item", "all"] as const) {
    const start = [trashed("n-a", 7), trashed("n-child", 8, { trash_root: 7, parent: "n-a" }), row("n-live")];
    // Whatever happens behind the open question: all of it stays.
    const news: [string, Json | undefined][] = [
      ["n-child", trashed("n-child", 8, { trash_root: 7, parent: "n-a", trash_content: 109 })],
      ["n-a", trashed("n-a", 7, { trash_content: 108 })],
      ["n-child", trashed("n-child", 9, { trash_root: 7, parent: "n-a" })],
      ["n-child", row("n-child", { parent: "n-a" })],
      ["n-a", trashed("n-a", 9)],
      ["n-late", trashed("n-late", 9, { trash_root: 7, parent: "n-a" })],
      ["n-child", trashed("n-child", 8, { trash_root: 7, parent: "n-a", trash_kept: true })],
    ];
    if (kind === "all") news.push(["n-late", trashed("n-late", 9)]);
    for (const [id, next] of news) {
      const rows = [...start];
      const it = world(rows, [() => state({ done: true, gone: gone("n-a", "n-child") })]);
      learnDrafts({ entries: [], purged: [] });
      await it.connect();
      const ids = kind === "all" ? ["n-a", "n-child"] : ["n-a"];
      it.opens(kind);
      const at = rows.findIndex((one) => one["session"] === id);
      rows.splice(at < 0 ? rows.length : at, at < 0 ? 0 : 1, ...(next === undefined ? [] : [next]));
      await it.line.changed(id);
      // The page names what its list holds by now. Asking again changes nothing.
      for (let press = 0; press < 2; press++) {
        const reply = await it.yes(it.plan(...ids));
        expect([reply.status, ((await reply.json()) as Json)["error"]]).toEqual([
          409,
          expect.stringContaining("The list changed since this question was opened. Nothing was deleted."),
        ]);
      }
      expect(it.asked).toEqual([]);
      if (next?.["trash_kept"] === true || next?.["trashed_ms"] === undefined) continue;
      // A new question shows the new list.
      it.opens(kind);
      expect((await it.yes(it.plan(...ids))).status).toBe(200);
      expect(it.asked).toHaveLength(1);
    }
  }
  // Without a question, without a yes, and with one yes for two plans.
  const it = world([trashed("n-a", 7), trashed("n-b", 8)], [() => state({ done: true, gone: gone("n-a") })]);
  await it.connect();
  it.opens();
  expect((await it.line.purge(it.plan("n-a"))).status).toBe(409);
  question.confirms();
  expect((await it.line.purge(it.plan("n-a", "n-b"))).status).toBe(409);
  expect((await it.line.purge(it.plan("n-a"))).status).toBe(409);
  expect(it.asked).toEqual([]);
  // One item asks only for itself. What else is in Trash may change.
  it.opens();
  await it.line.changed("n-b");
  expect((await it.yes(it.plan("n-a"))).status).toBe(200);
});

test("drafts count as they were when the confirmation opened", async () => {
  const it = world([trashed("n-a", 7)], [() => state({ done: true, gone: gone("n-a") })]);
  await it.connect();
  drafts(1);
  it.opens("all");
  drafts(2);
  const now = { ...it.plan("n-a"), drafts: [{ ...DRAFT, expected_revision: 2 }] };
  expect((await it.yes(now)).status).toBe(409);
  // One more, or one that is gone, is another list too.
  it.opens("all");
  drafts();
  expect((await it.yes(it.plan("n-a"))).status).toBe(409);
  expect(it.asked).toEqual([]);
  drafts(2);
  it.opens("all");
  expect((await it.yes({ ...now, drafts: [DRAFT] })).status).toBe(409);
  expect(it.asked).toEqual([]);
  it.opens("all");
  expect((await it.yes(now)).status).toBe(200);
  drafts();
});

test("what keeps one of them keeps all that go with it, also for the page", async () => {
  const rows = [
    trashed("n-a", 1, { trash_waited_ms: 9 }),
    trashed("n-child", 2, { trash_root: 1, parent: "n-a", trash_waited_ms: 9, trash_kept: true, trash_kept_reason: "an outcome is unknown" }),
    trashed("n-b", 3, { trash_waited_ms: 9 }),
  ];
  const { line, shown, connect } = world(rows);
  await connect();
  expect(shown("n-a")).toMatchObject({ trash_kept: true, trash_kept_reason: "Kept in Trash: an outcome is unknown." });
  expect(shown("n-child")).toMatchObject({ trash_kept: true });
  expect(shown("n-b")).not.toHaveProperty("trash_kept");
  // The other way round too: a kept parent keeps its child.
  rows.splice(0, 2, trashed("n-a", 1, { trash_waited_ms: 9, trash_kept: true }), trashed("n-child", 2, { trash_root: 1, parent: "n-a", trash_waited_ms: 9 }));
  const above = world([...rows]);
  await above.connect();
  expect(above.shown("n-child")).toMatchObject({ trash_kept: true });
  rows.splice(0, 1, trashed("n-a", 1, { trash_waited_ms: 9 }));
  // Without its offer nothing is deleted, so nothing counts down.
  const off = world(rows, [], { trash: true });
  await off.connect();
  expect(off.shown("n-b")).toMatchObject({ trash_kept: true, trash_kept_reason: expect.stringContaining("switched off") });
  expect((await off.purge(off.plan("n-b"))).status).toBe(409);
  expect(off.asked).toEqual([]);
  rows.splice(1, 1, trashed("n-child", 2, { trash_root: 1, parent: "n-a", trash_waited_ms: 9 }));
  await line.changed("n-child");
  expect(shown("n-a")).not.toHaveProperty("trash_kept");
});

test("a plan names each session with the move that was shown, and goes once", async () => {
  drafts(1);
  const { purge, plan, asked, connect, removed } = world(
    [trashed("n-a", 7), trashed("n-b", 8), trashed("n-c", 9)],
    [() => state({ done: true, gone: gone("n-a", "n-b"), drafts: [{ id: "d", revision: 2 }] })],
  );
  await connect();
  const reply = await purge({ ...plan("n-a", "n-b"), drafts: [DRAFT] });
  expect(await said(reply)).toEqual([200, { purged_drafts: [{ id: "d", revision: 2, purged: true }] }]);
  expect(asked).toEqual([
    {
      tag: "erase",
      operation: expect.stringMatching(/^t-/),
      sessions: [{ session: "n-a", version: 7, content: 107 }, { session: "n-b", version: 8, content: 108 }],
      drafts: [{ id: "d", revision: 1, trashed_ms: 5 }],
    },
  ]);
  expect(removed()).toEqual(["n-a", "n-b"]);
});

test("a lost answer is asked for by its receipt and never deletes again", async () => {
  for (const done of [true, false]) {
    const { purge, plan, asked, connect, removed } = world(
      [trashed("n-a", 7)],
      [cut, () => state({ done, gone: done ? gone("n-a") : [] })],
    );
    await connect();
    expect(await said(await purge(plan("n-a")))).toEqual(
      done ? [200, { purged_drafts: [] }] : [409, { error: "Nothing was deleted. Try again." }],
    );
    const operation = (asked[0] as Json)["operation"];
    expect(asked).toMatchObject([{ tag: "erase" }, { tag: "erased", operation }]);
    expect(removed()).toEqual(done ? ["n-a"] : []);
  }
});

test("without any answer nothing is said to be deleted", async () => {
  const { purge, plan, asked, connect, removed } = world([trashed("n-a", 7)]);
  await connect();
  const now = performance.now.bind(performance);
  let late = 0;
  performance.now = () => now() + (late += 1000);
  try {
    expect(await said(await purge(plan("n-a")))).toEqual([
      503,
      { error: "Not confirmed. Look at the Trash before you try again." },
    ]);
  } finally {
    performance.now = now;
  }
  expect(asked.filter((ask) => (ask as Json)["tag"] === "erase")).toHaveLength(1);
  expect(removed()).toEqual([]);
});

test("what stays is named, and then all of it stays", async () => {
  const kept = [{ session: "n-b", reason: "an outcome is unknown, review it first" }];
  drafts(1);
  const { purge, plan, connect, removed } = world(
    [trashed("n-a", 1), trashed("n-b", 2)],
    [
      () => state({ done: false, kept }),
      () => Response.json({ reason: "not accepted: a draft changed since Trash was opened. Nothing was deleted" }, { status: 409 }),
    ],
  );
  await connect();
  expect(await said(await purge(plan("n-a", "n-b")))).toEqual([
    409,
    { error: 'Nothing was deleted. "Work n-b": an outcome is unknown, review it first.' },
  ]);
  expect(await said(await purge({ ...plan("n-a"), drafts: [DRAFT] }))).toEqual([
    409,
    { error: "a draft changed since Trash was opened. Nothing was deleted" },
  ]);
  expect(removed()).toEqual([]);
});

test("a plan with anything that was not shown asks for nothing", async () => {
  const rows = [trashed("n-a", 7), trashed("n-b", 8), row("n-live")];
  const { line, purge, plan, shown, asked, connect } = world(rows);
  await connect();
  const before = plan("n-a");
  for (const more of [
    { folders: [{ id: "f" }] },
    { sessions: [{ id: "n-a" }] },
    { sessions: [{ id: "n-a", expected_trashed_at_ms: 6 }] },
    { sessions: [{ id: "n-live", expected_trashed_at_ms: 5 }] },
    { sessions: "n-a" },
    { drafts: ["d"] },
  ])
    expect((await purge({ ...before, ...more })).ok).toBe(false);
  // Restored and moved again elsewhere, even at the very same time.
  rows.splice(0, 1, trashed("n-a", 9));
  await line.changed("n-a");
  expect(shown("n-a")?.["trashed_at_ms"]).not.toBe(5);
  expect((await purge(before)).status).toBe(409);
  expect(asked).toEqual([]);
  const other = world([trashed("n-a", 7)], [], { ...ON, draft_library: false });
  await other.connect();
  expect((await other.purge({ ...other.plan("n-a"), drafts: [DRAFT] })).ok).toBe(false);
  expect(other.asked).toEqual([]);
});

test("a long Trash is still one question", async () => {
  const ids = Array.from({ length: 80 }, (_, n) => `n-${String(n)}`);
  const { purge, plan, asked, connect } = world(
    ids.map((id, n) => trashed(id, n + 1)),
    [() => state({ done: true, gone: gone(...ids) })],
  );
  await connect();
  expect((await purge(plan(...ids))).status).toBe(200);
  expect(asked).toHaveLength(1);
});

test("child first and a later root paint use one clock reading", async () => {
  const view = new TrashView(() => undefined);
  const child = decodeSummary(trashed("n-b", 2, { trash_root: 1 }));
  const root = decodeSummary(trashed("n-a", 1, { trash_waited_ms: 1500 }));
  if (child instanceof Refusal || root instanceof Refusal) throw new Error("Invalid fixture");
  view.learn([child, root]);
  const time = view.show(child, "Child")["trashed_at_ms"];
  await Bun.sleep(5);
  expect(view.show(root, "Root")["trashed_at_ms"]).toBe(time);
});

test("the page shows what goes along, and only that is named", async () => {
  const rows = [
    trashed("n-child", 3, { parent: "n-a", trash_root: 5 }),
    trashed("n-deep", 4, { parent: "n-child", trash_root: 5 }),
    trashed("n-a", 5, { trashed_ms: 50 }),
    trashed("n-far", 6, { parent: "n-live" }),
    row("n-live"),
  ];
  const { line, purge, plan, shown, asked, connect } = world(rows, [
    () => state({ done: true, gone: gone("n-a", "n-child", "n-deep") }),
  ]);
  await connect();
  for (const id of ["n-child", "n-deep"])
    expect(shown(id)).toMatchObject({ trashed_at_ms: 50, trashed_with: "n-a" });
  expect(shown("n-far")).not.toHaveProperty("trashed_with");
  // Neither a restore nor a later move reattaches an earlier child.
  rows.splice(2, 1, row("n-a"));
  await line.changed("n-a");
  expect(shown("n-deep")).not.toHaveProperty("trashed_with");
  rows.splice(2, 1, trashed("n-a", 9, { trashed_ms: 60 }));
  await line.changed("n-a");
  expect(shown("n-deep")).not.toHaveProperty("trashed_with");
  rows.splice(2, 1, trashed("n-a", 5, { trashed_ms: 50 }));
  await line.changed("n-a");
  await purge(plan("n-a"));
  expect((asked[0] as Json)["sessions"]).toEqual([
    { session: "n-a", version: 5, content: 105 },
    { session: "n-child", version: 3, content: 103 },
    { session: "n-deep", version: 4, content: 104 },
  ]);
});

test("the countdown follows the time that the service counted", async () => {
  const waited = 3_600_000;
  const rows = [trashed("n-a", 1, { trash_waited_ms: waited, trash_kept: true, trash_kept_reason: "prompts are waiting" })];
  const { line, shown, connect } = world(rows);
  await connect();
  const first = Number(shown("n-a")?.["trashed_at_ms"]);
  expect(Math.abs(Date.now() - waited - first)).toBeLessThan(1000);
  expect(shown("n-a")?.["trash_kept"]).toBe(true);
  expect(shown("n-a")?.["trash_kept_reason"]).toBe("Kept in Trash: prompts are waiting.");
  rows.splice(0, 1, trashed("n-a", 1, { trash_waited_ms: waited + 60_000 }));
  await line.changed("n-a");
  expect(shown("n-a")?.["trashed_at_ms"]).toBe(first);
  expect(shown("n-a")).not.toHaveProperty("trash_kept");
  // It was away for a while, so the end is later than it said.
  rows.splice(0, 1, trashed("n-a", 1, { trash_waited_ms: 0 }));
  await line.changed("n-a");
  expect(Number(shown("n-a")?.["trashed_at_ms"])).toBeGreaterThanOrEqual(first + waited);
});

test("an older Undo never takes back a newer move", async () => {
  const history = (state: string, id = "u", createdAt = Date.now()): string =>
    JSON.stringify([{ id, state, createdAt, steps: [{ kind: "restore_trash", sessions: ["n-a"] }] }]);
  const KEY = "matrix.undoHistory.v1";
  const rows = [trashed("n-a", 4)];
  const mine = world(rows);
  await mine.connect();
  expect(await mine.line.manage("n-a", { kind: "trash" })).toEqual({ state: "done" });
  const own = history("undoing");
  const undo = (it: typeof mine, entry: string) => {
    question.undoes();
    it.saved.set(KEY, entry);
    return it.line.manage("n-a", { kind: "restore" });
  };
  // Another device restored it and moved it again. This page has seen that.
  rows.splice(0, 1, trashed("n-a", 6));
  await mine.line.changed("n-a");
  await undo(mine, own);
  expect(mine.commands.at(-1)).toMatchObject({ tag: "restore", session: "n-a", version: 4 });
  // Restore of the Trash list means the one it shows.
  mine.saved.set(KEY, history("available"));
  question.restores("Work n-a Close Restore");
  await mine.line.manage("n-a", { kind: "restore" });
  expect(mine.commands.at(-1)).toMatchObject({ tag: "restore_shown", session: "n-a" });
  // The page could not write down that it undoes. The newer move stays.
  const before = mine.commands.length;
  for (const entry of [history("available"), "", "{"])
    expect(await undo(mine, entry)).toMatchObject({ state: "refused", reason: expect.stringContaining("Restore it from Trash") });
  // Nobody asked, the button is used up, too long ago, or of another session.
  const refused = async () => expect(await mine.line.manage("n-a", { kind: "restore" })).toMatchObject({ state: "refused" });
  await refused();
  question.restores("Work n-b Close Restore");
  await refused();
  question.restores("Work n-a Close Restore");
  const now = performance.now.bind(performance);
  performance.now = () => now() + 60_000;
  await refused().finally(() => (performance.now = now));
  // An Undo after it counts, not the button before.
  question.restores("Work n-a Close Restore");
  question.undoes();
  await refused();
  expect(mine.commands).toHaveLength(before);
  mine.saved.set(KEY, history("available"));
  // The page keeps its history over a reload, so the move is kept too.
  const again = world(rows, [], ON, [...mine.saved]);
  await again.connect();
  await undo(again, own);
  expect(again.commands).toMatchObject([{ version: 4 }]);
  // One that nobody can name, and one that a closed page left behind.
  const strange = world(rows);
  await strange.connect();
  expect(await undo(strange, history("undoing"))).toMatchObject({ state: "refused" });
  expect(strange.commands).toEqual([]);
  const stuck = world(rows, [], ON, [[KEY, history("undoing")]]);
  await stuck.connect();
  expect(await undo(stuck, history("undoing"))).toMatchObject({ state: "refused" });
  expect(stuck.commands).toEqual([]);
  question.restores("Work n-a");
  await stuck.line.manage("n-a", { kind: "restore" });
  expect(stuck.commands).toMatchObject([{ tag: "restore_shown" }]);
});

test("a refusal of the service shows what it holds now, for the next question", async () => {
  const rows = [trashed("n-a", 7)];
  const reason = "something in it changed since it was shown";
  const { asked, connect, plan, purge } = world(rows, [
    () => state({ done: false, kept: [{ session: "n-a", reason }] }),
    () => state({ done: true, gone: gone("n-a") }),
  ]);
  await connect();
  // Nobody told this page of the write.
  rows.splice(0, 1, trashed("n-a", 7, { trash_content: 200 }));
  expect(await said(await purge(plan("n-a")))).toMatchObject([409, { error: expect.stringContaining(reason) }]);
  await new Promise((next) => setTimeout(next, 20));
  expect((await purge(plan("n-a"))).status).toBe(200);
  expect(asked.map((it) => (it as Json)["sessions"])).toMatchObject([[{ content: 107 }], [{ content: 200 }]]);
});

test("Undo goes by its own entry, whatever the clock says", async () => {
  const KEY = "matrix.undoHistory.v1";
  const entry = (id: string, createdAt: number, state = "available"): Json => ({
    id, state, createdAt, steps: [{ kind: "restore_trash", sessions: ["n-a"] }],
  });
  const rows = [trashed("n-a", 5)];
  let it = world(rows);
  await it.connect();
  const time = Date.now;
  const undo = async (id: string, list: Json[]): Promise<unknown> => {
    it.saved.set(KEY, JSON.stringify(list));
    question.undoes();
    it.saved.set(KEY, JSON.stringify(list.map((one) => (one["id"] === id ? { ...one, state: "undoing" } : one))));
    return it.line.manage("n-a", { kind: "restore" });
  };
  try {
    await it.line.manage("n-a", { kind: "trash" });
    const first = entry("one", time());
    it.saved.set(KEY, JSON.stringify([first]));
    // Restored elsewhere, reloaded, the clock turned back, and moved again.
    it = world(rows, [], ON, [...it.saved]);
    await it.connect();
    Date.now = () => time() - 120_000;
    rows.splice(0, 1, trashed("n-a", 6));
    await it.line.manage("n-a", { kind: "trash" });
    const second = entry("two", Date.now());
    for (const list of [[first, second], [second, first]]) {
      await undo("one", list);
      expect(it.commands.at(-1)).toMatchObject({ tag: "restore", version: 5 });
      await undo("two", list);
      expect(it.commands.at(-1)).toMatchObject({ tag: "restore", version: 6 });
    }
    // The same with the clock ahead.
    Date.now = () => time() + 3_600_000;
    await undo("one", [first, second]);
    expect(it.commands.at(-1)).toMatchObject({ version: 5 });
    // Two changes that came after one move: nobody knows which one it was.
    const before = it.commands.length;
    for (const id of ["two", "late"])
      expect(await undo(id, [first, second, entry("late", 1)])).toMatchObject({ state: "refused" });
    // A move without a change of its own, and a change that came late.
    rows.splice(0, 1, trashed("n-a", 9));
    it.saved.set(KEY, JSON.stringify([first]));
    await it.line.manage("n-a", { kind: "trash" });
    expect(await undo("two", [first, second])).toMatchObject({ state: "refused" });
    expect(it.commands.slice(before).map((one) => one["tag"])).toEqual(["trash"]);
  } finally {
    Date.now = time;
  }
});

test("Undo works when the page wrote its entry before the answer of the move", async () => {
  const KEY = "matrix.undoHistory.v1";
  const entry = (state: string): string =>
    JSON.stringify([{ id: "fast", state, createdAt: Date.now(), steps: [{ kind: "restore_trash", sessions: ["n-a"] }] }]);
  const it = world([trashed("n-a", 5)]);
  await it.connect();
  const moving = it.line.manage("n-a", { kind: "trash" });
  // The live list showed the move first.
  it.saved.set(KEY, entry("available"));
  await moving;
  question.undoes();
  it.saved.set(KEY, entry("undoing"));
  expect(await it.line.manage("n-a", { kind: "restore" })).toEqual({ state: "done" });
  expect(it.commands.at(-1)).toMatchObject({ tag: "restore", session: "n-a", version: 5 });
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
  await line.connect(() => {}, ON);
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
  const plan = (...ids: string[]): Json => ({ folders: [], drafts: [], sessions: ids.map((id) => ({ id, expected_trashed_at_ms: 5 })) });
  expect(await ask(plan("n-a"))).toBe("new");
  expect(await ask(plan("sess-a"))).toBe("old");
  expect(await ask(plan("n-a", "sess-a"))).toBe("refused");
});

test("Empty Trash names the entire displayed folder tree once, even across a lost reply", async () => {
  const flags = { ...ON, folders: true, folder_trash: true };
  const root = { id: "f", name: "Work", trashed_ms: 5, trash_batch: "one" };
  const child = { ...root, id: "g", parent: "f", name: "Inside" };
  let revision = 3;
  const shelf = () => ({ revision, folders: revision === 3 ? [root, child] : [], places: [], sessions: [], rows: [] });
  const it = world([], [cut, () => { revision++; return state({ done: true }); }], flags, [], shelf);
  await it.connect();
  const target = { id: "f", expected_trashed_at_ms: 5, expected_sessions: [], expected_subfolders: ["g"] };
  const body = { ...it.plan(), folders: [target] };
  for (const changed of [{ expected_subfolders: [] }, { expected_sessions: ["a"] }, { expected_trashed_at_ms: 6 }]) {
    it.opens("all");
    expect((await it.yes({ ...body, folders: [{ ...target, ...changed }] })).status).toBe(409);
  }
  expect(it.asked).toEqual([]);
  it.opens("all");
  expect((await it.yes(body)).status).toBe(200);
  expect(it.asked).toMatchObject([
    { tag: "erase", folders: { revision: 3, items: ["f", "g"].map((id) => ({ id, batch: "one", trashed_ms: 5 })) } },
    { tag: "erased" },
  ]);
  expect(it.told.filter((p) => p["state"] === "folders").at(-1)?.["value"]).toEqual({ folders: [], placement: {} });
});

test("a new folder move at the same time invalidates the entire open question", async () => {
  let batch = "one";
  const shelf = () => ({
    revision: 9, folders: [{ id: "f", name: "Work", trashed_ms: 5, trash_batch: batch }],
    places: [], sessions: [], rows: [],
  });
  const it = world([trashed("n-a", 8)], [], { ...ON, folders: true, folder_trash: true }, [], shelf);
  await it.connect();
  it.opens("all");
  batch = "two";
  await it.connect();
  const folders = [{ id: "f", expected_trashed_at_ms: 5, expected_sessions: [], expected_subfolders: [] }];
  expect((await it.yes({ ...it.plan("n-a"), folders })).status).toBe(409);
  expect(it.asked).toEqual([]);
});

const FOLDERS = { ...ON, folders: true, folder_trash: true };
/** Two folders in Trash: in the first a session, a folder with another session, and two drafts. */
function filed(replies: ((ask: Json) => Response)[] = [], more: Json[] = [], offers: Json = FOLDERS) {
  const at = { trashed_ms: 5, trash_batch: "one" };
  const shelf = {
    revision: 3,
    folders: [
      { ...at, id: "f", name: "Work" },
      { ...at, id: "g", parent: "f", name: "Inside" },
      { ...at, id: "h", name: "Other", trash_batch: "two" },
    ],
    places: [{ session: "n-a", folder: "f" }, { session: "n-b", folder: "g" }],
    sessions: [],
    rows: [],
  };
  const rows = [trashed("n-a", 7), trashed("n-b", 8), trashed("n-c", 9), ...more];
  const it = world(rows, replies, offers, [], () => structuredClone(shelf));
  const notes = (revision = 1, parent: string | null = "g") =>
    learnDrafts({
      entries: [
        { id: "live", revision, parent_id: parent },
        { id: "gone", revision: 4, deleted: true, trashed_at_ms: 2, parent_id: "f" },
        { id: "away", revision: 6, parent_id: "elsewhere" },
      ],
      purged: [],
    });
  notes();
  const live = { id: "live", expected_revision: 1, expected_trashed_at_ms: 5 };
  const body = (): Json => ({
    folders: [{ id: "f", expected_trashed_at_ms: 5, expected_subfolders: ["g"], expected_sessions: ["n-a", "n-b"] }],
    sessions: it.plan("n-a", "n-b")["sessions"],
    drafts: [live, { id: "gone", expected_revision: 4, expected_trashed_at_ms: 2 }],
  });
  return { ...it, shelf, rows, notes, live, body };
}

test("one folder goes with exactly what its question showed", async () => {
  const it = filed([() => state({ done: true, gone: gone("n-a", "n-b"), drafts: [{ id: "live", revision: 2 }, { id: "gone", revision: 5 }] })]);
  await it.connect();
  it.opens("item");
  // What is beside the folder has no part in it.
  await it.line.changed("n-c");
  const reply = await it.yes(it.body());
  expect(await said(reply)).toMatchObject([200, { purged_drafts: [{ id: "live", purged: true }, { id: "gone", purged: true }] }]);
  expect(it.asked).toEqual([
    {
      tag: "erase",
      operation: expect.stringMatching(/^t-/),
      folders: { revision: 3, items: ["f", "g"].map((id) => ({ id, batch: "one", trashed_ms: 5 })) },
      sessions: [{ session: "n-a", version: 7, content: 107 }, { session: "n-b", version: 8, content: 108 }],
      drafts: [{ id: "live", revision: 1, trashed_ms: 5 }, { id: "gone", revision: 4, trashed_ms: 2 }],
    },
  ]);
  expect(it.removed()).toEqual(["n-a", "n-b"]);
});

test("a folder stays when anything of it changed behind the open question", async () => {
  type World = ReturnType<typeof filed>;
  const news: Record<string, (it: World) => unknown> = {
    "new content": (it) => (it.rows.splice(1, 1, trashed("n-b", 8, { trash_content: 109 })), it.line.changed("n-b")),
    "a session came back": (it) => (it.rows.splice(1, 1, row("n-b")), it.line.changed("n-b")),
    "an edited draft": (it) => it.notes(2),
    "a draft moved out": (it) => it.notes(1, null),
    "a draft moved within": (it) => it.notes(1, "f"),
    "a draft moved in": () => learnDrafts({ id: "late", revision: 1, parent_id: "f" }),
    "a session moved in": (it) => (it.shelf.revision++, it.shelf.places.push({ session: "n-c", folder: "f" }), it.connect()),
    "a new move": (it) => (it.shelf.revision++, (it.shelf.folders[1]!.trash_batch = "three"), it.connect()),
  };
  for (const [what, happens] of Object.entries(news))
    for (const latest of [false, true]) {
      const it = filed();
      await it.connect();
      it.opens("item");
      const before = it.body();
      await happens(it);
      const reply = await it.yes(latest ? { ...it.body(), drafts: [{ ...it.live, expected_revision: 2 }, (it.body()["drafts"] as Json[])[1]] } : before);
      expect([what, reply.status]).toEqual([what, 409]);
      expect(it.asked).toEqual([]);
    }
});

test("one yes is for one folder and nothing beside it", async () => {
  const it = filed();
  await it.connect();
  const body = it.body();
  const other = { id: "h", expected_trashed_at_ms: 5, expected_subfolders: [], expected_sessions: [] };
  const drafts = body["drafts"] as Json[];
  for (const wrong of [
    { folders: [...(body["folders"] as Json[]), other] },
    { sessions: it.plan("n-a", "n-b", "n-c")["sessions"] },
    { sessions: it.plan("n-a")["sessions"] },
    { drafts: drafts.slice(1) },
    { drafts: [] },
    { drafts: [drafts[0], drafts[0]] },
    { drafts: [...drafts, { id: "away", expected_revision: 6, expected_trashed_at_ms: 5 }] },
  ]) {
    it.opens("item");
    expect((await it.yes({ ...body, ...wrong })).status).toBe(409);
  }
  expect(it.asked).toEqual([]);
});

test("a folder names the session whose sub-sessions are not in it", async () => {
  const it = filed([], [trashed("n-child", 10, { trash_root: 7, parent: "n-a" })]);
  await it.connect();
  it.opens("item");
  const [status, body] = (await said(await it.yes(it.body()))) as [number, Json];
  expect([status, body["error"]]).toEqual([409, expect.stringContaining('"Work n-a" has sub-sessions outside this folder')]);
  expect(it.asked).toEqual([]);
});

test("Empty Trash takes a draft that is there only with its folder", async () => {
  const it = filed([() => state({ done: true })]);
  await it.connect();
  const other = { id: "h", expected_trashed_at_ms: 5, expected_subfolders: [], expected_sessions: [] };
  const all = (): Json => ({ ...it.body(), folders: [...(it.body()["folders"] as Json[]), other], sessions: it.plan("n-a", "n-b", "n-c")["sessions"] });
  it.opens("all");
  it.notes(2);
  expect((await it.yes(all())).status).toBe(409);
  it.notes();
  it.opens("all");
  expect((await it.yes({ ...all(), drafts: (all()["drafts"] as Json[]).slice(1) })).status).toBe(409);
  expect(it.asked).toEqual([]);
  it.opens("all");
  expect((await it.yes(all())).status).toBe(200);
  expect(it.asked).toHaveLength(1);
});

test("a draft alone goes only as its question showed it", async () => {
  const it = filed();
  await it.connect();
  const sent: unknown[] = [];
  const library = new Library((path, init) => {
    sent.push([path, JSON.parse(String(init.body))]);
    return Promise.resolve(Response.json({ purged: ["live"] }));
  });
  await library.bind("person", "set");
  const purge = (targets: Json[], confirmed = true) => {
    if (confirmed) question.confirms();
    return library.request(
      new Request("https://fixture.invalid/api/drafts/purge", { method: "POST", headers: { "x-cowboy-dataset": "set" }, body: JSON.stringify({ targets }) }),
      FOLDERS,
    );
  };
  it.opens("item");
  expect((await purge([it.live], false)).status).toBe(409);
  // The page names what its list holds by now.
  it.notes(2);
  expect((await purge([{ ...it.live, expected_revision: 2 }])).status).toBe(409);
  it.notes();
  it.opens("item");
  expect((await purge([it.live, it.live])).status).toBe(409);
  it.opens("item");
  it.shelf.folders[1]!.trashed_ms = 6;
  await it.connect();
  expect((await purge([{ ...it.live, expected_trashed_at_ms: 6 }])).status).toBe(409);
  expect(sent).toEqual([]);
  const now = { ...it.live, expected_trashed_at_ms: 6 };
  it.opens("item");
  expect((await purge([now])).status).toBe(200);
  expect(sent).toEqual([["/v1/drafts/library/purge", { targets: [now] }]]);
  expect((await purge([now], false)).status).toBe(409);
});

test("a folder can go after a session in it went alone", async () => {
  const it = filed([() => state({ done: true, gone: gone("n-b") }), () => state({ done: true, gone: gone("n-a") })]);
  await it.connect();
  expect((await it.purge(it.plan("n-b"))).status).toBe(200);
  it.opens("item");
  const body = it.body();
  const [folder] = body["folders"] as Json[];
  const reply = await it.yes({ ...body, folders: [{ ...folder, expected_sessions: ["n-a"] }], sessions: it.plan("n-a")["sessions"] });
  expect(reply.status).toBe(200);
  expect(it.asked).toHaveLength(2);
});

test("ordinary Trash without deletion never polls the retention endpoint", async () => {
  const { line, connect, asked } = world([], [], { trash: true });
  await connect();
  for (let i = 0; i < 2; i++) expect(await line.trashWaits("d")).toBeUndefined();
  expect(asked).toEqual([]);
});

test("a closed purge says so before checking the draft revision", async () => {
  const library = new Library(() => { throw new Error("no purge"); });
  await library.bind("person","set");
  const answer = await library.request(new Request("https://fixture.invalid/api/drafts/purge", {
    method:"POST",headers:{"x-cowboy-dataset":"set"},body:JSON.stringify({targets:[]}),
  }), {draft_library:true});
  expect(answer.status).toBe(409);
  expect(await answer.text()).toContain("switched off");
});

test("confirmed erasure drops only the named folder if the follow-up read is lost", async () => {
  learnDrafts({entries:[], purged:[]});
  let cutRead = false;
  const f = { id:"f", name:"Work", trashed_ms:5, trash_batch:"one" };
  const shelf = () => {
    if (cutRead) throw new Error("offline");
    return { revision:3, folders:[f,{id:"safe",name:"Keep"}], places:[], sessions:[], rows:[] };
  };
  const it = world([], [() => {cutRead = true; return state({done:true});}], FOLDERS, [], shelf);
  await it.connect();
  it.opens("item");
  expect((await it.yes({...it.plan(), folders:[{id:"f",expected_trashed_at_ms:5,expected_sessions:[],expected_subfolders:[]}]})).status).toBe(200);
  expect(it.told.filter(p=>p["state"]==="folders").at(-1)?.["value"]).toMatchObject({folders:[{id:"safe"}]});
});

test("a delayed directory and a prefetched opening cannot revive a confirmed deletion", async () => {
  const { line, connect, told, purge, plan } = world(
    [trashed("n-a", 7), row("n-b")],
    [() => state({ done: true, gone: gone("n-a") })],
  );
  await connect();
  line.earlyConversation("n-a");
  expect((await purge(plan("n-a"))).ok).toBe(true);
  told.length = 0;
  // Both answers have the contents they had before the deletion.
  await line.refresh(new AbortController().signal);
  const list = told.find(message => message["type"] === "sessions");
  expect(list?.["sessions"]).toEqual([expect.objectContaining({ id: "n-b" })]);
  expect(await line.bootstrap("n-a")).toBeUndefined();
  line.close();
});
