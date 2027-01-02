import { expect, mock } from "bun:test";
import { sleep, test } from "../next/gui/fixture/time.ts";

type Args = Record<string, unknown>;
const rows: { id: string; args: Args }[] = [];
let stored = Promise.resolve();
let number = 0;
// The store writes some time after the press. A direct send gets a number of
// its own there, and the one of the press comes along as the last argument.
const write = async (session: string, name: string, args: Args, id: string, capture?: string) => {
  await stored;
  (await import("./pressedCore")).mutateQueueDurably(session, name as never, args as never, id, undefined, capture);
};
let durable = true;
mock.module("./src/store/queueCore", () => ({
  mutateQueueDurably: (_session: string, _name: string, args: Args, id: string) => void rows.push({ id, args }),
}));
mock.module("./src/draftStore", () => ({ draftsDurable: () => durable }));
mock.module("./src/pendingEditStore", () => ({ pendingEditsDurable: () => true }));
mock.module("./src/store/types", () => ({ newCmid: () => "new" }));
const queued = (session: string, text: string, _files: unknown, id: string) =>
  write(session, "addQueue", { text }, id, id);
mock.module("./src/store/queueActions", () => ({
  submitPrompt: (session: string, text: string, _files: unknown, id: string) =>
    write(session, "submitPrompt", { text }, "own-" + ++number, id),
  frontPrompt: queued,
  wrapUpPrompt: (session: string, text: string, _files: unknown, _target: unknown, id: string) => queued(session, text, _files, id),
  activateDraft: (session: string, id: string) =>
    write(session, "activateDraft", { id: id.replace("skill", "expanded") }, "sent-" + id),
  activateAllDrafts: async (session: string) => {
    await write(session, "activateDraft", { id: "one" }, "sent-one");
    await write(session, "activateDraft", { id: "two" }, "sent-two");
  },
  pauseQueueConfirmed: async () => { await stored; },
}));
// Every reading differs, so a second one for the same press shows.
let readings = 0;
const line = "a".repeat(24);
Reflect.set(globalThis, "matrixPress", (session: string) =>
  session.startsWith("n-") ? { pause_mark: "reading " + ++readings, ledger: line } : undefined);
const page = await import("./press");
const press = (text: string) => rows.findLast(row => row.args["text"] === text || row.id === text)?.args["press"];
const reading = (n: number) => ({ pause_mark: "reading " + n, ledger: line });

test("one press is one reading, for every way to send", async () => {
  const slow = Promise.withResolvers<void>();
  stored = slow.promise;
  const before = readings;
  const sent = [page.submitPrompt("n-a", "direct", [], "a" as never), page.frontPrompt("n-a", "front", [], "b" as never),
    page.wrapUpPrompt("n-a", "wrap", [], undefined, "c" as never), page.submitPrompt("n-a", "no number"),
    page.activateDraft("n-a", "skill"), page.activateDraft("n-a", "plain")];
  expect(readings).toBe(before + sent.length);
  slow.resolve();
  await Promise.all(sent);
  expect(readings).toBe(before + sent.length);
  expect(["direct", "front", "wrap", "no number", "sent-skill", "sent-plain"].map(press))
    .toEqual(sent.map((_, n) => reading(before + n + 1)));
});

test("only the text of Send & pause belongs to its pause", async () => {
  const before = readings;
  await page.pauseQueueConfirmed("n-a");
  const first = page.submitPrompt("n-a", "behind", [], "c" as never);
  const other = page.submitPrompt("n-a", "free", [], "d" as never);
  await Promise.all([first, other]);
  expect(press("behind")).toEqual({ ...reading(before + 1), held: true });
  expect(press("free")).toEqual(reading(before + 2));
  // A pause without a text leaves nothing behind.
  await page.pauseQueueConfirmed("n-a");
  await sleep(5);
  await page.submitPrompt("n-a", "later", [], "e" as never);
  expect(press("later")).toEqual(reading(before + 4));
});

test("all drafts of one press carry the same", async () => {
  const before = readings;
  await page.activateAllDrafts("n-a");
  expect([press("sent-one"), press("sent-two")]).toEqual([reading(before + 1), reading(before + 1)]);
});

test("a session of the old Matrix gets no new field", async () => {
  await page.submitPrompt("old", "text", [], "f" as never);
  expect(rows.at(-1)?.args).toEqual({ text: "text" });
});

test("the page waits for what was just written before it starts anew", async () => {
  const stored_ = () => (Reflect.get(globalThis, "matrixStored") as () => boolean)();
  const slow = Promise.withResolvers<void>();
  stored = slow.promise;
  const sent = page.submitPrompt("n-a", "late", [], "h" as never);
  expect(stored_()).toBe(false);
  slow.resolve();
  await sent;
  expect(stored_()).toBe(true);
  durable = false;
  expect(stored_()).toBe(false);
  durable = true;
});

test("a copy of another ledger is never opened", async () => {
  const kept: { sessions?: object[]; tail?: { events: object[] } } = {};
  mock.module("./src/replica", () => ({ createReplica: () => ({
    recordSessions: (sessions: object[]) => void (kept.sessions = sessions),
    loadSessions: async () => ({ receivedAt: 1, sessions: kept.sessions }),
    session: () => ({
      scheduleTail: (produce: () => { events: object[] }) => void (kept.tail = produce()),
      loadTail: async () => kept.tail,
    }),
  }) }));
  const { createReplica } = await import("./shownReplica");
  const tab = (mark?: string) => {
    Object.assign(globalThis, { matrixLedger: { mark, owns: (id: string, it?: string) => !id.startsWith("n-") || it === mark } });
    return createReplica({} as never);
  };
  const found = async (mark?: string) => {
    const it = tab(mark);
    const list = await it.loadSessions();
    return [list?.sessions.map(row => row.id), (await it.session("n-a").loadTail())?.events.length, (await it.session("old").loadTail())?.events.length];
  };
  const other = "b".repeat(24);
  for (const mark of [line, undefined]) {
    const it = tab(mark);
    // A row that was read under another ledger gets the one of this page.
    it.recordSessions([{ id: "n-a" }, { id: "old" }] as never);
    it.session("n-a").scheduleTail(() => ({ events: [{ seq: 1 }, { seq: 2 }] }) as never);
    expect(await found(mark)).toEqual([["n-a", "old"], 2, 2]);
    expect(await found(other)).toEqual([["old"], undefined, 2]);
  }
});
