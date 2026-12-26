import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setImmediate } from "node:timers/promises";
import { Bridge } from "./bridge.mjs";
import { Fake } from "./fake.mjs";

async function setup(
  t,
  { fake = new Fake(), home = mkdtempSync(join(tmpdir(), "bridge-")), resume, hold = false } = {},
) {
  t.after(() => rmSync(home, { recursive: true, force: true }));
  let now = 0;
  const jobs = new Set();
  const clock = {
    setTimeout(fn, ms) {
      const job = { fn, at: now + ms };
      jobs.add(job);
      return job;
    },
    clearTimeout(job) {
      jobs.delete(job);
    },
  };
  async function tick(ms) {
    const end = now + ms;
    await setImmediate();
    for (;;) {
      const job = [...jobs].sort((a, b) => a.at - b.at)[0];
      if (!job || job.at > end) break;
      jobs.delete(job);
      now = job.at;
      job.fn();
      await setImmediate();
    }
    now = end;
  }
  const frames = [];
  const bridge = new Bridge({
    home,
    open: hold ? () => new Promise(() => {}) : fake.open,
    send: (f) => frames.push(f),
    clock,
    random: () => 0,
  });
  t.after(() => bridge.close());
  let sessionId = resume;
  const call = (id, method, params = {}) =>
    bridge.receive({ id, method, params: { sessionId, ...params } });
  call(0, "initialize", { protocolVersion: 2 });
  call(1, resume ? "session/resume" : "session/new", { cwd: "/local" });
  sessionId ??= frames.at(-1).result.sessionId;
  await tick(0);
  return {
    fake,
    frames,
    sessionId,
    home,
    tick,
    bridge,
    call,
    prompt: (id = 2) =>
      call(id, "session/prompt", {
        prompt: [{ type: "text", text: "private" }],
        idempotencyKey: "key",
      }),
    updates: () => frames.filter((f) => f.method).map((f) => f.params.update),
    reply: (id = 2) => frames.find((f) => f.id === id),
  };
}

