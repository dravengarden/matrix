import { requestBody, matcher, fieldAt, required, readCommand } from "./fixture/inspect.ts";
import { expect } from "bun:test";
import { sleep, test } from "./fixture/time.ts";
import { Delivery } from "./dispatch.ts";
import { Memory, locks } from "./fixture/journal.ts";
import { Matrix } from "./line.ts";
import { NEVER, NEVER_READ, pressed, Presses, withoutHolds } from "./pressed.ts";
import { submitKey } from "./reviewSubmit.ts";
import { Service, type Call } from "./service.ts";

const session = "n-1", ledger = "a".repeat(24);
const mark = (n: number) => n.toString(16).padStart(64, "0");
const BUSY = "not accepted: session busy, retry with the same operation ID";
type Asked = { tag: string; operation: string; paused?: boolean; held?: boolean; pause_mark?: string; own_holds?: string[] };
const store = (map = new Map<string, string>()) => ({
  getItem: (key: string) => map.get(key) ?? null,
  setItem: (key: string, value: string) => void map.set(key, value),
  removeItem: (key: string) => void map.delete(key),
});
const settle = async (done: () => boolean) => {
  for (let i = 0; i < 400 && !done(); i++) await sleep(5);
  expect(done()).toBe(true);
};

/** One device. `answer` may refuse, or throw like a cut line. */
function device(answer: (q: Asked) => Response | undefined) {
  let now = mark(1), paused = false;
  const asked: Asked[] = [], journal = new Memory(), lock = locks(), receipts = store();
  const tab = store(), browser = store();
  const reply = (body: unknown, status = 200) => Response.json(body, { status, headers: { "matrix-ledger": ledger } });
  const summary = () => ({ session, title: "t", created_ms: 1, changed_ms: 1, last: 3, activity: "idle", approvals: 0,
    questions: 0, queued: 0, start: { tag: "ready" }, provider: "codex", paused: paused || undefined });
  const call: Call = async (_path, init) => {
    const query = requestBody(init.body);
    await sleep(1);
    if (query.tag === "list") return reply({ tag: "listing", sessions: [summary()] });
    if (query.tag === "info") return reply({}, 404);
    if (query.tag === "history") return reply({ tag: "record", summary: summary(), items: [], queue: { prompts: [] }, pause_mark: now });
    const q = readCommand(init.body);
    asked.push(q);
    const own = answer(q);
    if (own != null) return own;
    if (q.tag === "pause") paused = q["paused"] === true;
    return reply({ tag: q.tag === "pause" ? "stored" : q.tag === "close" ? "closed" : "accepted", session, operation: q.operation });
  };
  const open = async () => {
    const presses = new Presses(() => tab, () => browser);
    let live = true;
    const delivery = new Delivery("p", ledger, journal, call, () => live, () => undefined, lock, () => sleep(5));
    delivery.resends.session = () => "codex";
    const service = new Service((path, init) => delivery.call(path, init));
    const line = new Matrix(service, receipts, 10_000, 5, undefined, 10_000, presses);
    line.ledger = () => ledger;
    // The page takes a row over and says so.
    await line.connect(message => {
      if(message["type"] !== "session_updated")return;
      const hold=fieldAt(message,"session","matrix_hold");
      if (typeof hold === "string" && hold !== "") presses.see(session, hold);
    }, { queue_control: true });
    await line.changed(session);
    return { line, presses, service, delivery, close: () => { live = false; line.close(); } };
  };
  const submit = (cmid: string, press: object) => ({ type: "submit", session_id: session, cmid, text: cmid, press });
  return { asked, receipts, open, submit, reply, prompts: () => asked.filter(q => q.tag === "prompt"), hold: (n: number) => { now = mark(n); } };
}

test("a text of Send & pause that never left stays one on the next line", async () => {
  const it = device(() => undefined);
  const first = await it.open();
  const row = it.submit("text", { ...first.presses.press(session), ledger, held: true });
  // It waits behind the selection when the line breaks.
  first.line.waitForSelection = () => new Promise(() => undefined);
  void first.line.receive(row).catch(() => undefined);
  await sleep(20);
  first.close();
  expect(it.prompts()).toEqual([]);
  it.hold(2);
  const second = await it.open();
  await second.line.receive(row);
  expect(it.prompts()).toMatchObject([{ operation: "text", held: true, pause_mark: mark(1) }]);
  second.close();
});

