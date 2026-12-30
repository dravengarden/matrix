import { expect, test } from "bun:test";
import {
  Refusal,
  type T_Proposal,
} from "../../../contract/contract.generated.ts";
import { decodeState, Refusal as Bad } from "../contract.generated.ts";
import { propose, view } from "../index.ts";
import providers from "../providers.json";
import { fake } from "./fake.ts";
import { Native } from "./history.ts";

const provider = { id: "test", digest: "a".repeat(64), enabled: true };
const admission = { held: false, brake: false, spaced: true };
const create = { tag: "create", session: "s", provider, admission };
const start = { tag: "start", provider, admission };
const stop = { tag: "stop", prompt: "p" };
const approve = {
  tag: "approve",
  by: "person",
  request: "r",
  sequence: 1,
  epoch: 1,
  option: "yes",
};
const question = {
  tag: "question",
  request: "r",
  text: "Continue?",
  options: ["yes", "no"],
};
const no = { tag: "not_written", proof: "link_down" };
const submit = (id: string, text = id) => ({
  tag: "submit",
  prompt: { id, text, by: "person", notify: "other" },
});

class Run {
  state = "";
  count = 0;
  native = new Native();
  get cursor() {
    const s = decodeState(JSON.parse(this.state));
    if (s instanceof Bad) throw new Error("state unreadable");
    return s.cursor;
  }
  send(input: unknown): T_Proposal {
    const r = propose(
      {
        input_id: "event-" + ++this.count,
        now_ms: 0,
        state: this.state,
        input,
      },
      fake,
    );
    if (r instanceof Refusal) throw new Error("turn refused: " + r.rule);
    this.native.commit(input, r);
    this.state = r.state;
    return r;
  }
  cmd(c: unknown) {
    return this.send({ tag: "message", payload: JSON.stringify(c) });
  }
  result(
    id: string | undefined = this.cursor.attempt_id,
    outcome: unknown = { tag: "written" },
  ) {
    return this.send({ tag: "effect_result", attempt_id: id, outcome });
  }
  event(body: object, sequence: number, override: object = {}) {
    const { epoch, attempt_id } = this.cursor;
    const source = { session: "s", epoch, attempt_id, sequence, ...override };
    if (
      "text" in body &&
      typeof body.text === "string" &&
      "tag" in body &&
      body.tag === "finished"
    ) {
      const reply_id = "reply-" + sequence;
      this.native.replies.set(reply_id, body.text);
      return this.send({
        tag: "worker_event",
        payload: JSON.stringify({
          tag: "finished",
          source,
          reply: { prompt: this.cursor.current, reply_id },
        }),
      });
    }
    return this.send({
      tag: "worker_event",
      payload: JSON.stringify({
        ...this.native.question(source, body),
        source,
      }),
    });
  }
  running() {
    this.cmd(create);
    this.result();
    this.cmd(submit("p"));
    this.result();
  }
}

test("1 idle exit matches the session and epoch without an attempt", () => {
  const s = new Run();
  s.running();
  s.event({ tag: "finished", text: "done" }, 1);
  expect<unknown>(s.cursor.phase).toBe("ready");
  for (const wrong of [{ session: "other" }, { epoch: 2 }]) {
    s.event({ tag: "exit" }, 2, wrong);
    expect<unknown>(s.cursor.phase).toBe("ready");
  }
  s.event({ tag: "exit" }, 2);
  expect<unknown>(s.cursor.phase).toBe("cold");
  expect<unknown>(s.cmd(submit("second")).effects).toHaveLength(0);
  s.cmd({ tag: "resume", by: "person" });
  expect<unknown>(s.cmd(start).effects[0]?.kind).toBe("start_worker");
});

test("2 a reply beyond the body limit ends its turn and drains the queue", () => {
  const s = new Run();
  s.running();
  s.cmd(submit("q"));
  const text = "🦀".repeat(8193);
  const r = s.event({ tag: "finished", text }, 1);
  expect<unknown>(r.effects.map((e) => e.kind)).toEqual([
    "notify",
    "write_prompt",
  ]);
  expect<unknown>(s.cursor.current).toBe("q");
  expect(s.native.replies.get("reply-1")).toBe(text);
  expect<unknown>(s.native.notices[0]?.reply?.reply_id).toBe("reply-1");
  expect<unknown>(JSON.stringify(r)).not.toContain("🦀");
});

