import { expect, test } from "bun:test";
import { Delivery } from "./dispatch.ts";
import { Memory, locks } from "./fixture/journal.ts";
import { Matrix } from "./line.ts";
import { NEVER, Presses } from "./pressed.ts";
import { Service, type Call } from "./service.ts";
import type { Json } from "./wire.ts";

const session = "n-test", ledger = "a".repeat(24);
const [old, stopped, last] = ["a", "b", "c"].map(x => x.repeat(64)) as [string, string, string];
const reply = (data: unknown, mark?: string) => Response.json(data,
  { headers: { "Matrix-Ledger": ledger, ...(mark ? { "matrix-pause-mark": mark } : {}) } });

/** One session, whose hold and pause another device can change. */
function service(write: (q: Json) => Promise<Response>) {
  const state: { mark: string; paused?: true; gate?: Promise<void> } = { mark: old };
  const call: Call = async (path, init) => {
    if (path === "/v1/transcript") return reply({ events: [], first: 0, last: 0 });
    const q = JSON.parse(String(init.body));
    const summary = { session, title: "t", created_ms: 1, changed_ms: 1, last: 0, activity: "idle",
      approvals: 0, questions: 0, queued: 0, start: { tag: "ready" }, provider: "codex", ...(state.paused ? { paused: true } : {}) };
    if (q.tag === "list") return reply({ tag: "listing", sessions: [summary] });
    if (q.tag !== "history") return write(q);
    const page = { tag: "record", pause_mark: state.mark, queue: { prompts: [] }, summary, items: [] };
    await state.gate;
    return reply(page);
  };
  return { state, call };
}
const text = (cmid: string) => ({ type: "submit", session_id: session, cmid, text: cmid });
const accepted = (q: Json) => reply({ tag: "accepted", session, operation: q["operation"] });
class Memo {
  rows = new Map<string, string>();
  getItem(key: string) { return this.rows.get(key) ?? null; }
  setItem(key: string, value: string) { this.rows.set(key, value); }
  removeItem(key: string) { this.rows.delete(key); }
}
const page = (call: Call, presses = new Presses(() => undefined)) =>
  new Matrix(new Service(call), undefined, 1, 1, undefined, undefined, presses);

test("the late answer to a Pause does not hide that another device resumed", async () => {
  const answer = Promise.withResolvers<void>(), written = Promise.withResolvers<void>();
  const prompts: Json[] = [];
  const { state, call } = service(async q => {
    if (q["tag"] === "prompt") { prompts.push(q); return accepted(q); }
    state.mark = stopped;
    state.paused = true;
    written.resolve();
    await answer.promise;
    return reply({ tag: "stored", session, operation: q["operation"] }, stopped);
  });
  const line = page(call);
  const shown: unknown[] = [];
  await line.connect(m => {
    if (m["type"] === "session_updated") shown.push((m["session"] as Json)["paused"] === true);
  }, { queue_control: true });
  await line.changed(session);
  const pause = line.receive({ type: "set_paused", session_id: session, paused: true });
  await written.promise;
  // The other device resumes, this page reads that, then the answer comes.
  delete state.paused;
  await line.changed(session);
  const read = Promise.withResolvers<void>();
  state.gate = read.promise;
  shown.length = 0;
  answer.resolve();
  await Bun.sleep(20);
  expect(shown).toEqual([]);
  // A page which saw the pause a moment before still sends. The text may
  // enter a paused queue only, and the service decides that.
  const sent = line.receive(text("op"));
  await Bun.sleep(20);
  expect(prompts).toMatchObject([{ operation: "op", held: true }]);
  read.resolve();
  await Promise.all([pause, sent]);
  expect(shown).not.toContain(true);
  line.close();
});

test("a kept text names the hold its author saw, also after a line that read a later one", async () => {
  const memo = new Memo(), prompts: Json[] = [];
  const { state, call } = service(async q => { prompts.push(q); return accepted(q); });
  const before = page(call, new Presses(() => memo));
  await before.connect(() => {}, {});
  await before.changed(session);
  before.close();
  // Offline: the text is written, the page reloads.
  const offline = new Presses(() => memo);
  offline.keep(session, "kept", offline.seen(session));
  // A first line reads the Stop of the other device and breaks off.
  state.mark = stopped;
  const short = page(call, new Presses(() => memo));
  await short.connect(() => {}, {});
  await short.changed(session);
  short.close();
  const presses = new Presses(() => memo);
  const line = page(call, presses);
  await line.connect(() => {}, {});
  await line.changed(session);
  await line.receive(text("kept"));
  // Not noted at its press: the page sends it as soon as the list comes.
  await line.receive(text("replayed"));
  presses.live(session);
  await line.receive(text("now"));
  expect(prompts.map(q => [q["operation"], q["pause_mark"]])).toEqual([
    ["kept", old], ["replayed", stopped], ["now", undefined],
  ]);
  line.close();
});

test("a text of a tab which knows no hold gives way to every one that stands", async () => {
  const prompts: Json[] = [];
  const { call } = service(async q => { prompts.push(q); return accepted(q); });
  const line = page(call);
  await line.connect(() => {}, {});
  await line.changed(session);
  await line.receive(text("kept"));
  expect(prompts[0]?.["pause_mark"]).toBe(NEVER);
  line.close();
});

test("a Stop which comes while an upload holds the text back is the later press", async () => {
  const prompts: Json[] = [], presses = new Presses(() => undefined);
  const { state, call } = service(async q => { prompts.push(q); return accepted(q); });
  const gate = Promise.withResolvers<void>();
  const line = page(call, presses);
  line.waitForSelection = () => gate.promise;
  await line.connect(() => {}, {});
  await line.changed(session);
  presses.live(session);
  const sent = line.receive(text("op"));
  state.mark = stopped;
  await line.changed(session);
  gate.resolve();
  await sent;
  expect(prompts[0]?.["pause_mark"]).toBe(old);
  line.close();
});

for (const stop of ["none", "later", "earlier"] as const)
  test(`a lost text is repeated with the hold its author saw, own Stop ${stop}`, async () => {
    const prompts: Json[] = [];
    const journal = new Memory();
    const cut = Promise.withResolvers<void>(), again = Promise.withResolvers<void>(), stopping = Promise.withResolvers<void>();
    const { call } = service(async q => {
      if (q["tag"] === "stop") {
        if (stop === "earlier") await stopping.promise;
        return reply({ tag: "accepted", session, operation: q["operation"] }, last);
      }
      prompts.push(q);
      if (prompts.length > 1) return accepted(q);
      cut.resolve();
      throw new Error("cut");
    });
    const delivery = new Delivery("me", ledger, journal, call, () => true, () => {}, locks(), () => again.promise);
    const service_ = new Service((p, i) => delivery.call(p, i));
    const halt = () => service_.command({ tag: "stop", session, operation: "halt", prompt: "first" }, old);
    const first = stop === "earlier" ? halt() : undefined;
    await Bun.sleep(5);
    const sent = service_.command({ tag: "prompt", session, operation: "op", text: "x" }, old);
    await cut.promise;
    stopping.resolve();
    await (stop === "later" ? halt() : first);
    await Bun.sleep(5);
    again.resolve();
    expect((await sent).tag).toBe("ok");
    expect(prompts.map(q => q["pause_mark"])).toEqual([undefined, stop === "earlier" ? last : old]);
    expect(journal.rows).toEqual([]);
  });
