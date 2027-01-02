// Story adapted from matrix/delivery-born-story at b47100cef542a3f6701dbfb97eb3c30a9b9db2e1.
import manifest from "../manifest.json";
import providers from "../providers.json";
import { decodeManifest } from "../../../contract/contract.generated.ts";
import { expect, test } from "bun:test";
import {
  Refusal,
  type T_Proposal,
} from "../../../contract/contract.generated.ts";
import { Native } from "./history.ts";
import { decodeState, Refusal as Bad } from "../contract.generated.ts";
import { propose, view } from "../index.ts";
import { fake } from "./fake.ts";

const admission = { held: false, spaced: true, brake: false };
const provider = { id: "sample", digest: "a".repeat(64), enabled: true };
const first = {
  id: "one",
  text: "first text",
  by: "agent",
  notify: "initiator",
};
const create = { tag: "create", session: "s", provider, admission, first };
const restart = { tag: "restart", restored: false };
const stop = { tag: "stop", prompt: "three" };
const question = {
  tag: "question",
  request: "r",
  text: "Continue?",
  options: ["yes", "no"],
};
const answer = {
  tag: "approve",
  by: "person",
  epoch: 1,
  sequence: 1,
  request: "r",
  option: "yes",
};
const finish = { tag: "finished" };
const start = { tag: "start", admission, provider };
function submit(id: string) {
  return { tag: "submit", prompt: { ...first, id, text: id } };
}
function frame(state: string, input: unknown, input_id: string) {
  return { input_id, input, now_ms: 12, state };
}
function message(payload: unknown) {
  return { tag: "message", payload: JSON.stringify(payload) };
}

class Story {
  state = "";
  count = 0;
  native = new Native();
  read(data = this.state) {
    const v = view(data, this.native.snapshot());
    if (v instanceof Bad) throw new Error("bad state");
    return v;
  }
  get data() {
    const state = decodeState(JSON.parse(this.state));
    if (state instanceof Bad) throw new Error("bad state");
    return state;
  }
  send(input: unknown): T_Proposal {
    const a = frame(this.state, input, "in-" + ++this.count);
    const result = propose(a, fake);
    if (result instanceof Refusal)
      throw new Error("refused " + JSON.stringify(input));
    // A crash before commit replays the same input. The whole proposal must agree.
    expect<unknown>(propose(a, fake)).toEqual(result);
    this.native.commit(input, result);
    this.state = result.state;
    return result;
  }
  command(c: unknown) {
    return this.send(message(c));
  }
  result(id: string | undefined, outcome: unknown = { tag: "written" }) {
    return this.send({ tag: "effect_result", attempt_id: id, outcome });
  }
  event(event: unknown, sequence: number, override: object = {}) {
    const c = this.data.cursor;
    const source = {
      session: this.data.session,
      epoch: c.epoch,
      attempt_id: c.attempt_id,
      sequence,
      ...override,
    };
    return this.send({
      tag: "worker_event",
      payload: JSON.stringify({
        source,
        ...(event === finish
          ? { reply: { prompt: c.current, reply_id: "reply-" + sequence } }
          : {}),
        ...(typeof event === "object" && event !== null
          ? this.native.question(source, event)
          : {}),
      }),
    });
  }
  boot() {
    const created = this.command(create);
    expect<unknown>(created.effects.map((e) => e.kind)).toEqual([
      "start_worker",
    ]);
    const write = this.result(this.data.cursor.attempt_id);
    expect<unknown>(write.effects.map((e) => e.kind)).toEqual(["write_prompt"]);
    this.result(this.data.cursor.attempt_id);
  }
}