test("3 stop can be requested again after proof of no write", () => {
  const s = new Run();
  s.running();
  s.cmd(submit("next"));
  const a = s.cmd(stop).effects[0];
  expect<unknown>(a?.kind).toBe("stop");
  s.result(a?.effect_id, no);
  const b = s.cmd(stop).effects[0];
  expect<unknown>(b?.kind).toBe("stop");
  expect<unknown>(b?.effect_id).not.toBe(a?.effect_id);
  s.result(b?.effect_id, { tag: "unknown" });
  const c = s.cmd(stop).effects[0];
  expect<unknown>(c?.kind).toBe("stop");
  expect<unknown>(c?.effect_id).not.toBe(b?.effect_id);
  s.result(b?.effect_id, no);
  expect<unknown>(s.cursor.stop_id).toBe(c?.effect_id);
  expect<unknown>(s.cursor.queue).toEqual(["next"]);
});

test("3 stop after the gap closes does not release the queue", () => {
  const s = new Run();
  s.running();
  s.cmd(submit("next"));
  s.event({ tag: "echo" }, 2);
  expect<unknown>(s.cmd(stop).effects).toHaveLength(0);
  s.event({ tag: "echo" }, 1);
  s.event({ tag: "echo" }, 2);
  expect<unknown>(s.cmd(stop).effects[0]?.kind).toBe("stop");
  expect<unknown>(s.cursor.queue).toEqual(["next"]);
});

test("4 many full turns and notices leave room for every end", () => {
  const s = new Run();
  s.cmd(create);
  s.result();
  for (let i = 1; i <= 140; i++) {
    s.cmd(submit("p" + i, "x".repeat(4000)));
    s.result();
    const r = s.event({ tag: "finished", text: "y".repeat(4000) }, i);
    expect<unknown>(r.effects[0]?.kind).toBe("notify");
    expect<unknown>(s.cursor.phase).toBe("ready");
  }
  expect(s.state.length).toBeLessThan(1024);
});

test("AB native text never enters the state or write payload", () => {
  const s = new Run();
  s.cmd(create);
  s.result();
  const r = s.cmd(submit("id", "private words"));
  expect(JSON.stringify(r)).not.toContain("private words");
  expect<unknown>(s.native.texts.get("id")).toBe("private words");
});

for (const reason of ["blank", "duplicate", "restored", "limit"]) {
  test("5 not accepted is explicit at " + reason, () => {
    const s = new Run();
    s.cmd(create);
    if (reason === "restored") s.cmd({ tag: "restart", restored: true });
    if (reason === "duplicate") s.cmd(submit("id"));
    if (reason === "limit")
      for (let i = 0; i < 128; i++) s.cmd(submit("q" + i));
    const before = s.state;
    const n = s.native.texts.size;
    const r = s.cmd(submit("id", reason === "blank" ? " " : "new text"));
    expect<unknown>(r.answer?.tag).toBe("not_accepted");
    if (r.answer?.tag === "not_accepted")
      expect(r.answer.reason.length).toBeGreaterThan(0);
    expect(s.state).toBe(before);
    expect<unknown>(r.effects).toHaveLength(0);
    expect(s.native.texts.size).toBe(n);
  });
}

test("6 a person can answer again only after proof of no write", () => {
  const s = new Run();
  s.running();
  s.event(question, 1);
  const a = s.cmd(approve).effects[0];
  expect<unknown>(a?.kind).toBe("answer_permission");
  s.result(a?.effect_id, { tag: "unknown" });
  expect<unknown>(s.cmd(approve).effects).toHaveLength(0);
  s.result(a?.effect_id, no);
  const b = s.cmd({ ...approve, option: "no" }).effects[0];
  expect<unknown>(b?.kind).toBe("answer_permission");
  expect<unknown>(b?.effect_id).not.toBe(a?.effect_id);
  s.result(a?.effect_id, no);
  expect<unknown>(s.cmd(approve).effects).toHaveLength(0);
});

test("AA a thrown turn cannot poison another session's accepted command", () => {
  const frame = {
    input_id: "in",
    now_ms: 1,
    state: "",
    input: { tag: "message", payload: JSON.stringify(create) },
  };
  expect(
    propose(frame, () => {
      throw new Error("fixture");
    }),
  ).toBeInstanceOf(Refusal);
  const other = propose(
    {
      ...frame,
      input: {
        tag: "message",
        payload: JSON.stringify({ ...create, session: "other" }),
      },
    },
    fake,
  );
  if (other instanceof Refusal) throw new Error("unrelated refusal");
  expect<unknown>(other.answer?.tag).toBe("accepted");
  expect<unknown>(other.effects[0]?.kind).toBe("start_worker");
});