test("a repeat after a busy refusal carries what the first copy did", async () => {
  let busy = 2;
  const it = device(q => {
    if (q.tag !== "prompt" || (busy === 0 || Number.isNaN(busy))) return;
    busy--;
    // Another device stops the turn before the next copy, and this page reads it.
    it.hold(5);
    return it.reply({ tag: "error", field: "operation", value: "", rule: BUSY }, 409);
  });
  const page = await it.open();
  const sent = page.line.receive(it.submit("text", { ...page.presses.press(session), ledger }));
  // The notice of that Stop follows it.
  await settle(() => busy < 2);
  await page.line.changed(session);
  await sent;
  expect(it.prompts().map(q => q.pause_mark)).toEqual([mark(1), mark(1), mark(1)]);
  expect(page.presses.press(session).pause_mark).toBe(mark(5));
  page.close();
});

test("an ordinary text never belongs to a pause before it", async () => {
  const it = device(() => undefined);
  const page = await it.open();
  await page.line.receive({ type: "set_paused", session_id: session, paused: true });
  await page.line.receive(it.submit("free", { ...page.presses.press(session), ledger }));
  const pause = it.asked.find(q => q.tag === "pause");
  expect(it.prompts()).toHaveLength(1);
  expect(it.prompts()[0]?.held).toBeUndefined();
  expect(it.prompts()[0]?.own_holds).toEqual([required(pause).operation]);
  page.close();
});

test("the own Stop settles before a text pressed after it", async () => {
  let cuts = 3;
  const it = device(q => {
    if (q.tag === "stop" && cuts-- > 0) throw Error("cut");
    return undefined;
  });
  const page = await it.open();
  void page.service.command({ tag: "stop", session, operation: "halt", prompt: "a" }).catch(error => globalThis.reportError(error));
  void page.line.receive(it.submit("later", { ...page.presses.press(session), ledger })).catch(error => globalThis.reportError(error));
  await settle(() => it.prompts().length > 0);
  expect(it.asked.map(q => q.tag).filter(tag => tag !== "close")).toEqual(["stop", "stop", "stop", "stop", "prompt"]);
  expect(it.prompts()[0]?.own_holds).toEqual(["halt"]);
  page.close();
});

test("a read that shows nothing is not knowledge", async () => {
  const it = device(() => undefined);
  const page = await it.open();
  it.hold(2);
  expect(await page.line.info(session)).toBeUndefined();
  await page.line.bootstrap(session).catch(() => undefined);
  expect(page.presses.press(session).pause_mark).toBe(mark(1));
  // Resume releases only the hold on the screen, too.
  await page.line.receive({ type: "set_paused", session_id: session, paused: false });
  expect(it.asked.find(q => q.tag === "pause")).toMatchObject({ paused: false, pause_mark: mark(1) });
  page.close();
});

test("Resume without a known hold shows the present state first", async () => {
  for (const way of ["queue", "session"]) {
    const it = device(() => undefined);
    const page = await it.open();
    page.presses.forget();
    it.hold(2);
    const resume = () => way === "queue" ? page.line.edit(session, { kind: "pause", paused: false }) : page.line.manage(session, { kind: "resume" });
    const sent = () => it.asked.filter(q => q.tag === "pause" || q.tag === "resume");
    expect(await resume()).toMatchObject({ state: "refused", reason: matcher(expect.stringContaining("present state")) });
    expect(sent()).toEqual([]);
    expect(page.presses.seen(session)).toBe(mark(2));
    await resume();
    expect(sent().map(q => q.pause_mark)).toEqual([mark(2)]);
    page.close();
  }
});