for (const cut of ["during", "after"]) {
  test("born story: restart " + cut + " second turn, stop holds fourth", () => {
    const s = new Story();
    s.boot();
    expect<unknown>(s.command(submit("two")).effects).toHaveLength(0);
    expect<unknown>(s.event(question, 1).effects).toHaveLength(0);
    const approved = s.command(answer);
    expect<unknown>(approved.effects.map((e) => e.kind)).toEqual([
      "answer_permission",
    ]);
    s.result(approved.effects[0]?.effect_id);
    const done = s.event(finish, 2);
    expect<unknown>(done.effects.map((e) => e.kind)).toEqual([
      "notify",
      "write_prompt",
    ]);
    expect<unknown>(s.native.notices[0]?.target).toBe("initiator");
    s.result(done.effects[0]?.effect_id);
    s.result(done.effects[1]?.effect_id);
    s.event({ ...question, request: "next" }, 3);
    if (cut === "during")
      expect<unknown>(s.command(restart).effects).toHaveLength(0);
    expect<unknown>(s.read().waitingForPerson[0]?.question.request).toBe(
      "next",
    );
    const approved2 = s.command({ ...answer, sequence: 3, request: "next" });
    expect<unknown>(approved2.effects.map((e) => e.kind)).toEqual([
      "answer_permission",
    ]);
    s.result(approved2.effects[0]?.effect_id);
    const second = s.event(finish, 4);
    expect<unknown>(second.effects.map((e) => e.kind)).toEqual(["notify"]);
    if (cut === "after")
      expect<unknown>(s.command(restart).effects).toHaveLength(0);
    expect<unknown>(s.command(restart).effects).toHaveLength(0);
    expect<unknown>(s.read().unconfirmed.map((n) => n.prompt)).toEqual(["two"]);
    s.result(second.effects[0]?.effect_id);
    expect<unknown>(s.read().notices.map((n) => n.status)).toEqual([
      "written",
      "written",
    ]);
    expect<unknown>(
      s.command(submit("three")).effects.map((e) => e.kind),
    ).toEqual(["write_prompt"]);
    s.result(s.data.cursor.attempt_id);
    s.command(submit("four"));
    const stopped = s.command(stop);
    expect<unknown>(stopped.effects.map((e) => e.kind)).toEqual(["stop"]);
    const repeated = s.command(stop);
    expect<unknown>(repeated.effects.map((e) => e.kind)).toEqual(["stop"]);
    s.result(stopped.effects[0]?.effect_id);
    expect<unknown>(s.data.cursor.stop_id).toBe(repeated.effects[0]?.effect_id);
    s.result(repeated.effects[0]?.effect_id);
    const settled = s.state;
    s.send(stopped.timers[0]?.timer);
    expect<unknown>(s.state).toBe(settled);
    expect<unknown>(s.event(finish, 5).effects.map((e) => e.kind)).toEqual([
      "notify",
    ]);
    expect<unknown>(s.command(restart).effects).toHaveLength(0);
    expect<unknown>(s.data.cursor.queue).toEqual(["four"]);
    expect<unknown>(s.native.texts.get("four")).toBe("four");
    expect<unknown>(
      s.command({ tag: "resume", by: "agent" }).effects,
    ).toHaveLength(0);
    expect<unknown>(
      s.command({ tag: "resume", by: "person" }).effects.map((e) => e.kind),
    ).toEqual(["write_prompt"]);
  });
}

test("approval is bound to the open question and commits with its timer", () => {
  const s = new Story();
  s.boot();
  s.event(question, 1);
  for (const bad of [
    { by: "agent" },
    { option: "other" },
    { sequence: 2 },
    { epoch: 2 },
    { request: "other" },
  ])
    expect<unknown>(s.command({ ...answer, ...bad }).effects).toHaveLength(0);
  const a = s.command(answer);
  const id = "548a0325accdd3af8a8f99dd80d67fafd34e9e1089e3b4d89d26533981f9e9e4";
  expect<unknown>(a.effects[0]?.effect_id).toBe(id);
  expect<unknown>(s.data.decisions[0]?.answer_id).toBe(id);
  expect<unknown>(a.timers).toEqual([
    {
      due_ms: 30012,
      timer: { tag: "timer", timer_id: id, payload: "answer_permission" },
    },
  ]);
  s.command(restart);
  expect<unknown>(s.command(answer).effects).toHaveLength(0);
  expect<unknown>(s.send(a.timers[0]?.timer).effects).toHaveLength(0);
  expect<unknown>(s.read().answers[0]?.status).toBe("unknown");
  s.result(id);
  expect<unknown>(s.read().answers[0]?.status).toBe("written");
  s.event(finish, 2);
  s.command(submit("two"));
  s.result(s.data.cursor.attempt_id);
  s.event({ ...question, request: "another" }, 3);
  expect<unknown>(s.command(answer).effects).toHaveLength(0);
  expect<unknown>(s.read().waitingForPerson[0]?.question.request).toBe(
    "another",
  );
});