test("AD native prompt and start states survive an unavailable Pack", () => {
  for (const start of [
    "held",
    "waiting",
    "starting",
    "ready",
    "refused",
    "unknown",
  ]) {
    const states = [
      "waiting",
      "being_sent",
      "running",
      "answered",
      "ended_without_reply",
      "not_sent",
      "unknown",
    ];
    const v = view("", {
      session: "s",
      start: { status: start, reason: "detail" },
      items: states.map((status, i) => ({
        id: "p" + i,
        text: "text" + i,
        status,
        reason: "detail",
      })),
      attempts: [],
      notices: [],
    });
    if (v instanceof Bad) throw new Error("incomplete states");
    expect<unknown>(v.start?.status).toBe(start);
    expect<unknown>(v.items.map((x) => x.location)).toEqual(states);
    expect<unknown>(v.items[5]?.text).toBe("text5");
  }
});

test("AC blank creation has no waiting state", () => {
  const r = propose(
    {
      input_id: "create",
      now_ms: 0,
      state: "",
      input: {
        tag: "message",
        payload: JSON.stringify({ ...create, first: submit("p", " ").prompt }),
      },
    },
    fake,
  );
  if (r instanceof Refusal) throw new Error("missing command answer");
  expect<unknown>(r.answer?.tag).toBe("not_accepted");
  expect<unknown>(r.state).toBe("");
  expect<unknown>(r.effects).toHaveLength(0);
});

test("6 written approval cannot reopen on a contradictory late result", () => {
  const s = new Run();
  s.running();
  s.event(question, 1);
  const id = s.cmd(approve).effects[0]?.effect_id;
  s.result(id);
  s.result(id, no);
  expect<unknown>(s.cmd(approve).effects).toHaveLength(0);
});

test("a core reply cannot reissue a prompt with an assigned attempt", () => {
  const s = new Run();
  s.running();
  const input = { tag: "message", payload: JSON.stringify(submit("second")) };
  const r = propose(
    { state: s.state, input_id: "attempt", now_ms: 1, input },
    (call) => ({
      code: "accepted",
      state: { ...call.state, phase: "writing", attempt_id: call.next },
      action: "write_prompt",
    }),
  );
  expect(r).toBeInstanceOf(Refusal);
});

test("AC disabled provider refuses creation without a start", () => {
  const s = new Run();
  const r = s.cmd({ ...create, provider: { ...provider, enabled: false } });
  expect<unknown>(r.answer?.tag).toBe("not_accepted");
  expect(s.state).toBe("");
  expect<unknown>(r.effects).toHaveLength(0);
});

test("4 maximal identifiers leave room for Stop and completion at capacity", () => {
  const s = new Run();
  s.running();
  for (let i = 0; i < 128; i++) {
    const prompt = {
      id: String(i).padStart(256, "p"),
      text: "x",
      by: "person",
      notify: "n".repeat(256),
    };
    const r = s.cmd({ tag: "submit", prompt });
    if (r.answer?.tag === "not_accepted") break;
  }
  expect(s.cursor.queue.length).toBeGreaterThan(100);
  expect(s.cursor.queue.length).toBeLessThan(127);
  expect<unknown>(s.cmd(stop).effects[0]?.kind).toBe("stop");
  expect<unknown>(s.event({ tag: "finished" }, 1).effects[0]?.kind).toBe(
    "notify",
  );
  expect<unknown>(s.cursor.phase).toBe("ready");
  expect(s.cursor.stopped).toBe(true);
});

test("AT 300 written answers leave no questions in one running turn", () => {
  const s = new Run();
  s.running();
  for (let sequence = 1; sequence <= 300; sequence++) {
    const request = "q" + sequence;
    s.event({ ...question, request, text: "x".repeat(4000) }, sequence);
    const id = s.cmd({ ...approve, sequence, request }).effects[0]?.effect_id;
    if (id === undefined) throw new Error("missing answer");
    s.result(id);
  }
  expect(s.state.length).toBeLessThan(1024);
  expect<unknown>(s.cursor.phase).toBe("running");
  s.event({ tag: "finished" }, 301);
  expect<unknown>(s.cursor.phase).toBe("ready");
});