test("a text leaves by itself only for the ledger it was written to", async () => {
  const other = "b".repeat(24), press = { pause_mark: mark(1) };
  const cases = [
    { press: { ...press, ledger }, kept: undefined },
    { press: { ...press, ledger: other }, kept: other },
    { press, kept: NEVER_READ },
    // Even if the line had marked it with its own.
    { press, receipt: "waiting:" + ledger, kept: NEVER_READ },
    // Written by an older page.
    { press: {}, kept: NEVER_READ },
    { press: {}, receipt: "waiting:" + ledger, kept: undefined },
    { press: {}, receipt: "waiting:" + other, kept: other },
  ];
  for (const [n, one] of cases.entries()) {
    const it = device(() => undefined), page = await it.open(), kept: [string, unknown][] = [];
    page.line.keepPrevious = async (from, prompt) => void kept.push([from, prompt["operation"]]);
    if ((one.receipt != null && one.receipt !== "")) it.receipts.setItem(submitKey(session, "t" + n), one.receipt);
    await page.line.receive(it.submit("t" + n, one.press));
    expect(kept).toEqual(one.kept === undefined ? [] : [[one.kept, "t" + n]]);
    expect(it.prompts()).toHaveLength(one.kept === undefined ? 1 : 0);
    page.close();
  }
});

test("a turn-only Stop is no hold", async () => {
  const it = device(() => undefined);
  const page = await it.open();
  await page.service.command({ tag: "stop", session, operation: "turn", prompt: "a", turn_only: true });
  expect(page.presses.press(session)).toEqual({ pause_mark: mark(1) });
  page.close();
});

test("a text kept through a restore is pressed again by the decision", async () => {
  const journal = new Memory(), sent: Asked[] = [];
  const delivery = new Delivery("p", ledger, journal, async (_path, init) => {
    sent.push(readCommand(init.body));
    return new Response(null, { status: 503 });
  }, () => true, () => undefined, locks(), () => sleep(5));
  delivery.press = () => ({ pause_mark: mark(9) });
  await journal.add({ id: "row", owner: "p", mark: "b".repeat(24), lane: JSON.stringify(["p", "b".repeat(24), session]),
    path: "/v1/commands", method: "POST", headers: [["content-type", "application/json"]],
    body: JSON.stringify({ tag: "prompt", session, operation: "old", text: "x", held: true, pause_mark: mark(1), own_holds: ["h"] }) });
  const asked = Promise.withResolvers<void>();
  delivery.onDecision = decision => { if (decision != null) void decision.decide(true).then(asked.resolve).catch(error => globalThis.reportError(error)); };
  await delivery.showPrevious();
  await asked.promise;
  await settle(() => sent.length > 0);
  expect(sent[0]).toMatchObject({ tag: "prompt", text: "x", pause_mark: mark(9) });
  expect(sent[0]).not.toHaveProperty("held");
  expect(sent[0]).not.toHaveProperty("own_holds");
});

test("what a person saw belongs to the tab, what they pressed to the browser", () => {
  const browser = store(), a = new Presses(() => tab, () => browser), b = new Presses(() => store(), () => browser);
  const tab = store();
  a.see(session, mark(3));
  for (let n = 0; n < 10; n++) a.hold(session, "h" + n);
  expect(b.press(session)).toEqual({ pause_mark: NEVER, own_holds: ["h2", "h3", "h4", "h5", "h6", "h7", "h8", "h9"] });
  // After a reload without a network.
  expect(new Presses(() => tab, () => browser).press(session).pause_mark).toBe(mark(3));
  a.forget();
  expect(new Presses(() => tab, () => browser).press(session)).toEqual({ pause_mark: NEVER });
});

test("a row without a usable press lets every later hold win", () => {
  expect(pressed(undefined)).toEqual({});
  expect(pressed({})).toEqual({ pause_mark: NEVER });
  expect(pressed({ held: "yes", pause_mark: "x", own_holds: [] })).toEqual({ pause_mark: NEVER });
});

test("a service without the hold fields gets the same text without them", () => {
  const text = { tag: "prompt", operation: "p-1", session: "n-1", text: "wait" };
  const held = { ...text, held: true, pause_mark: NEVER, own_holds: ["p-0"] };
  expect(JSON.parse(String(withoutHolds(JSON.stringify(held))))).toEqual(text);
  expect(JSON.parse(String(withoutHolds(JSON.stringify({ ...held, tag: "send_draft" }))))).toEqual({ ...text, tag: "send_draft" });
  const resume = JSON.stringify({ tag: "resume", operation: "p-1", session: "n-1", pause_mark: NEVER });
  expect(withoutHolds(resume)).toBe(resume);
  expect(withoutHolds("cut {")).toBe("cut {");
});