test("notice settlement across shutdown preserves the full kept draft", () => {
  const s = new Story();
  s.boot();
  const done = s.event(finish, 1);
  const draft = "🦀".repeat(2000);
  const write = s.command({
    ...submit("two"),
    prompt: { ...first, id: "two", text: draft },
  });
  s.result(write.effects[0]?.effect_id, {
    tag: "not_written",
    proof: "refused",
  });
  s.command(restart);
  s.result(done.effects[0]?.effect_id);
  s.command(restart);
  expect<unknown>(s.read().unconfirmed.length).toBe(0);
  expect<unknown>(s.read().items[1]?.location).toBe("not_sent");
  expect<unknown>(s.read().items[1]?.text).toBe(draft);
  expect<unknown>(
    s.command({ tag: "resume", by: "person" }).effects,
  ).toHaveLength(0);
});

test("a prompt taken back with its call lets the queue go on", () => {
  for (const [proof, goes] of [
    ["call-taken-back", ["write_prompt"]],
    ["refused", []],
  ] as const) {
    const s = new Story();
    s.boot();
    s.event(finish, 1);
    const write = s.command(submit("two"));
    s.command(submit("three"));
    const settled = s.result(write.effects[0]?.effect_id, {
      tag: "not_written",
      proof,
    });
    expect<unknown>(settled.effects.map((e) => e.kind)).toEqual([...goes]);
    expect<unknown>(s.read().items[1]?.location).toBe("not_sent");
  }
});

test("a timer cannot settle a gap", () => {
  const s = new Story();
  s.command(create);
  const writing = s.result(s.data.cursor.attempt_id);
  s.command(submit("two"));
  expect<unknown>(s.event(finish, 2).effects).toHaveLength(0);
  expect<unknown>(s.data.cursor.missing_until).toBe(2);
  expect<unknown>(s.send(writing.timers[0]?.timer).effects).toHaveLength(0);
  s.command(restart);
  expect<unknown>(s.data.cursor.missing_until).toBe(2);
  expect<unknown>(s.data.cursor.phase).toBe("writing");
  s.event({ tag: "echo" }, 1);
  expect<unknown>(s.data.cursor.missing_until).toBe(2);
  expect<unknown>(s.event(finish, 2).effects.map((e) => e.kind)).toEqual([
    "notify",
    "write_prompt",
  ]);
  expect<unknown>(s.data.cursor.missing_until).toBe(0);
});

test("cold inbox is independent of a second session", () => {
  const cold = new Story(),
    hot = new Story();
  expect<unknown>(
    cold.command({
      ...create,
      session: "other",
      admission: { ...admission, held: true },
    }).effects,
  ).toHaveLength(0);
  hot.boot();
  hot.event(finish, 1);
  expect<unknown>(hot.read().items[0]?.location).toBe("answered");
  expect<unknown>(cold.data.cursor.phase).toBe("cold");
  expect<unknown>(cold.read().items[0]?.location).toBe("waiting");
});

test("stalled notices have independent deadlines and exits preserve oldest first", () => {
  const s = new Story();
  s.boot();
  const one = s.event(finish, 1);
  s.command(submit("two"));
  s.result(s.data.cursor.attempt_id);
  const two = s.event(finish, 2);
  expect<unknown>(two.effects[0]?.kind).toBe("notify");
  expect<unknown>(one.timers[0]?.timer.timer_id).not.toBe(
    two.timers[0]?.timer.timer_id,
  );
  s.command(submit("three"));
  s.result(s.data.cursor.attempt_id);
  s.event({ tag: "exit" }, 3);
  s.command(restart);
  expect<unknown>(s.read().unconfirmed.map((n) => n.prompt)).toEqual([
    "one",
    "two",
  ]);
  s.result(two.effects[0]?.effect_id);
  s.send(one.timers[0]?.timer);
  expect<unknown>(s.read().notices.map((n) => n.status)).toEqual([
    "unknown",
    "written",
  ]);
  expect<unknown>(s.read().unconfirmed.map((n) => n.prompt)).toEqual(["one"]);
});