test("AT a 64 KiB question remains readable and leaves state after written", () => {
  const s = new Run();
  s.running();
  const text = "z".repeat(65536);
  s.event({ ...question, text }, 1);
  expect(s.state).not.toContain("zzzz");
  const v = view(s.state, s.native.snapshot());
  if (v instanceof Bad) throw new Error("history");
  expect<unknown>(v.waitingForPerson[0]?.question.text).toBe(text);
  const id = s.cmd(approve).effects[0]?.effect_id;
  if (id === undefined) throw new Error("missing answer");
  s.result(id);
  expect(s.state).not.toContain("request");
});

for (const id of ["codex", "antigravity", "claude"]) {
  test("AU agent prompt after normal idle exit for " + id, () => {
    const s = new Run();
    const selected = {
      ...provider,
      id,
      idle_restart: providers.find((p) => p.id === id)?.idle_restart ?? false,
    };
    s.cmd({ ...create, provider: selected });
    s.result();
    s.cmd(submit("first"));
    s.result();
    s.event({ tag: "finished" }, 1);
    expect<unknown>(
      s.event({ tag: "exit", normal_idle: true }, 2).effects,
    ).toHaveLength(0);
    s.cmd({ tag: "restart", restored: false });
    const r = s.cmd({
      tag: "submit",
      prompt: { ...submit("second").prompt, by: "agent" },
      start: { provider: selected, admission },
    });
    expect<unknown>(r.answer?.tag).toBe("accepted");
    expect<unknown>(r.effects.map((e) => e.kind)).toEqual(
      id === "claude" ? [] : ["start_worker"],
    );
    if (id !== "claude")
      expect<unknown>(s.result().effects[0]?.kind).toBe("write_prompt");
  });
}

test("AU unexpected, busy, unknown and stopped exits stay closed even with fresh admission", () => {
  for (const scenario of [
    "unexpected",
    "busy",
    "unknown",
    "stopped",
    "starting",
  ]) {
    const s = new Run();
    const selected = { ...provider, id: "codex", idle_restart: true };
    s.cmd({ ...create, provider: selected });
    if (scenario !== "starting") s.result();
    let sequence = 1;
    if (
      scenario === "busy" ||
      scenario === "unknown" ||
      scenario === "stopped"
    ) {
      s.cmd(submit("p"));
      if (scenario === "unknown") s.result(undefined, { tag: "unknown" });
      else s.result();
      if (scenario === "stopped") {
        s.cmd(stop);
        s.event({ tag: "finished" }, sequence++);
      }
    }
    s.event({ tag: "exit", normal_idle: scenario !== "unexpected" }, sequence);
    const r = s.cmd({
      ...submit("next"),
      start: { provider: selected, admission },
    });
    expect<unknown>(r.effects).toHaveLength(0);
    expect(s.cursor.stopped).toBe(true);
    expect<unknown>(s.cursor.queue).toEqual(["next"]);
    expect<unknown>(
      s.cmd({ ...start, provider: selected }).effects,
    ).toHaveLength(0);
  }
});

test("AU a refused idle restart keeps accepted prompts for a person", () => {
  const selected = { ...provider, id: "codex", idle_restart: true };
  for (const gate of [
    { provider: selected, admission: { ...admission, held: true } },
    { provider: selected, admission: { ...admission, spaced: false } },
    { provider: selected, admission: { ...admission, brake: true } },
    { provider: { ...selected, id: "different" }, admission },
    { provider: { ...selected, enabled: false }, admission },
    { provider: { ...selected, idle_restart: false }, admission },
    undefined,
  ]) {
    const s = new Run();
    s.cmd({ ...create, provider: selected });
    s.result();
    s.event({ tag: "exit", normal_idle: true }, 1);
    const r = s.cmd({ ...submit("p"), start: gate });
    expect<unknown>(r.answer?.tag).toBe("accepted");
    expect<unknown>(r.effects).toHaveLength(0);
    expect<unknown>(
      s.cmd({ ...submit("q"), start: { provider: selected, admission } })
        .effects,
    ).toHaveLength(0);
    expect<unknown>(s.cursor.queue).toEqual(["p", "q"]);
    expect(s.cursor.stopped).toBe(true);
  }
});