test("a cut before and after storing never sends twice", async (t) => {
  for (const drop of ["before", "after"]) {
    const { fake, prompt, tick, reply } = await setup(t);
    fake.drop = drop;
    prompt();
    await tick(0);
    prompt(3);
    assert.match(reply(3).error.message, /not sent/);
    await tick(500);
    assert.match(reply().error.message, /not known/);
    assert.equal(fake.frames.filter((f) => f.method === "session/prompt").length, 1);
    assert.equal(fake.stored.length, drop === "after" ? 1 : 0);
    assert.equal(
      fake.frames.find((f) => f.method === "session/prompt").params.idempotencyKey,
      "key",
    );
  }
});
test("two minutes before dispatch and after an uncertain send", async (t) => {
  for (const hold of [true, false]) {
    const { fake, prompt, tick, reply } = await setup(t, { hold });
    fake.refuse = true;
    fake.drop = "after";
    prompt();
    await tick(119999);
    assert.equal(reply(), undefined);
    await tick(1);
    assert.match(reply().error.message, hold ? /not sent/ : /not known/);
  }
});
test("resume a completed run in order, trim repeats and replace edited text", async (t) => {
  const { fake, prompt, tick, updates } = await setup(t);
  prompt();
  await tick(0);
  fake.text("half");
  fake.cut();
  fake.text("half done", true);
  fake.text("new", true);
  fake.state("idle");
  await tick(500);
  assert.deepEqual(
    updates().map((u) => u.state ?? u.content.text),
    ["running", "half", " done", "The previous message was replaced.\n", "new", "idle"],
  );
  assert.equal(fake.frames.at(-1).params.replayFrom.entry, 1);
});
test("a silent disconnected turn ends at ten minutes and later work is autonomous", async (t) => {
  const { fake, prompt, tick, updates } = await setup(t);
  prompt();
  await tick(0);
  fake.state("running");
  fake.refuse = true;
  fake.cut();
  await tick(599999);
  assert.equal(updates().length, 1);
  await tick(1);
  assert.equal(updates()[1].content.text, "The connection is lost. The work goes on there.");
  assert.equal(updates()[2].state, "idle");
  assert.equal(updates()[2].stopReason, undefined);
  fake.refuse = false;
  await tick(60000);
  fake.text("continued");
  assert.equal(updates()[3].state, "running");
});
test("cancel goes first and covers a late run until the next prompt", async (t) => {
  const { fake, prompt, tick, updates, call, reply } = await setup(t);
  fake.state("running");
  fake.cut();
  fake.refuse = true;
  call(4, "session/cancel");
  await tick(119999);
  assert.equal(updates().length, 1);
  await tick(1);
  assert.match(updates()[1].content.text, /not confirmed/);
  fake.refuse = false;
  fake.ignoreCancel = true;
  await tick(60000);
  assert.equal(fake.frames.at(-1).method, "session/cancel");
  prompt(5);
  assert.match(reply(5).error.message, /not sent/);
  fake.state("idle");
  fake.state("running");
  await tick(0);
  assert.equal(fake.frames.filter((f) => f.method === "session/cancel").length, 2);
  fake.state("idle");
  prompt(6);
  await tick(0);
  assert.equal(reply(6).result.messageId, "stored");
});
test("reconnects, refreshes after refusal and selects the oldest conversation", async (t) => {
  const fake = new Fake();
  fake.sessions = [
    { sessionId: "later", createdAt: "2026-01-02" },
    { sessionId: "remote", createdAt: "2026-01-01" },
  ];
  const { tick } = await setup(t, { fake });
  for (const code of [1011, 1012, 1013, 1006, 4401, 401]) {
    fake.cut(code);
    await tick(500);
    assert.equal(fake.opens.at(-1), code === 4401 || code === 401);
    assert.equal(fake.frames.at(-1).params.sessionId, "remote");
    assert.equal(fake.frames.at(-1).params.cwd, "/");
  }
});
test("no user echo, timer, metadata or reverse call", async (t) => {
  const { fake, updates } = await setup(t);
  fake.update({ sessionUpdate: "user_message_chunk" });
  fake.update({
    sessionUpdate: "tool_call_update",
    name: "timer",
    rawInput: { delaySeconds: 5, ok: true },
    _meta: {},
    content: [{ _meta: {} }],
  });
  assert.deepEqual(updates().slice(1), [
    { sessionUpdate: "tool_call_update", rawInput: { ok: true }, content: [{}] },
  ]);
});
test("restart from a delayed digest without storing text", async (t) => {
  const a = await setup(t);
  a.fake.text("private");
  await a.tick(4999);
  assert.deepEqual(readdirSync(a.home), []);
  await a.tick(1);
  const data = readFileSync(join(a.home, readdirSync(a.home)[0]), "utf8");
  assert.ok(!data.includes("private"));
  a.bridge.close();
  a.fake.text("private suffix", true);
  const b = await setup(t, { home: a.home, fake: a.fake, resume: a.sessionId });
  assert.equal(b.updates().at(-1).content.text, " suffix");
  const c = await setup(t, { fake: a.fake, resume: a.sessionId });
  assert.match(c.updates()[2].content.text, /missing/);
});

test("a repeated key after an uncertain reply never reaches the socket", async (t) => {
  const { fake, prompt, tick, reply } = await setup(t);
  fake.drop = "after";
  prompt();
  await tick(500);
  assert.match(reply().error.message, /not known/);
  prompt(3);
  assert.match(reply(3).error.message, /not sent/);
  await tick(0);
  assert.equal(fake.stored.length, 1);
});

test("replayed idle cannot confirm a new cancel", async (t) => {
  const { fake, prompt, tick, reply, call } = await setup(t);
  fake.state("running");
  fake.state("idle");
  fake.state("running");
  fake.ignoreCancel = true;
  call(4, "session/cancel");
  await tick(0);
  fake.emit(fake.history[1]);
  prompt();
  assert.match(reply().error.message, /not sent/);
});

test("no connection for a v1 client or side effects from reverse requests", async (t) => {
  const replies = [];
  const b = new Bridge({ send: (f) => replies.push(f), open: () => assert.fail() });
  b.receive({ id: 0, method: "initialize", params: { protocolVersion: 1 } });
  assert.match(replies[0].error.message, /must speak ACP v2/);
  const { fake, frames } = await setup(t);
  const count = frames.length;
  fake.socket.emit("message", {
    data: JSON.stringify({ method: "mcp/message", id: 42, params: {} }),
  });
  assert.equal(frames.length, count);
});

test("an idle resume snapshot settles an accepted prompt even without replayed output", async (t) => {
  const { fake, prompt, tick, updates } = await setup(t);
  prompt();
  await tick(0);
  fake.cut();
  fake.history.push({
    sessionId: "remote",
    update: { sessionUpdate: "state_update", state: "idle" },
  });
  await tick(500);
  assert.deepEqual(
    updates().map((update) => update.state),
    ["running", "idle"],
  );
});