test("foreign echoes only log, even during recovery", () => {
  const s = new Story();
  s.command(create);
  const w = s.result(s.data.cursor.attempt_id);
  s.send(w.timers[0]?.timer);
  const before = s.state;
  for (const o of [
    { session: "foreign" },
    { epoch: 2 },
    { attempt_id: "other" },
  ]) {
    const ignored = s.event({ tag: "echo" }, 1, o);
    expect<unknown>(ignored.log[0]).toContain("unrelated");
    expect<unknown>(s.state).toBe(before);
  }
  expect<unknown>(s.read().items[0]?.location).toBe("unknown");
  s.event({ tag: "echo" }, 1);
  expect<unknown>(s.read().items[0]?.location).toBe("unknown");
  s.result(w.effects[0]?.effect_id);
  expect<unknown>(s.read().items[0]?.location).toBe("running");
});

test("each new start passes all gates, late results cannot settle it", () => {
  const s = new Story();
  s.command(create);
  const old = s.data.cursor.attempt_id;
  expect<unknown>(s.command(start).effects).toHaveLength(0);
  s.result(old, { tag: "not_written", proof: "no_worker" });
  for (const [gate, reason] of [
    [{ held: true }, "hold"],
    [{ spaced: false }, "permitted"],
    [{ brake: true }, "paused"],
  ] as const) {
    const denied = s.command({
      ...start,
      admission: { ...admission, ...gate },
    });
    expect<unknown>(denied.effects).toHaveLength(0);
    expect<unknown>(denied.log[0]).toContain(reason);
  }
  const retry = s.command(start);
  expect<unknown>(retry.effects[0]?.kind).toBe("start_worker");
  expect<unknown>(retry.effects[0]?.class).toBe("lookup");
  expect<unknown>(s.data.cursor.attempt_id).not.toBe(old);
  const before = s.state;
  expect<unknown>(s.result(old).effects).toHaveLength(0);
  expect<unknown>(s.state).toBe(before);
  s.send(retry.timers[0]?.timer);
  expect<unknown>(s.read().start?.reason).toContain("Start unknown");
  expect<unknown>(s.command(start).effects).toHaveLength(0);
});

test("unknown delivery preserves the text without automatic resend", () => {
  const s = new Story();
  s.command(create);
  const w = s.result(s.data.cursor.attempt_id);
  expect<unknown>(w.effects[0]?.class).toBe("lookup");
  s.result(w.effects[0]?.effect_id, {
    tag: "not_written",
    proof: "held_as_draft",
  });
  expect<unknown>(s.data.cursor.phase).toBe("uncertain");
  expect<unknown>(s.read().items[0]).toEqual({
    id: "one",
    text: first.text,
    location: "unknown",
    reason: "Delivery unknown.",
  });
  expect<unknown>(s.command(restart).effects).toHaveLength(0);
  expect<unknown>(
    s.command({ tag: "resume", by: "person" }).effects,
  ).toHaveLength(0);
  expect<unknown>(
    s.command({ tag: "submit", prompt: first }).effects,
  ).toHaveLength(0);
});

test("older copy freezes pending work", () => {
  const s = new Story();
  s.command(create);
  s.result(s.data.cursor.attempt_id);
  const id = s.data.cursor.attempt_id;
  s.command({ ...restart, restored: true });
  expect<unknown>(s.read().items[0]?.location).toBe("unknown");
  const before = s.state;
  s.result(id);
  s.command(start);
  s.command(restart);
  s.command({ tag: "resume", by: "person" });
  expect<unknown>(s.state).toBe(before);
});

test("invalid data and untrusted core replies produce no proposal", () => {
  for (const raw of [
    "{",
    "{}",
    '{"tag":"start","tag":"stop"}',
    JSON.stringify({ ...create, extra: 1 }),
  ]) {
    expect<unknown>(
      propose(frame("", { tag: "message", payload: raw }, "id"), fake),
    ).toBeInstanceOf(Refusal);
  }
  expect<unknown>(
    propose(frame("", message(create), "id"), () => ({ code: "accepted" })),
  ).toBeInstanceOf(Refusal);
  expect<unknown>(
    propose(frame("", message(create), "id"), (call) => ({
      state: call.state,
      action: "write_prompt",
      code: "accepted",
    })),
  ).toBeInstanceOf(Refusal);
  expect<unknown>(view("bad", {})).toBeInstanceOf(Bad);
});