test("AT native question text cannot cross attempts, requests or sessions", () => {
  const s = new Run();
  s.running();
  s.event(question, 1);
  const row = s.native.questions[0];
  if (row === undefined) throw new Error("missing native question");
  for (const wrong of [
    { session: "other" },
    { attempt_id: "other" },
    { epoch: 2 },
    { sequence: 2 },
  ]) {
    s.native.questions[0] = { ...row, source: { ...row.source, ...wrong } };
    const v = view(s.state, s.native.snapshot());
    if (v instanceof Bad) throw new Error("history");
    expect(v.waitingForPerson[0]?.question.text).toBeUndefined();
  }
  for (const request of ["other", "r"]) {
    s.native.questions[0] = { ...row, request };
    if (request === "r") s.native.questions.push(row);
    const v = view(s.state, s.native.snapshot());
    if (v instanceof Bad) throw new Error("history");
    expect(v.waitingForPerson[0]?.question.text).toBeUndefined();
  }
});

test("AU a provider without opt-in cannot be restarted by changing just the new gate", () => {
  const s = new Run();
  s.cmd(create);
  s.result();
  s.event({ tag: "exit", normal_idle: true }, 1);
  const r = s.cmd({
    ...submit("p"),
    start: { provider: { ...provider, idle_restart: true }, admission },
  });
  expect<unknown>(r.effects).toHaveLength(0);
  expect(s.cursor.stopped).toBe(true);
});

test("a person's new prompt releases only a Stop hold", () => {
  const s = new Run();
  s.running();
  s.result(s.cmd(stop).effects[0]?.effect_id);
  s.event({ tag: "finished" }, 1);
  expect<unknown>(s.cmd(submit("fresh")).effects[0]?.kind).toBe("write_prompt");
  expect<unknown>(s.cursor.current).toBe("fresh");
});

test("a stopped queue needs the person's exact choice", () => {
  for (const action of ["send_all", "drop"]) {
    const s = new Run();
    s.running();
    s.cmd(submit("older"));
    s.result(s.cmd(stop).effects[0]?.effect_id);
    s.event({ tag: "finished" }, 1);
    const held = s.state;
    expect<unknown>(s.cmd(submit("fresh")).answer?.tag).toBe("not_accepted");
    expect(s.state).toBe(held);
    const choice = {
      ...submit("fresh"),
      after_stop: { action, prompts: ["older"] },
    };
    expect<unknown>(
      s.cmd({ ...choice, after_stop: { action, prompts: ["stale"] } }).answer
        ?.tag,
    ).toBe("not_accepted");
    expect<unknown>(
      s.cmd({ ...choice, prompt: { ...choice.prompt, by: "agent" } }).answer
        ?.tag,
    ).toBe("not_accepted");
    expect(s.state).toBe(held);
    expect<unknown>(s.cmd(choice).effects[0]?.kind).toBe("write_prompt");
    expect<unknown>(s.cursor.current).toBe(
      action === "drop" ? "fresh" : "older",
    );
    expect<unknown>(s.cursor.queue).toEqual(action === "drop" ? [] : ["fresh"]);
  }
});

test("turn-only Stop waits for the exact end, then drains once in order", () => {
  for (const held of [false, true]) {
    const s = new Run();
    s.running();
    s.event(question, 1);
    s.cmd(submit("q"));
    s.cmd(submit("r"));
    if (held) {
      s.cmd(stop);
      s.result(s.cursor.stop_id);
    }
    const halt = s.cmd({ ...stop, turn_only: true });
    expect<unknown>(halt.effects.map(e => e.kind)).toEqual(["stop"]);
    expect<unknown>(s.result(s.cursor.stop_id).effects).toHaveLength(0);
    const old = { attempt_id: s.cursor.attempt_id };
    expect<unknown>(s.event({ tag: "finished" }, 2, { attempt_id: "wrong" }).effects).toHaveLength(0);
    expect<unknown>(s.cursor.current).toBe("p");
    s.event({ tag: "finished" }, 2);
    expect<unknown>(s.cursor.current).toBe(held ? undefined : "q");
    expect<unknown>(s.cursor.queue).toEqual(held ? ["q", "r"] : ["r"]);
    expect<unknown>(s.event({ tag: "finished" }, 2, old).effects).toHaveLength(0);
  }
});

test("an uncertain turn cancellation and a worker exit never start the next prompt", () => {
  const s = new Run();
  s.running();
  s.cmd(submit("later"));
  s.cmd({ ...stop, turn_only: true });
  const id = s.cursor.stop_id;
  expect<unknown>(s.result(id, { tag: "unknown" }).effects).toHaveLength(0);
  expect<unknown>(s.event({ tag: "exit" }, 1).effects).toHaveLength(0);
  expect<unknown>(s.result(id).effects).toHaveLength(0);
  expect<unknown>(s.cursor.queue).toEqual(["later"]);
  expect(s.cursor.stopped).toBe(true);
});