test("empty creation accepts the first text later, stale stop cannot stop it", () => {
  const s = new Story();
  s.command({ tag: "create", session: "s", admission, provider });
  expect<unknown>(s.result(s.data.cursor.attempt_id).effects).toHaveLength(0);
  expect<unknown>(s.command(submit("later")).effects[0]?.kind).toBe(
    "write_prompt",
  );
  expect<unknown>(s.command(stop).effects).toHaveLength(0);
  expect<unknown>(s.data.cursor.stopped).toBe(false);
  expect<unknown>(s.command(submit("later")).effects).toHaveLength(0);
  expect<unknown>(s.data.prompts).toHaveLength(1);
});

test("admitted starts continue across restarts until the authority brakes", () => {
  const s = new Story();
  s.command(create);
  for (let i = 1; i <= 6; i++) {
    s.result(s.data.cursor.attempt_id, {
      tag: "not_written",
      proof: "no_worker",
    });
    s.command(restart);
    const a = s.command(start);
    expect<unknown>(a.effects.length).toBe(1);
    expect<unknown>(a.answer?.tag).toBe("accepted");
  }
  s.result(s.data.cursor.attempt_id, { tag: "not_written", proof: "no_worker" });
  const blocked = s.command({ ...start, admission: { ...admission, brake: true } });
  expect<unknown>(blocked.effects).toHaveLength(0);
  expect<unknown>(blocked.answer?.tag).toBe("not_accepted");
});

test("an old decision cannot answer a reused request after worker replacement", () => {
  const s = new Story();
  s.boot();
  s.event(question, 1);
  s.event({ tag: "exit" }, 2);
  expect<unknown>(s.read().waitingForPerson).toHaveLength(0);
  s.command(submit("second"));
  s.command({ tag: "resume", by: "person" });
  s.command(start);
  s.result(s.data.cursor.attempt_id);
  s.result(s.data.cursor.attempt_id);
  s.event(question, 3);
  expect<unknown>(s.command(answer).effects).toHaveLength(0);
  expect<unknown>(
    s.command({ ...answer, epoch: 2, sequence: 3 }).effects[0]?.kind,
  ).toBe("answer_permission");
});

test("every accepted text stays visible when a new submission is refused", () => {
  const s = new Story();
  s.boot();
  const original = s.state;
  for (const p of [
    { ...first, text: "conflict" },
    { ...first, id: "empty", text: " " },
  ]) {
    const refused = s.command({ tag: "submit", prompt: p });
    expect<unknown>(refused.effects).toHaveLength(0);
    expect<unknown>(refused.log[0]).not.toBe("Accepted.");
    expect<unknown>(s.state).toBe(original);
  }
  expect<unknown>(s.data.provider).toEqual(provider);
});

test("unsupported entry is refused before acceptance with a fixed reason", () => {
  const s = new Story();
  s.boot();
  const denied = propose(
    frame(
      s.state,
      message({ tag: "steer", text: "private words" }),
      "unsupported",
    ),
    fake,
  );
  expect<unknown>(denied).toBeInstanceOf(Refusal);
  expect<unknown>(denied).toHaveProperty(
    "rule",
    "Unsupported or malformed session command.",
  );
  expect<unknown>(JSON.stringify(denied)).not.toContain("private words");
});

test("the manifest decodes and each configured provider runs the same story in isolation", () => {
  expect<unknown>(decodeManifest(manifest)).toEqual(manifest);
  expect<unknown>(providers.map((p) => p.enabled)).toEqual([true, false]);
  for (const p of providers) {
    const s = new Story();
    const fixture = { ...provider, id: p.id };
    const created = s.command({ ...create, provider: fixture });
    expect<unknown>(created.effects[0]?.kind).toBe("start_worker");
    s.result(s.data.cursor.attempt_id);
    s.result(s.data.cursor.attempt_id);
    s.event(finish, 1);
    expect<unknown>(s.data.provider).toEqual(fixture);
    expect<unknown>(s.read().items[0]?.location).toBe("answered");
  }
});

test("native history survives missing, unreadable or stale Pack state", () => {
  const s = new Story();
  s.command(create);
  const stale = s.state;
  const w = s.result(s.data.cursor.attempt_id);
  const id = w.effects[0]?.effect_id;
  if (id === undefined) throw new Error("expected a write");
  s.native.attempts.set(id, "held_as_draft");
  for (const data of ["", "bad", stale, s.state]) {
    const v = s.read(data);
    expect<unknown>(v.items).toEqual([
      {
        id: "one",
        text: first.text,
        location: "unknown",
        reason: "Delivery unknown.",
      },
    ]);
  }
  s.native.attempts.delete(id);
  expect<unknown>(s.read().items[0]?.location).toBe("unknown");
  s.native.attempts.set(id, "written");
  expect<unknown>(s.read("bad").items[0]?.location).toBe("running");
  expect<unknown>(s.read("bad").packAvailable).toBe(false);
});

test("lost create allows lookup only and keeps the original attempt visible", () => {
  const s = new Story();
  const a = s.command(create);
  const id = a.effects[0]?.effect_id;
  expect<unknown>(a.effects[0]?.class).toBe("lookup");
  expect<unknown>(s.result(id, { tag: "unknown" }).effects).toHaveLength(0);
  for (const command of [restart, create, start, submit("two"), start]) {
    expect<unknown>(s.command(command).effects).toHaveLength(0);
    expect<unknown>(s.read().start?.id).toBe(id);
    expect<unknown>(s.read().start?.reason).toContain("Start unknown");
  }
  expect<unknown>(s.result(id).effects.map((e) => e.kind)).toEqual([
    "write_prompt",
  ]);
  expect<unknown>(s.read().start?.status).toBe("ready");
});

test("a native notice result and a timer cannot overwrite actor text or decide delivery", () => {
  const s = new Story();
  s.boot();
  const done = s.event(finish, 1);
  const before = s.state;
  expect<unknown>(before).not.toContain('"location"');
  expect<unknown>(before).not.toContain('"progress"');
  s.result(done.effects[0]?.effect_id);
  s.send(done.timers[0]?.timer);
  expect<unknown>(s.state).toBe(before);
  expect<unknown>(s.read().unconfirmed).toHaveLength(0);
});

test("a replacement provider digest takes over only on an admitted new worker", () => {
  const s = new Story();
  const selected = { ...provider, id: "third" };
  const next = { ...selected, digest: "b".repeat(64) };
  s.command({ ...create, provider: selected });
  const replace = { ...start, provider: next };
  expect<unknown>(s.command(replace).effects).toHaveLength(0);
  expect<unknown>(s.data.provider).toEqual(selected);
  s.result(s.data.cursor.attempt_id);
  s.result(s.data.cursor.attempt_id);
  expect<unknown>(s.command(replace).effects).toHaveLength(0);
  expect<unknown>(s.data.provider).toEqual(selected);
  s.event({ tag: "exit" }, 1);
  s.command({ tag: "resume", by: "person" });
  for (const denied of [
    { ...next, enabled: false },
    provider,
    { ...next, digest: "a" },
  ]) {
    expect<unknown>(
      s.command({ ...start, provider: denied }).effects,
    ).toHaveLength(0);
    expect<unknown>(s.data.provider).toEqual(selected);
  }
  expect<unknown>(
    s.command({ ...replace, admission: { ...admission, held: true } }).effects,
  ).toHaveLength(0);
  expect<unknown>(s.data.provider).toEqual(selected);
  const accepted = s.command(replace);
  expect<unknown>(s.data.provider).toEqual(next);
  expect<unknown>(accepted.effects[0]?.kind).toBe("start_worker");
  expect<unknown>(
    JSON.parse(accepted.effects[0]?.payload ?? "null"),
  ).toHaveProperty("provider", next);
  expect<unknown>(s.read("").items[0]?.text).toBe(first.text);
});
