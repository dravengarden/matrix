import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { DirectNativeModeFile } from "./direct-native-mode-file.mjs";
import { pinDirectNativeActivity, settleDirectNativeActivity } from "./direct-native-pins.mjs";
import {
  childConfinement,
  directNativeDecision,
  directNativeToolProvenance,
  toolCallInput,
  validDirectNativeToolName,
} from "./direct-native-policy.mjs";
import { decide } from "./hook.mjs";
import { classify } from "./evidence.mjs";
import {
  AcpProxy,
  ATTEMPT_NONCE_KEY,
  NATIVE_STEERING_CAPABILITY_KEY,
  WRAP_UP_CAPABILITY_KEY,
} from "./proxy.mjs";

const hooks = fileURLToPath(new URL("./hooks.json", import.meta.url));
const hook = fileURLToPath(new URL("./hook.mjs", import.meta.url));
const env = { COWBOY_HOOK_PROFILE: "direct-native" };

function policy(t) {
  const dir = mkdtempSync(join(tmpdir(), "cowboy-native-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const file = new DirectNativeModeFile(dir);
  const shim = join(dir, "agy-hook");
  writeFileSync(shim, `#!/bin/sh\nexec "${process.execPath}" "${hook}"\n`, { mode: 0o700 });
  return { file, shim, dir };
}

function call(name, args = {}) {
  return JSON.stringify({ toolCall: { name, args } });
}

test("direct-native hook validates and reads live policy without overwriting arguments", (t) => {
  const { file, shim, dir } = policy(t);
  const options = { mode: "direct-native", modeFile: file.path };
  const check = (name, args) => decide(call(name, args), options);
  file.write(true, 1);
  assert.equal(check("write_file").reason, "plan_mode_refused");

  const invalid = join(dir, "invalid.json");
  writeFileSync(invalid, "{");
  assert.throws(() => file.validate(invalid, shim, env), /hook_configuration_invalid/);
  const extraHook = JSON.parse(readFileSync(hooks, "utf8"));
  extraHook["cowboy-facade-gate"].PreToolUse[0].hooks.push({
    type: "command",
    command: "other-hook",
  });
  writeFileSync(invalid, JSON.stringify(extraHook));
  assert.throws(() => file.validate(invalid, shim, env), /hook_configuration_invalid/);
  assert.throws(() => file.validate(hooks, shim, {}), /hook_configuration_invalid/);

  file.validate(hooks, shim, env);
  file.write(true, 2);
  const fixture = JSON.parse(
    readFileSync(
      new URL(
        "../../../../plugins/antigravity/relay/testdata/direct-native-policy.json",
        import.meta.url,
      ),
      "utf8",
    ),
  );
  for (const [writable, expectation] of [
    [true, "writable"],
    [false, "plan"],
  ]) {
    file.write(writable, 3);
    for (const item of fixture.cases) {
      for (const name of item.names) {
        assert.deepEqual(
          decide(call(name, item.args), { ...options, mcpServers: fixture.servers }),
          item[expectation],
          `${name} ${JSON.stringify(item.args)} ${expectation}`,
        );
      }
    }
  }
  assert.equal(decide("{", options).decision, "deny");
  assert.equal(
    decide(call("read_file", { text: "é".repeat(1024 * 512) }), options).decision,
    "deny",
  );

  for (const contents of ["{}", "{", '{"schema":1,"mode":"writable","generation":-1}']) {
    writeFileSync(file.path, contents);
    assert.equal(check("run_command").reason, "plan_mode_refused");
  }
  rmSync(file.path);
  assert.equal(check("manage_task", { action: "stop" }).reason, "plan_mode_refused");
});

test("direct-native writable mode denies only listed tools and malformed names", () => {
  const decide = (name, writable) => directNativeDecision(name, { writable, args: {} }).decision;
  for (const name of ["download_url", "read_terminal", "replace_file_content", "plugin.tool:run"]) {
    assert.equal(validDirectNativeToolName(name), true, name);
    assert.equal(decide(name, true), "allow", name);
    assert.equal(decide(name, false), "deny", name);
  }
  for (const name of [undefined, null, 7, {}, [], ["read_file"], "", "a b", "x".repeat(129)]) {
    assert.equal(validDirectNativeToolName(name), false, String(name));
    assert.deepEqual(directNativeDecision(name, { writable: true }), {
      decision: "deny",
      reason: "unknown_tool_denied",
    });
  }
  assert.equal(decide("browser_subagent", true), "deny");
  assert.equal(decide("read_url_content", true), "deny");
});

test("native call input prefers plain rawInput, falls back to args, and never inherits across a fresh or changed tool", () => {
  const rawInput = { action: "list" };
  const args = { action: "status" };
  assert.equal(toolCallInput({ rawInput, args }), rawInput);
  assert.equal(toolCallInput({ rawInput: {}, args }).action, undefined);
  for (const malformed of [null, [], 0, "text", new Date(0), undefined]) {
    assert.equal(toolCallInput({ rawInput: malformed, args }), args);
    assert.equal(toolCallInput({ rawInput: malformed, args: malformed }), undefined);
  }
  const previous = { name: "manage_task", rawInput };
  const update = (fields) => ({ sessionUpdate: "tool_call_update", ...fields });
  assert.deepEqual(directNativeToolProvenance(update({}), previous), previous);
  assert.deepEqual(directNativeToolProvenance(update({ name: "manage_task" }), previous), previous);
  assert.deepEqual(directNativeToolProvenance(update({ args }), previous), {
    name: previous.name,
    rawInput: args,
  });
  for (const fields of [{ rawInput: null }, { args: [] }, { rawInput: [], args: null }]) {
    assert.deepEqual(directNativeToolProvenance(update(fields), previous), {
      name: previous.name,
      rawInput: undefined,
    });
  }
  for (const announcement of [
    update({ name: "manage_subagents" }),
    { sessionUpdate: "tool_call", name: "manage_task" },
  ]) {
    assert.deepEqual(directNativeToolProvenance(announcement, previous), {
      name: announcement.name,
      rawInput: undefined,
    });
  }
});

const FIXTURE_NOW = 1_700_000_000_000;

async function proxyFixture(t, { urlFetchConfined = false, now = () => FIXTURE_NOW } = {}) {
  const { file, shim } = policy(t);
  file.validate(hooks, shim, env);
  const wire = [];
  const logs = [];
  const runtime = Promise.resolve({
    facade: { beginTurn() {}, async endTurn() {} },
    urlFetchConfined,
    directNativeMcpServers: "docs",
    sessionCwd: (cwd) => cwd,
    projection: async () => "",
    checkMirror() {},
    newChannel: () => "channel",
    bindChannel() {},
    mcpServer: () => ({ name: "cowboy" }),
    evidence: { mark: async () => 0, settle: async () => classify([]) },
  });
  const proxy = new AcpProxy({
    mode: "direct-native",
    directNativeModeFile: file,
    runtime,
    log: (line) => logs.push(line),
    client: (frame) => wire.push(["client", frame]),
    agent: (frame) => wire.push(["agent", frame]),
  });
  proxy.directNativeNow = now;
  const timers = new Set();
  proxy.directNativeSetTimeout = (callback, delay) => {
    const handle = {
      callback,
      delay,
      fireAtMs: Math.floor(now()) + delay,
      unref() {
        this.unreferenced = true;
      },
    };
    timers.add(handle);
    return handle;
  };
  proxy.directNativeClearTimeout = (handle) => timers.delete(handle);
  const fireTimer = () => {
    const handle = proxy.directNativeTimerHandle;
    assert.equal(timers.size, 1);
    assert.ok(timers.delete(handle));
    assert.ok(Math.floor(now()) >= handle.fireAtMs);
    handle.callback();
  };
  await runtime;
  const state = () => JSON.parse(readFileSync(file.path, "utf8"));
  const sessionId = "native";
  const client = (id, method, params) => proxy.fromClient({ jsonrpc: "2.0", id, method, params });
  // A native turn writes its reply before it ends.
  const result = async (id, result) => {
    if (result?.stopReason === "end_turn" && proxy.turns.has(sessionId)) {
      await update("agent_message_chunk", { content: { type: "text", text: "Done." } });
    }
    return proxy.fromAgent({ jsonrpc: "2.0", id, result });
  };
  const update = (sessionUpdate, fields) =>
    proxy.fromAgent({
      method: "session/update",
      params: { sessionId, update: { sessionUpdate, ...fields } },
    });
  const pins = () => wire.filter(([, frame]) => frame.method === "_cowboy/direct_native_activity");
  const replies = (id) => wire.filter(([side, frame]) => side === "agent" && frame.id === id);

  const open = async (mode) => {
    const method = mode === "plan" ? "session/load" : "session/new";
    await client("new", method, {
      cwd: "/repo",
      ...(method === "session/load" ? { sessionId } : {}),
    });
    await result("new", { sessionId, ...modeResult(mode) });
  };
  const prompt = () =>
    client("prompt", "session/prompt", { sessionId, prompt: [{ type: "text", text: "hello" }] });
  return {
    proxy,
    timers,
    fireTimer,
    wire,
    logs,
    state,
    sessionId,
    client,
    result,
    update,
    tool: (toolCallId, name, rawInput, status = "completed", content) =>
      update("tool_call", { toolCallId, name, rawInput, status, content }),
    pins,
    activity: () => pins().at(-1)?.[1].params,
    task: (id) =>
      pins()
        .at(-1)?.[1]
        .params.tasks?.find((task) => task.taskId === id),
    observedTask: (id) =>
      [...proxy.directNativeTasks.values()].find((entry) => entry.task.taskId === id)?.task,
    replies,
    open,
    prompt,
    clientReply: (id) =>
      wire.findLast(([side, frame]) => side === "client" && frame.id === id && !frame.method)?.[1],
    permission: (
      id,
      name = "write_file",
      rawInput = {},
      options = PERMISSION_OPTIONS,
      sid = sessionId,
    ) =>
      proxy.fromAgent({
        id,
        method: "session/request_permission",
        params: {
          sessionId: sid,
          toolCall: { name, rawInput },
          options,
        },
      }),
    answer: (id, optionId) =>
      proxy.fromClient({ id, result: { outcome: { outcome: "selected", optionId } } }),
  };
}

const PERMISSION_OPTIONS = [
  { kind: "allow_always", optionId: "always" },
  { kind: "allow_once", optionId: "once" },
  { kind: "reject_once", optionId: "reject" },
];
const BYPASS = {
  value: "bypassPermissions",
  name: "Bypass permissions",
  description: "Approve all edits, commands, and tools without asking.",
};
const NATIVE_MODES = [
  { id: "default", name: "Default" },
  { id: "accept-edits", name: "Accept edits" },
  { id: "plan", name: "Plan" },
];
function modeResult(mode) {
  return {
    modes: { currentModeId: mode, availableModes: NATIVE_MODES },
    configOptions: [
      {
        id: "model",
        type: "select",
        name: "Model",
        currentValue: "m",
        options: [{ value: "m", name: "Model" }],
      },
      {
        id: "mode",
        type: "select",
        name: "Mode",
        currentValue: mode,
        options: NATIVE_MODES.map(({ id, name }) => ({ value: id, name })),
      },
    ],
  };
}
function expectOptions(result, mode) {
  const option = result.configOptions.find(({ id }) => id === "mode");
  assert.equal(option.currentValue, mode);
  assert.deepEqual(option.options[0], BYPASS);
  assert.deepEqual(
    option.options.slice(1).map(({ value }) => value),
    ["default", "accept-edits", "plan"],
  );
  assert.equal(result.configOptions.find(({ id }) => id === "model").currentValue, "m");
  if (result.modes) {
    assert.equal(result.modes.currentModeId, mode);
    const { value, ...rest } = BYPASS;
    assert.deepEqual(result.modes.availableModes[0], { id: value, ...rest });
    assert.deepEqual(result.modes.availableModes.slice(1), NATIVE_MODES);
  }
}

test("direct-native advertises only native-now steering and does not latch unsupported wrap-up hints", async (t) => {
  const f = await proxyFixture(t);
  await f.client("initialize", "initialize", { protocolVersion: 1 });
  const untrusted = {
    steering: { supported: true, priorities: ["next"] },
    [NATIVE_STEERING_CAPABILITY_KEY]: { v: 99, adapter: "upstream" },
    [WRAP_UP_CAPABILITY_KEY]: { v: 1 },
  };
  await f.result("initialize", {
    protocolVersion: 1,
    _meta: { ...untrusted, other: "keep" },
    agentCapabilities: { _meta: { ...untrusted, capOther: "keep" } },
  });
  const result = f.clientReply("initialize").result;
  assert.deepEqual(result._meta, {
    other: "keep",
    steering: { supported: true, idleBehavior: "promptRequired", priorities: ["now"] },
    [NATIVE_STEERING_CAPABILITY_KEY]: { v: 1, adapter: "cowboy-antigravity-acp" },
  });
  assert.deepEqual(result.agentCapabilities._meta, { capOther: "keep" });

  await f.open("default");
  await f.client("prompt", "session/prompt", {
    sessionId: f.sessionId,
    prompt: [{ type: "text", text: "hello" }],
    _meta: { [ATTEMPT_NONCE_KEY]: "attempt" },
  });
  await f.proxy.fromClient({
    jsonrpc: "2.0",
    method: "cowboy/wrapUpHint",
    params: { sessionId: f.sessionId, attemptNonce: "attempt" },
  });
  assert.equal(f.proxy.turns.get(f.sessionId).wrapUp.pending, false);
  await f.result("prompt", { stopReason: "end_turn" });
});

test("direct-native steering hands off the live prompt without ending tools or leaving a pin after a synchronous turn", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  const steer = (id, priority) =>
    f.client(id, "_session/steering", {
      sessionId: f.sessionId,
      prompt: [{ type: "text", text: "new direction" }],
      _meta: { steering: { priority } },
    });
  await steer("idle", "now");
  assert.equal(f.clientReply("idle").result.outcome, "promptRequired");
  await f.prompt();
  const turn = f.proxy.turns.get(f.sessionId);
  await f.update("tool_call", {
    name: "run_command",
    toolCallId: "running-command",
    status: "in_progress",
    args: { CommandLine: "echo fixture", IsDaemon: false },
  });
  assert.equal(f.proxy.directNativeOpenTools.size, 1);
  await steer("next", "next");
  assert.equal(f.clientReply("next").result.outcome, "promptRequired");
  await steer("steer", "now");
  const native = f.wire.at(-1)[1];
  assert.match(native.id, /^cowboy-steer-/);
  assert.equal(native.method, "session/prompt");
  assert.deepEqual(native.params, {
    sessionId: f.sessionId,
    prompt: [{ type: "text", text: "new direction" }],
  });
  const usage = { totalTokens: 20, inputTokens: 15, outputTokens: 5 };
  await f.result("prompt", { stopReason: "end_turn", usage });
  assert.equal(f.clientReply("steer").result.outcome, "injected");
  assert.equal(f.clientReply("prompt"), undefined);
  assert.equal(f.proxy.turns.get(f.sessionId), turn);
  assert.equal(f.proxy.directNativeOpenTools.size, 1);
  assert.equal(f.pins().length, 1);
  assert.deepEqual(f.activity(), {
    sessionId: f.sessionId,
    state: "active",
    knownCount: 1,
    backgroundCount: 0,
    tasks: [],
  });
  assert.deepEqual(f.observedTask("cmd:running-command"), {
    entityType: "terminal",
    taskId: "cmd:running-command",
    status: "running",
    title: "echo fixture",
    taskKind: "command",
    startedAtMs: FIXTURE_NOW,
  });
  await f.update("tool_call_update", { toolCallId: "running-command", status: "completed" });
  assert.equal(f.proxy.directNativeOpenTools.size, 0);
  await f.result(native.id, { stopReason: "end_turn", usage });
  assert.deepEqual(f.clientReply("prompt").result.usage, {
    totalTokens: 40,
    inputTokens: 30,
    outputTokens: 10,
  });
  assert.equal(f.proxy.directNativePinned, false);
  assert.equal(f.proxy.hasOpenPrompts(), false);
  assert.equal(f.proxy.turns.has(f.sessionId), false);
  assert.equal(f.pins().length, 2);
  assert.equal(f.activity().knownCount, 0);
  assert.equal(f.observedTask("cmd:running-command").status, "done");
  assert.equal(f.task("cmd:running-command"), undefined);
});

test("new sessions default to bypass, only auto-approve live admitted tools, and forward questions", async (t) => {
  const f = await proxyFixture(t);
  assert.equal(f.state().mode, "plan");
  await f.client("new", "session/new", { cwd: "/repo" });
  await f.update("agent_message_chunk", { content: { type: "text", text: "opening" } });
  assert.equal(f.pins().length, 0);
  await f.result("new", { sessionId: f.sessionId, ...modeResult("default") });
  expectOptions(f.clientReply("new").result, "bypassPermissions");
  assert.equal(f.proxy.directNativePermissionMode, "bypassPermissions");
  assert.equal(f.state().mode, "writable");
  await f.prompt();
  for (const [id, name, args] of [
    ["edit", "write_file", { content: "fixture" }],
    ["command", "run_command", { CommandLine: "echo fixture" }],
    ["task", "manage_task", { Action: "list" }],
    ["child", "invoke_subagent", { TypeName: "worker" }],
    ["cowboy", "mcp_cowboy_cowboy_execute", {}],
    ["zion", "mcp_zion_memory_put", {}],
    ["docs", "mcp_docs_search", {}],
    ["download", "download_url", { Url: "https://example.org/a" }],
    ["terminal", "read_terminal", {}],
    ["replace", "multi_replace_file_content", {}],
    ["plugin", "mcp_other_read", {}],
  ]) {
    await f.permission(id, name, args);
    assert.equal(f.replies(id)[0][1].result.outcome.optionId, "once");
  }
  await f.permission(
    "fallback",
    "edit_file",
    {},
    PERMISSION_OPTIONS.filter(({ kind }) => kind !== "allow_once"),
  );
  assert.equal(f.replies("fallback")[0][1].result.outcome.optionId, "always");
  await f.permission("no-allow", "read_file", {}, []);
  assert.equal(f.replies("no-allow")[0][1].result.outcome.outcome, "cancelled");
  for (const [id, name, args, sid] of [
    ["orchestration", "browser_subagent", {}],
    ["invalid-url", "read_url_content", { Url: "file:///tmp/fixture" }],
    ["foreign", "read_file", {}, "another-session"],
    ["malformed", "read file", {}],
  ]) {
    await f.permission(id, name, args, PERMISSION_OPTIONS, sid);
    assert.equal(f.replies(id)[0][1].result.outcome.optionId, "reject");
  }
  await f.permission("question", "ask_question");
  assert.equal(f.replies("question").length, 0);
  const question = f.wire.at(-1)[1];
  assert.equal(question.method, "session/request_permission");
  await f.answer(question.id, "once");
  await f.answer(question.id, "always");
  await f.permission("question", "ask_question");
  assert.equal(f.replies("question").length, 1);
  assert.equal(f.replies("question")[0][1].result.outcome.optionId, "once");

  await f.update("current_mode_update", { currentModeId: "default" });
  assert.equal(f.wire.at(-1)[1].params.update.currentModeId, "bypassPermissions");
  await f.update("config_option_update", { configOptions: modeResult("default").configOptions });
  expectOptions(f.wire.at(-1)[1].params.update, "bypassPermissions");
  assert.equal(f.pins().length, 0);
});

test("new in native plan first establishes default before advertising bypass", async (t) => {
  const f = await proxyFixture(t);
  await f.client("new", "session/new", { cwd: "/repo" });
  await f.result("new", { sessionId: f.sessionId, ...modeResult("plan") });
  assert.equal(f.clientReply("new"), undefined);
  const request = f.wire.at(-1)[1];
  assert.equal(request.method, "session/set_mode");
  assert.equal(request.params.modeId, "default");
  assert.equal(f.state().mode, "plan");
  await f.result(request.id, {});
  expectOptions(f.clientReply("new").result, "bypassPermissions");
  assert.equal(f.state().mode, "writable");
});

for (const method of ["session/set_mode", "session/set_config_option"]) {
  test(`direct-native switches all permission modes through ${method}`, async (t) => {
    const f = await proxyFixture(t);
    await f.open("default");
    await f.prompt();
    let next = 0;
    const switchMode = async (mode, { local = false, vendor = mode } = {}) => {
      const id = `switch-${++next}`;
      const before = f.state();
      await f.client(id, method, {
        sessionId: f.sessionId,
        ...(method === "session/set_mode" ? { modeId: mode } : { configId: "mode", value: mode }),
      });
      assert.ok(f.state().generation > before.generation);
      if (local) {
        assert.equal(f.replies(id).length, 0);
      } else {
        const request = f.replies(id)[0][1];
        assert.equal(request.params.modeId ?? request.params.value, vendor);
        assert.equal(f.state().mode, "plan");
        // A notification may arrive before the authoritative RPC result.
        await f.update("current_mode_update", { currentModeId: vendor });
        await f.result(
          id,
          method === "session/set_mode" ? {} : { configOptions: modeResult(vendor).configOptions },
        );
      }
      if (method === "session/set_config_option") expectOptions(f.clientReply(id).result, mode);
      else assert.deepEqual(f.clientReply(id).result, {});
      expectOptions(f.wire.at(-1)[1].params.update, mode);
      assert.equal(f.state().mode, mode === "plan" ? "plan" : "writable");
      assert.equal(f.proxy.directNativePermissionMode, mode);
    };

    for (const mode of ["accept-edits", "default"]) {
      await switchMode(mode);
      await f.permission(`write-${mode}`);
      const request = f.wire.at(-1)[1];
      assert.equal(request.method, "session/request_permission");
      assert.deepEqual(request.params.options, PERMISSION_OPTIONS);
      await f.answer(request.id, "always");
      assert.equal(f.replies(`write-${mode}`)[0][1].result.outcome.optionId, "always");
    }
    await f.permission("stale");
    const stale = f.wire.at(-1)[1];
    await switchMode("bypassPermissions", { local: true });
    assert.deepEqual(f.replies("stale")[0][1].result.outcome, { outcome: "cancelled" });
    await f.answer(stale.id, "always");
    assert.equal(f.replies("stale").length, 1);
    assert.ok(f.logs.includes("mode_generation_stale"));
    await f.permission("write-bypass");
    assert.equal(f.replies("write-bypass")[0][1].result.outcome.optionId, "once");

    await switchMode("plan");
    for (const [name, args] of [
      ["write_file", {}],
      ["run_command", {}],
      ["manage_task", { Action: "start" }],
      ["invoke_subagent", { TypeName: "worker" }],
      ["send_message", {}],
    ]) {
      await f.permission(`forbidden-${name}`, name, args);
      assert.equal(f.replies(`forbidden-${name}`)[0][1].result.outcome.optionId, "reject");
    }
    for (const name of ["ask_question", "mcp_cowboy_cowboy_execute", "mcp_docs_search"]) {
      await f.permission(`plan-${name}`, name);
      const request = f.wire.at(-1)[1];
      assert.equal(request.method, "session/request_permission");
      assert.deepEqual(
        request.params.options.map(({ optionId }) => optionId),
        ["once", "reject"],
      );
      await f.answer(request.id, "always");
      assert.equal(f.replies(`plan-${name}`)[0][1].result.outcome.outcome, "cancelled");
    }
    await f.permission("stale-plan", "mcp_zion_memory_put");
    const stalePlan = f.wire.at(-1)[1];
    await switchMode("bypassPermissions", { vendor: "default" });
    await f.answer(stalePlan.id, "once");
    assert.equal(f.replies("stale-plan")[0][1].result.outcome.outcome, "cancelled");
    await f.permission("write-again");
    assert.equal(f.replies("write-again")[0][1].result.outcome.optionId, "once");
    await switchMode("accept-edits");
    await switchMode("bypassPermissions", { local: true });
  });
}

test("load/resume preserve native plan and explicit non-bypass choices", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  for (const method of ["session/load", "session/resume"]) {
    await f.client(method, method, { sessionId: f.sessionId, cwd: "/repo" });
    assert.equal(f.state().mode, "plan");
    await f.update("tool_call", {
      name: "run_command",
      toolCallId: "historical",
      status: "in_progress",
    });
    await f.result(method, modeResult("default"));
    expectOptions(f.clientReply(method).result, "bypassPermissions");
    assert.equal(f.state().mode, "writable");
  }
  assert.equal(f.pins().length, 0);
  await f.client("default", "session/set_mode", { sessionId: f.sessionId, modeId: "default" });
  await f.result("default", {});
  await f.client("load", "session/load", { sessionId: f.sessionId, cwd: "/repo" });
  await f.result("load", modeResult("default"));
  expectOptions(f.clientReply("load").result, "default");
  await f.client("resume", "session/resume", { sessionId: f.sessionId, cwd: "/repo" });
  await f.result("resume", modeResult("plan"));
  expectOptions(f.clientReply("resume").result, "plan");
  assert.equal(f.state().mode, "plan");
});

test("a failed mode switch cannot leave bypass or a writable hook", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.client("switch", "session/set_mode", { sessionId: f.sessionId, modeId: "plan" });
  assert.equal(f.state().mode, "plan");
  await f.proxy.fromAgent({ id: "switch", error: { code: -32603, message: "failed" } });
  assert.equal(f.state().mode, "plan");
  assert.equal(f.proxy.directNativePermissionMode, "plan");
  await f.permission("write");
  assert.equal(f.replies("write")[0][1].result.outcome.optionId, "reject");
});

test("read-only children require separate confinement before creating work", async (t) => {
  const { file, shim } = policy(t);
  file.validate(hooks, shim, env);
  const proxy = new AcpProxy({
    mode: "direct-native",
    directNativeModeFile: file,
    runtime: Promise.resolve({}),
  });
  proxy.subagents.supported = true;
  await assert.rejects(
    proxy.subagents.start("native", { typeName: "research" }),
    /child_confinement_unavailable/,
  );
  assert.deepEqual(
    [
      [true, true],
      [true, false],
      [false, true],
      [false, false],
    ].map(([write, mcp]) => childConfinement({ write, mcp })),
    [
      { fs: "writable", mcp: "full" },
      { fs: "writable", mcp: "disabled" },
      { fs: "read_only_separate", mcp: "read_only_filtered" },
      { fs: "read_only_separate", mcp: "disabled" },
    ],
  );
});

test("direct-native observes auto-approved native completions and public URL calls", async (t) => {
  const { proxy, wire, state, sessionId, update, replies, open, prompt } = await proxyFixture(t);
  await open("default");
  await prompt();
  const turn = proxy.turns.get(sessionId);
  for (const [name, rawInput] of [
    ["write_file", { path: "/repo/file", content: "original" }],
    ["edit_file", { path: "/repo/file", old: "original", new: "updated" }],
    ["run_command", { command: "echo ok" }],
  ]) {
    const toolCallId = `tool-${name}`;
    await update("tool_call", { name, rawInput, toolCallId, status: "in_progress" });
    const id = `permission-${name}`;
    await proxy.fromAgent({
      id,
      method: "session/request_permission",
      params: {
        sessionId,
        toolCall: { name, rawInput, toolCallId },
        options: [{ kind: "allow_once", optionId: "once" }],
      },
    });
    assert.equal(replies(id)[0][1].result.outcome.optionId, "once");
    await update("tool_call_update", { toolCallId, status: "completed" });
    assert.equal(turn.violation, undefined);
    assert.deepEqual(turn.tools.get(toolCallId), { name, rawInput });
  }

  // Both announcements and updates can supply arguments. A later completion
  // omitting them must retain the most recent input for the same tool.
  for (const key of ["rawInput", "args"]) {
    for (const supplyOnUpdate of [false, true]) {
      const toolCallId = `url-${key}-${supplyOnUpdate}`;
      const rawInput = { Url: "https://example.org" };
      await update("tool_call", {
        name: "read_url_content",
        toolCallId,
        status: "in_progress",
        // A nameless args update must replace a previous announcement's input.
        ...(supplyOnUpdate ? { rawInput: {} } : { [key]: rawInput }),
      });
      if (supplyOnUpdate) await update("tool_call_update", { toolCallId, [key]: rawInput });
      await update("tool_call_update", { toolCallId, status: "completed" });
      assert.deepEqual(turn.tools.get(toolCallId), { name: "read_url_content", rawInput });
      assert.equal(turn.violation, undefined);
    }
  }
  assert.equal(state().mode, "writable");
  assert.equal(
    wire.some(([, frame]) => frame.method === "session/cancel"),
    false,
  );
});

test("direct-native keeps stale replay input separate and denies actual plan-mode execution", async (t) => {
  const { proxy, wire, sessionId, update, open, prompt } = await proxyFixture(t, {
    urlFetchConfined: true,
  });
  await open("plan");
  await prompt();
  const turn = proxy.turns.get(sessionId);
  const rawInput = { Url: "https://example.org" };
  proxy.observeStaleReplayTool(sessionId, {
    sessionUpdate: "tool_call",
    toolCallId: "replay-url",
    name: "read_url_content",
    status: "in_progress",
  });
  proxy.observeStaleReplayTool(sessionId, {
    sessionUpdate: "tool_call_update",
    toolCallId: "replay-url",
    args: rawInput,
  });
  assert.deepEqual(proxy.staleReplayTools.get(turn).get("replay-url"), {
    name: "read_url_content",
    rawInput,
  });
  const childId = "child";
  const childTurn = { tools: new Map() };
  proxy.subagents.children.set(childId, { parent: sessionId });
  proxy.turns.set(childId, childTurn);
  proxy.observeStaleReplayTool(childId, {
    sessionUpdate: "tool_call",
    toolCallId: "child-url",
    name: "read_url_content",
    rawInput,
    status: "in_progress",
  });
  proxy.observeStaleReplayTool(childId, {
    sessionUpdate: "tool_call_update",
    toolCallId: "child-url",
    status: "completed",
  });
  assert.equal(childTurn.violation, undefined);
  proxy.subagents.children.delete(childId);
  proxy.turns.delete(childId);
  await update("tool_call_update", { toolCallId: "replay-url", status: "completed" });
  assert.equal(turn.violation, undefined);
  assert.equal(turn.tools.has("replay-url"), false);
  assert.equal(proxy.staleReplayTools.get(turn).has("replay-url"), false);
  await update("tool_call", {
    name: "run_command",
    toolCallId: "forbidden",
    rawInput: { command: "echo bad" },
    status: "in_progress",
  });
  assert.equal(turn.violation, undefined);
  await update("tool_call_update", { toolCallId: "forbidden", status: "completed" });
  assert.equal(turn.violation, "run_command");
  assert.ok(wire.some(([side, frame]) => side === "agent" && frame.method === "session/cancel"));
});

test("direct-native provenance clears earlier input on malformed args or a fresh nameless announcement", async (t) => {
  for (const fields of [
    { sessionUpdate: "tool_call_update", args: [] },
    { sessionUpdate: "tool_call" },
  ]) {
    const f = await proxyFixture(t);
    await f.open("plan");
    await f.prompt();
    const turn = f.proxy.turns.get(f.sessionId);
    await f.update("tool_call", {
      name: "manage_task",
      toolCallId: "task",
      rawInput: { action: "status" },
      status: "in_progress",
    });
    const { sessionUpdate, ...input } = fields;
    await f.update(sessionUpdate, { toolCallId: "task", ...input });
    assert.equal(turn.tools.get("task")?.rawInput, undefined);
    await f.update("tool_call_update", { toolCallId: "task", status: "completed" });
    assert.equal(turn.violation, sessionUpdate === "tool_call" ? "unknown" : "manage_task");
  }
});

test("ordinary synchronous turns remain recyclable and project native update_steps", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  await f.update("tool_call", {
    name: "run_command",
    toolCallId: "sync",
    status: "in_progress",
    rawInput: { CommandLine: "echo fixture" },
  });
  await f.update("tool_call_update", { toolCallId: "sync", status: "completed" });
  await f.update("tool_call", {
    name: "invoke_subagent",
    toolCallId: "child",
    status: "in_progress",
  });
  await f.update("tool_call_update", { toolCallId: "child", status: "completed" });
  const steps = [
    { description: "Implement", status: "done" },
    { description: "Check", status: "in_progress" },
    { description: "Optional", status: "skipped" },
    { description: "Failed step", status: "failed" },
  ];
  await f.update("tool_call", {
    name: "update_steps",
    toolCallId: "steps",
    status: "in_progress",
    args: { steps },
  });
  await f.update("tool_call_update", {
    toolCallId: "steps",
    status: "completed",
    rawInput: { steps },
  });
  const plans = f.wire.filter(
    ([side, frame]) => side === "client" && frame.params?.update?.sessionUpdate === "plan",
  );
  assert.equal(plans.length, 2);
  assert.equal(
    f.wire.some(
      ([side, frame]) => side === "client" && frame.params?.update?.toolCallId === "steps",
    ),
    false,
    "valid plans replace the raw tool cards",
  );
  assert.deepEqual(
    plans
      .at(-1)[1]
      .params.update.entries.map((entry) => [
        entry.content,
        entry.status,
        entry._meta.cowboy.step_status,
      ]),
    [
      ["Implement", "completed", "completed"],
      ["Check", "in_progress", "in_progress"],
      ["[SKIPPED] Optional", "completed", "skipped"],
      ["[FAILED] Failed step", "completed", "failed"],
    ],
  );
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.clientReply("prompt").result.stopReason, "end_turn");
  assert.equal(f.proxy.directNativePinned, false);
  assert.deepEqual(
    f.pins().map(([, frame]) => frame.params.knownCount),
    [1, 0, 1, 0],
  );
  assert.equal(f.observedTask("cmd:sync").status, "done");
  assert.equal(f.task("cmd:sync"), undefined);
  assert.equal(f.task("subagent:child").status, "done");
  f.proxy.hostSupportsCleanRecycle = true;
  f.proxy.staleModelCatalog = true;
  assert.equal(f.proxy.canRecycleWorker(), true);
});

test("direct-native shows update_steps without valid steps and keeps error cards rather than dropping them", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  await f.update("tool_call", {
    toolCallId: "invalid-steps",
    name: "update_steps",
    title: "Run update_steps",
    args: { steps: [{ description: "invalid", status: "unexpected" }] },
    status: "in_progress",
  });
  const invalid = f.wire.at(-1)[1].params.update;
  assert.equal(invalid.title, "Update plan");
  assert.equal(invalid.sessionUpdate, "tool_call");
  await f.update("tool_call_update", {
    toolCallId: "invalid-steps",
    title: "Run update_steps",
    status: "failed",
    content: [{ type: "content", content: { type: "text", text: "Invalid steps" } }],
  });
  const failed = f.wire.at(-1)[1].params.update;
  assert.equal(failed.title, "Update plan");
  assert.equal(failed.status, "failed");
  assert.equal(failed.content[0].content.text, "Invalid steps");
  await f.update("tool_call", {
    toolCallId: "clear-steps",
    name: "update_steps",
    title: "Run update_steps",
    status: "completed",
    rawInput: { steps: [] },
    args: { steps: [{ step: "must not be used", status: "pending" }] },
  });
  assert.deepEqual(f.wire.at(-1)[1].params.update, { sessionUpdate: "plan", entries: [] });
});

for (const [kind, name, rawInput, complete] of [
  ["daemon", "run_command", { IsDaemon: true }, true],
  ["unfinished command", "run_command", { IsDaemon: false }, false],
  ["unfinished native child", "invoke_subagent", { TypeName: "worker" }, false],
]) {
  test(`direct-native pins ${kind} across turn end until a clean close`, async (t) => {
    const f = await proxyFixture(t);
    await f.open("default");
    await f.prompt();
    await f.update("tool_call", {
      name,
      toolCallId: "background",
      args: rawInput,
      status: "in_progress",
    });
    assert.equal(f.pins().length, 1);
    if (complete)
      await f.update("tool_call_update", { toolCallId: "background", status: "completed" });
    await f.result("prompt", { stopReason: "end_turn" });
    // A retained daemon must remember its kind even after the turn and its
    // original tool arguments are no longer available.
    if (complete)
      await f.update("tool_call_update", { toolCallId: "background", status: "completed" });
    assert.equal(f.proxy.directNativePinned, true);
    assert.deepEqual(
      f.pins().map(([, frame]) => frame.params),
      [
        ...(name === "run_command"
          ? [
              {
                sessionId: f.sessionId,
                state: "active",
                knownCount: kind === "daemon" ? null : 1,
                ...(kind === "daemon" ? {} : { backgroundCount: 0 }),
                tasks: [],
              },
            ]
          : []),
        {
          sessionId: f.sessionId,
          state: "active",
          knownCount: kind === "daemon" ? null : 1,
          tasks: [
            {
              entityType: name === "run_command" ? "terminal" : "subagent",
              taskId: name === "run_command" ? "cmd:background" : "subagent:background",
              status: "running",
              title: name === "run_command" ? "Command" : "worker",
              taskKind:
                name === "run_command" ? (kind === "daemon" ? "daemon" : "command") : "subagent",
              startedAtMs: FIXTURE_NOW,
              ...(name === "run_command" ? { backgroundConfirmed: true } : {}),
            },
          ],
        },
      ],
    );
    f.proxy.hostSupportsCleanRecycle = true;
    f.proxy.staleModelCatalog = true;
    assert.equal(f.proxy.canRecycleWorker(), false);

    await f.client("close", "session/close", { sessionId: f.sessionId });
    assert.equal(f.state().mode, "plan");
    await f.update("current_mode_update", { currentModeId: "default" });
    assert.equal(f.state().mode, "plan");
    assert.equal(f.pins().length, name === "run_command" ? 2 : 1);
    await f.result("close", {});
    assert.equal(f.proxy.directNativePinned, false);
    assert.deepEqual(f.activity(), {
      sessionId: f.sessionId,
      state: "idle",
      knownCount: 0,
      tasks: [],
    });
    assert.equal(f.proxy.directNativeTasks.size, 0);
    assert.equal(f.proxy.directNativeSwarmWorkers.size, 0);
    assert.equal(f.proxy.directNativeOpenTools.size, 0);
    assert.equal(f.proxy.directNativePinReasons.size, 0);
    await f.update("agent_thought_chunk", { content: { type: "text", text: "late" } });
    assert.equal(f.pins().length, name === "run_command" ? 3 : 2);
  });
}

test("native child updates use the root's prompt lifetime and pin autonomous work after it", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  const childUpdate = (update) =>
    f.proxy.fromAgent({
      method: "session/update",
      params: { sessionId: "agy-native-child", update },
    });
  // Native child tool IDs are not the proxy's remote subagent IDs and
  // can overlap the parent's; their synchronous completion is not a pin.
  await f.update("tool_call", {
    name: "run_command",
    toolCallId: "shared-id",
    status: "in_progress",
    rawInput: { CommandLine: "echo fixture" },
  });
  await childUpdate({
    sessionUpdate: "tool_call",
    name: "run_command",
    toolCallId: "shared-id",
    status: "in_progress",
    rawInput: { CommandLine: "echo child" },
  });
  assert.equal(f.activity().knownCount, 2);
  assert.equal(f.activity().backgroundCount, 0);
  assert.deepEqual(f.activity().tasks, []);
  const observed = [...f.proxy.directNativeTasks.values()].map((entry) => entry.task);
  assert.equal(new Set(observed.map(({ taskId }) => taskId)).size, 2);
  assert.deepEqual(
    observed.map(({ title }) => title),
    ["echo fixture", "echo child"],
  );
  await childUpdate({
    sessionUpdate: "tool_call_update",
    toolCallId: "shared-id",
    status: "completed",
  });
  await f.update("tool_call_update", { toolCallId: "shared-id", status: "completed" });
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.proxy.directNativePinned, false);
  assert.deepEqual(
    f.pins().map(([, frame]) => frame.params.knownCount),
    [1, 2, 1, 0],
  );
  await childUpdate({
    sessionUpdate: "agent_message_chunk",
    content: { type: "text", text: "Background child activity" },
  });
  assert.equal(f.activity().state, "active");
  assert.equal(f.activity().knownCount, null);
});

test("out-of-turn execution (not config, usage or replays) pins and failed close does not release", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.update("available_commands_update", { availableCommands: [] });
  await f.update("usage_update", { used: 10 });
  assert.equal(f.pins().length, 0);
  await f.update("agent_thought_chunk", { content: { type: "text", text: "autonomous" } });
  assert.deepEqual(f.activity(), {
    sessionId: f.sessionId,
    state: "active",
    knownCount: null,
    tasks: [],
  });
  await f.client("close", "session/close", { sessionId: f.sessionId });
  await f.proxy.fromAgent({ id: "close", error: { code: -32603, message: "failed" } });
  assert.equal(f.proxy.directNativePinned, true);
  assert.equal(f.pins().length, 1);
});

test("unknown native mode prefers a vendor auto transition for both switch methods", async (t) => {
  for (const method of ["session/set_mode", "session/set_config_option"]) {
    const f = await proxyFixture(t);
    await f.client("load", "session/load", { sessionId: f.sessionId, cwd: "/repo" });
    await f.result("load", {});
    assert.equal(f.state().mode, "plan");
    await f.client("switch", method, {
      sessionId: f.sessionId,
      ...(method === "session/set_mode"
        ? { modeId: "bypassPermissions" }
        : { configId: "mode", value: "bypassPermissions" }),
    });
    assert.equal(
      f.replies("switch")[0][1].params.modeId ?? f.replies("switch")[0][1].params.value,
      "auto",
    );
    await f.result("switch", {});
    assert.equal(f.state().mode, "writable");
    assert.equal(f.proxy.directNativePermissionMode, "bypassPermissions");
  }
});

test("direct-native offers native swarm, workflow, schedule and learn commands while hiding browser", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.update("available_commands_update", {
    availableCommands: [
      { name: "compact" },
      { name: "swarm" },
      { name: "run-workflow" },
      { name: "schedule" },
      { name: "learn" },
      { name: "browser" },
      { name: "goal" },
    ],
  });
  const offered = f.wire.at(-1)[1].params.update.availableCommands.map((command) => command.name);
  assert.deepEqual(offered, ["compact", "swarm", "run-workflow", "schedule", "learn", "goal"]);
});

test("direct-native normalizes MCP, web, and run_command tool cards for Cowboy Web UI", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  await f.update("tool_call", {
    toolCallId: "mcp-1",
    name: "mcp_cowboy_cowboy_status",
    title: "Run mcp_cowboy_cowboy_status",
    kind: "other",
    rawInput: { toolSummary: "Check status", extra: true },
    status: "in_progress",
  });
  let shown = f.wire.at(-1)[1].params.update;
  assert.equal(shown.name, "mcp__cowboy__cowboy_status");
  assert.equal(shown.title, "cowboy · cowboy_status");
  assert.deepEqual(shown.rawInput, { extra: true });

  await f.update("tool_call_update", {
    toolCallId: "mcp-1",
    status: "completed",
  });
  shown = f.wire.at(-1)[1].params.update;
  assert.equal(shown.name, "mcp__cowboy__cowboy_status");

  await f.update("tool_call", {
    toolCallId: "web-1",
    name: "search_web",
    rawInput: { query: "Antigravity ACP" },
    status: "in_progress",
  });
  shown = f.wire.at(-1)[1].params.update;
  assert.equal(shown.name, "WebSearch");
  assert.equal(shown.kind, "search");
  assert.equal(shown.title, "Antigravity ACP");

  await f.update("tool_call", {
    toolCallId: "cmd-1",
    name: "run_command",
    kind: "other",
    rawInput: { CommandLine: "pwd", toolSummary: "Print working directory" },
    status: "in_progress",
  });
  shown = f.wire.at(-1)[1].params.update;
  assert.equal(shown.kind, "execute");
  assert.equal(shown.rawInput.description, "Print working directory");
  await f.update("tool_call_update", { toolCallId: "cmd-1", status: "completed" });
  assert.equal(f.wire.at(-1)[1].params.update.kind, "execute");
});

test("direct-native pins background schedule, swarm add, and async run_workflow without pinning reads", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  await f.update("tool_call", {
    toolCallId: "swarm-status",
    name: "swarm",
    rawInput: { action: "status" },
    status: "completed",
  });
  await f.update("tool_call", {
    toolCallId: "wf-sync",
    name: "run_workflow",
    rawInput: { Script: "print(1)", WaitMsBeforeAsync: 5000 },
    status: "completed",
  });
  assert.equal(f.pins().length, 1);
  assert.equal(f.activity().state, "idle");
  assert.equal(f.activity().knownCount, 0);
  assert.deepEqual(f.activity().tasks, [
    {
      entityType: "tool",
      taskId: "workflow:wf-sync",
      status: "done",
      title: "Workflow",
      taskKind: "workflow",
      startedAtMs: FIXTURE_NOW,
    },
  ]);

  for (const [id, name, rawInput] of [
    ["sched-1", "schedule", { DurationSeconds: 60, Prompt: "ping" }],
    ["swarm-add", "swarm", { action: "add", name: "worker", brief: "do work" }],
    ["wf-async", "run_workflow", { Script: "print(2)" }],
  ]) {
    const sub = await proxyFixture(t);
    await sub.open("default");
    await sub.prompt();
    await sub.update("tool_call", {
      toolCallId: id,
      name,
      rawInput,
      status: "completed",
    });
    assert.equal(sub.activity().state, "active");
    assert.equal(sub.activity().knownCount, null);
    assert.equal(sub.activity().tasks.length, 1);
    assert.equal(sub.activity().tasks[0].status, "running");
  }
});

test("direct-native switches from native auto mode to bypassPermissions locally", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.client("to-auto", "session/set_mode", { sessionId: f.sessionId, modeId: "auto" });
  await f.result("to-auto", {});
  assert.equal(f.proxy.directNativePermissionMode, "auto");
  await f.client("to-bypass", "session/set_mode", {
    sessionId: f.sessionId,
    modeId: "bypassPermissions",
  });
  assert.equal(f.replies("to-bypass").length, 0);
  assert.equal(f.proxy.directNativePermissionMode, "bypassPermissions");
  assert.equal(f.state().mode, "writable");
});

test("late terminal updates release only the last tracked activity", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  for (const toolCallId of ["one", "two"]) {
    await f.update("tool_call", { name: "run_command", toolCallId, status: "in_progress" });
  }
  assert.equal(f.activity().knownCount, 2);
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.proxy.directNativePinned, true);
  await f.update("tool_call_update", { toolCallId: "one", status: "completed" });
  assert.equal(f.proxy.directNativePinned, true);
  assert.equal(f.activity().knownCount, 1);
  assert.deepEqual(
    f.activity().tasks.map(({ taskId, status }) => [taskId, status]),
    [
      ["cmd:two", "running"],
      ["cmd:one", "done"],
    ],
  );
  await f.update("tool_call_update", { toolCallId: "two", status: "failed" });
  assert.equal(f.proxy.directNativePinned, false);
  assert.equal(f.activity().state, "idle");
  assert.equal(f.activity().knownCount, 0);
  assert.equal(f.task("cmd:two").status, "failed");
  const settledCount = f.pins().length;
  assert.equal(settledCount, 5, "foreground pins plus admission at the prompt boundary");
  await f.update("tool_call_update", { toolCallId: "two", status: "failed" });
  assert.equal(f.pins().length, settledCount, "repeated terminal reports are not new execution");
});

test("swarm cleanup releases only its own persistent reason", async (t) => {
  for (const daemon of [false, true]) {
    const f = await proxyFixture(t);
    await f.open("default");
    await f.prompt();
    await f.update("tool_call", {
      name: "swarm",
      toolCallId: "add",
      status: "completed",
      rawInput: { action: "add" },
    });
    if (daemon)
      await f.update("tool_call", {
        name: "run_command",
        toolCallId: "daemon",
        status: "completed",
        rawInput: { IsDaemon: true },
      });
    await f.update("tool_call", {
      name: "swarm",
      toolCallId: "kill",
      status: "completed",
      rawInput: { action: "kill" },
    });
    await f.result("prompt", { stopReason: "end_turn" });
    assert.equal(f.proxy.directNativePinned, daemon);
  }
});

test("advertised auto is preferred from a confirmed default mode", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  f.proxy.directNativeAvailableModes = [...NATIVE_MODES, { id: "auto", name: "Auto" }];
  await f.client("bypass", "session/set_mode", {
    sessionId: f.sessionId,
    modeId: "bypassPermissions",
  });
  assert.equal(f.replies("bypass")[0][1].params.modeId, "auto");
  await f.result("bypass", {});
  assert.equal(f.proxy.directNativePermissionMode, "bypassPermissions");
});

test("subagent cleanup and later-turn completion defer idle until prompt settles", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  await f.update("tool_call", {
    name: "invoke_subagent",
    toolCallId: "child",
    status: "in_progress",
  });
  await f.update("tool_call", { name: "run_command", toolCallId: "cmd", status: "in_progress" });
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.proxy.directNativePinned, true);
  await f.client("next", "session/prompt", {
    sessionId: f.sessionId,
    prompt: [{ type: "text", text: "continue" }],
  });
  await f.update("tool_call", {
    name: "manage_subagents",
    toolCallId: "cleanup",
    status: "in_progress",
    rawInput: { action: "kill_all" },
  });
  await f.update("tool_call_update", { toolCallId: "cleanup", status: "completed" });
  await f.update("tool_call_update", { toolCallId: "cmd", status: "completed" });
  assert.equal(f.proxy.directNativePinned, true);
  assert.equal(f.activity().knownCount, 0);
  assert.equal(f.task("subagent:child").status, "stopped");
  await f.result("next", { stopReason: "end_turn" });
  assert.equal(f.proxy.directNativePinned, false);
});

test("direct-native task titles and status changes come from the original native arguments", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  const long = "x".repeat(300);
  await f.tool(
    "summary",
    "run_command",
    { toolSummary: `  ${long}  `, CommandLine: "pwd" },
    "in_progress",
  );
  const count = f.pins().length;
  await f.update("tool_call_update", { toolCallId: "summary", status: "in_progress" });
  assert.equal(f.pins().length, count);
  assert.equal(f.observedTask("cmd:summary").title, long.slice(0, 200));
  await f.tool("line", "run_command", { CommandLine: "\n  \r\n  pwd \r\nsecond line" });
  assert.equal(f.observedTask("cmd:line").title, "pwd");
  await f.tool(
    "role",
    "invoke_subagent",
    { Role: "Research role", TypeName: "other" },
    "in_progress",
  );
  await f.update("tool_call_update", { toolCallId: "role", status: "cancelled" });
  assert.deepEqual(f.task("subagent:role"), {
    entityType: "subagent",
    taskId: "subagent:role",
    title: "Research role",
    status: "stopped",
    taskKind: "subagent",
    startedAtMs: FIXTURE_NOW,
    detail: "other",
  });
  await f.tool(
    "sync",
    "run_workflow",
    { Description: "Fast workflow", WaitMsBeforeAsync: 500 },
    "in_progress",
  );
  assert.equal(f.activity().knownCount, 2);
  await f.update("tool_call_update", { toolCallId: "sync", status: "completed" });
  assert.equal(f.task("workflow:sync").status, "done");
  assert.equal(f.task("workflow:sync").title, "Fast workflow");
  // A partial announcement may be refined by an explicit synchronous wait.
  await f.tool("sync-late", "run_workflow", { Description: "Fast" }, "in_progress");
  await f.update("tool_call_update", {
    toolCallId: "sync-late",
    rawInput: { Description: "Fast", WaitMsBeforeAsync: 500 },
    status: "completed",
  });
  assert.equal(f.task("workflow:sync-late").status, "done");
  assert.equal(f.activity().knownCount, 1);
  await f.tool("cron", "schedule", { CronExpression: "0 12 * * *", Prompt: "Reminder" });
  await f.tool("duration", "schedule", { DurationSeconds: 30, Prompt: "Reminder" });
  await f.tool("prompt", "schedule", { Prompt: "Reminder" });
  assert.equal(f.task("schedule:cron").title, "Cron 0 12 * * * · Reminder");
  assert.equal(f.task("schedule:duration").title, "Timer 30s · Reminder");
  assert.equal(f.task("schedule:prompt").title, "Timer · Reminder");
  assert.equal(f.activity().knownCount, null);
  await f.update("tool_call_update", { toolCallId: "summary", status: "completed" });
  assert.equal(f.observedTask("cmd:summary").title, long.slice(0, 200));
});

test("direct-native timer metadata remains stable across updates and into the expiry grace window", async (t) => {
  let now = FIXTURE_NOW + 0.9;
  const f = await proxyFixture(t, { now: () => now });
  await f.open("default");
  await f.prompt();
  await f.tool("timer", "schedule", { Prompt: "Check" }, "in_progress");
  assert.equal(f.task("schedule:timer").taskKind, "timer");
  assert.equal(f.task("schedule:timer").startedAtMs, FIXTURE_NOW);
  assert.equal(f.task("schedule:timer").dueAtMs, undefined);
  now += 500;
  const count = f.pins().length;
  await f.update("tool_call_update", {
    toolCallId: "timer",
    rawInput: { DurationSeconds: 1.2345, Prompt: "Check" },
    status: "in_progress",
  });
  assert.equal(f.pins().length, count + 1);
  const timer = f.task("schedule:timer");
  assert.equal(timer.startedAtMs, FIXTURE_NOW);
  assert.equal(timer.dueAtMs, FIXTURE_NOW + 1235);
  assert.equal(timer.detail, "Check");
  await f.update("tool_call_update", {
    toolCallId: "timer",
    rawInput: { DurationSeconds: 10 },
    status: "completed",
  });
  assert.equal(f.task("schedule:timer").dueAtMs, timer.dueAtMs);
  assert.equal(f.task("schedule:timer").startedAtMs, timer.startedAtMs);
  assert.equal(f.task("schedule:timer").detail, timer.detail);
  now = timer.dueAtMs + 4_999.9;
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.proxy.directNativePinned, true);
  assert.equal(f.proxy.directNativePinReasons.has("schedule"), true);
  assert.equal(f.activity().state, "active");
  assert.equal(f.task("schedule:timer").status, "running");
  await f.prompt();
  await f.tool("kill", "manage_task", { action: "kill", task_id: "schedule:timer" });
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.proxy.directNativePinned, false);
  assert.equal(f.task("schedule:timer").status, "stopped");
  assert.equal(f.timers.size, 0);
});

test("one-shot timers release the schedule pin at the end of the grace window without ACP updates", async (t) => {
  let now = FIXTURE_NOW;
  const f = await proxyFixture(t, { now: () => now });
  await f.open("default");
  await f.prompt();
  await f.tool("timer", "schedule", { DurationSeconds: 2, Prompt: "Check" });
  await f.result("prompt", { stopReason: "end_turn" });
  const handle = f.proxy.directNativeTimerHandle;
  assert.equal(handle.delay, 7_000);
  assert.equal(handle.unreferenced, true);
  assert.equal(f.timers.size, 1);
  const count = f.pins().length;
  now += 6_999;
  settleDirectNativeActivity(f.proxy, f.sessionId);
  assert.equal(f.task("schedule:timer").status, "running");
  assert.deepEqual([...f.proxy.directNativePinReasons], ["schedule"]);
  assert.equal(f.proxy.directNativePinned, true);
  assert.equal(f.activity().state, "active");
  assert.equal(f.activity().knownCount, null);
  assert.equal(f.pins().length, count);
  assert.equal(f.proxy.directNativeTimerHandle.delay, 1);
  assert.equal(f.timers.size, 1);
  assert.equal(f.timers.has(handle), false);
  // Even an already-dispatched callback from the replaced timer is harmless.
  const current = f.proxy.directNativeTimerHandle;
  handle.callback();
  assert.equal(f.proxy.directNativeTimerHandle, current);
  now += 1;
  f.fireTimer();
  assert.equal(f.task("schedule:timer").status, "done");
  assert.equal(f.proxy.directNativePinReasons.size, 0);
  assert.equal(f.proxy.directNativePinned, false);
  assert.equal(f.activity().state, "idle");
  assert.equal(f.activity().knownCount, 0);
  assert.equal(f.pins().length, count + 1);
  assert.equal(f.proxy.directNativeTimerHandle, undefined);
  assert.equal(f.timers.size, 0);
  // A delayed completion of the retired registration must not resurrect it.
  await f.update("tool_call_update", { toolCallId: "timer", status: "completed" });
  assert.equal(f.pins().length, count + 1);
});

test("overlapping one-shot timers share one wakeup and never expire a recurring schedule", async (t) => {
  let now = FIXTURE_NOW;
  const f = await proxyFixture(t, { now: () => now });
  f.proxy.directNativeTimerGraceMs = 100;
  await f.open("default");
  await f.prompt();
  await f.tool("later", "schedule", { DurationSeconds: 5 });
  assert.equal(f.proxy.directNativeTimerHandle.delay, 5_100);
  for (const id of ["first", "also-first"]) {
    await f.tool(id, "schedule", { DurationSeconds: 1 });
    assert.equal(f.proxy.directNativeTimerHandle.delay, 1_100);
    assert.equal(f.timers.size, 1);
  }
  await f.tool("cron", "schedule", {
    CronExpression: "*/5 * * * *",
    DurationSeconds: 1,
  });
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.task("schedule:cron").dueAtMs, undefined);
  now += 1_100;
  f.fireTimer();
  for (const id of ["first", "also-first"]) assert.equal(f.task(`schedule:${id}`).status, "done");
  assert.equal(f.task("schedule:later").status, "running");
  assert.equal(f.proxy.directNativeTimerHandle.delay, 4_000);
  assert.equal(f.timers.size, 1);
  assert.deepEqual([...f.proxy.directNativePinReasons], ["schedule"]);
  now += 4_000;
  f.fireTimer();
  assert.equal(f.task("schedule:later").status, "done");
  assert.equal(f.task("schedule:cron").status, "running");
  assert.deepEqual([...f.proxy.directNativePinReasons], ["schedule"]);
  assert.equal(f.proxy.directNativePinned, true);
  assert.equal(f.proxy.directNativeTimerHandle, undefined);
  assert.equal(f.timers.size, 0);
  now += 10_000_000;
  settleDirectNativeActivity(f.proxy, f.sessionId);
  assert.equal(f.task("schedule:cron").status, "running");
  assert.equal(f.activity().state, "active");
  assert.equal(f.timers.size, 0);
});

test("a late-approved one-shot timer stays pinned until duration + grace after registration completes", async (t) => {
  let now = FIXTURE_NOW;
  const f = await proxyFixture(t, { now: () => now });
  await f.open("default");
  await f.prompt();
  await f.tool("timer", "schedule", { DurationSeconds: 1 }, "pending");
  await f.result("prompt", { stopReason: "end_turn" });
  now += 10_000;
  settleDirectNativeActivity(f.proxy, f.sessionId);
  assert.equal(f.task("schedule:timer").status, "running");
  assert.deepEqual([...f.proxy.directNativePinReasons], ["schedule"]);
  assert.equal(f.proxy.directNativePinned, true);
  assert.equal(f.proxy.directNativeTimerHandle, undefined);
  assert.equal(f.timers.size, 0);
  await f.update("tool_call_update", { toolCallId: "timer", status: "completed" });
  assert.equal(f.task("schedule:timer").status, "running");
  assert.deepEqual([...f.proxy.directNativePinReasons], ["schedule"]);
  assert.equal(f.proxy.directNativePinned, true);
  assert.equal(f.activity().state, "active");
  assert.equal(f.activity().knownCount, null);
  assert.equal(f.proxy.directNativeTimerHandle.delay, 6_000);
  assert.equal(f.timers.size, 1);
  now += 5_999;
  settleDirectNativeActivity(f.proxy, f.sessionId);
  assert.equal(f.task("schedule:timer").status, "running");
  assert.equal(f.proxy.directNativePinned, true);
  now += 1;
  f.fireTimer();
  assert.equal(f.task("schedule:timer").status, "done");
  assert.equal(f.proxy.directNativePinReasons.size, 0);
  assert.equal(f.proxy.directNativePinned, false);
  assert.equal(f.activity().state, "idle");
  assert.equal(f.activity().knownCount, 0);
  assert.equal(f.timers.size, 0);
});

test("long one-shot timers clamp the timeout and reschedule until their actual expiry", async (t) => {
  let now = FIXTURE_NOW;
  const f = await proxyFixture(t, { now: () => now });
  await f.open("default");
  await f.prompt();
  await f.tool("long", "schedule", { DurationSeconds: 3_000_000 });
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.proxy.directNativeTimerHandle.delay, 2_147_483_647);
  const expiry = f.task("schedule:long").dueAtMs + 5_000;
  now += 2_147_483_647;
  f.fireTimer();
  assert.equal(f.task("schedule:long").status, "running");
  assert.equal(f.proxy.directNativePinned, true);
  assert.equal(f.proxy.directNativeTimerHandle.delay, expiry - now);
  assert.equal(f.timers.size, 1);
  now = expiry;
  f.fireTimer();
  assert.equal(f.task("schedule:long").status, "done");
  assert.equal(f.proxy.directNativePinned, false);
  assert.equal(f.activity().knownCount, 0);
  assert.equal(f.proxy.directNativeTimerHandle, undefined);
  assert.equal(f.timers.size, 0);
});

test("closing a direct-native session releases its pending timer wakeup", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  await f.tool("timer", "schedule", { DurationSeconds: 60 });
  await f.result("prompt", { stopReason: "end_turn" });
  const handle = f.proxy.directNativeTimerHandle;
  assert.ok(f.timers.has(handle));
  await f.client("close", "session/close", { sessionId: f.sessionId });
  await f.result("close", {});
  assert.equal(f.proxy.directNativeTimerHandle, undefined);
  assert.equal(f.timers.size, 0);
  assert.deepEqual(f.activity(), {
    sessionId: f.sessionId,
    state: "idle",
    knownCount: 0,
    tasks: [],
  });
  const count = f.pins().length;
  handle.callback();
  assert.equal(f.pins().length, count);
  assert.equal(f.timers.size, 0);
});

test("direct-native cron refinement and bounded details never create non-timer deadlines", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  await f.tool("cron", "schedule", { DurationSeconds: 10 }, "in_progress");
  assert.equal(f.task("schedule:cron").dueAtMs, FIXTURE_NOW + 10_000);
  await f.update("tool_call_update", {
    toolCallId: "cron",
    rawInput: { CronExpression: "0 12 * * *", DurationSeconds: 10 },
    status: "in_progress",
  });
  await f.update("tool_call_update", { toolCallId: "cron", status: "completed" });
  assert.equal(f.task("schedule:cron").taskKind, "cron");
  assert.equal(f.task("schedule:cron").startedAtMs, FIXTURE_NOW);
  assert.equal(f.task("schedule:cron").dueAtMs, undefined);
  assert.equal(f.task("schedule:cron").detail, "0 12 * * *");
  for (const [id, duration] of [
    ["zero", 0],
    ["negative", -1],
    ["invalid", "NaN"],
    ["huge", 1e100],
  ]) {
    await f.tool(id, "schedule", { DurationSeconds: duration });
    assert.equal(f.task(`schedule:${id}`).dueAtMs, undefined);
  }
  const long = "x".repeat(199) + "😀" + "extra";
  await f.tool("command", "run_command", {
    toolSummary: "Run",
    CommandLine: `  ${long}  \nsecond line`,
    DurationSeconds: 10,
  });
  const command = f.observedTask("cmd:command");
  assert.equal(command.taskKind, "command");
  assert.equal(command.dueAtMs, undefined);
  assert.equal(command.detail.length, 200);
  assert.equal(command.detail.isWellFormed(), true);
  await f.tool("same", "run_command", { CommandLine: "pwd" });
  assert.equal(f.observedTask("cmd:same").detail, undefined);
  await f.tool("late-detail", "run_command", { toolSummary: "Inspect" }, "in_progress");
  const count = f.pins().length;
  await f.update("tool_call_update", {
    toolCallId: "late-detail",
    rawInput: { toolSummary: "Inspect", CommandLine: "pwd" },
    status: "in_progress",
  });
  assert.equal(f.pins().length, count, "foreground details do not publish dock updates");
  assert.equal(f.observedTask("cmd:late-detail").detail, "pwd");
  await f.tool("cron-first", "schedule", { CronExpression: "*/5 * * * *", DurationSeconds: 60 });
  assert.equal(f.task("schedule:cron-first").taskKind, "cron");
  assert.equal(f.task("schedule:cron-first").dueAtMs, undefined);
});

test("manage_task kill releases only uniquely matched persistent work and its reason", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  await f.tool("d1", "run_command", { IsDaemon: true, toolSummary: "Daemon one" });
  await f.tool("d2", "run_command", { IsDaemon: true, toolSummary: "Server native-id" });
  await f.tool("timer", "schedule", { DurationSeconds: 60 });
  await f.tool("workflow", "run_workflow", { Description: "Background workflow" });
  await f.result("prompt", { stopReason: "end_turn" });
  // An unobserved ID or failed kill is never proof of cessation.
  await f.prompt();
  await f.tool("missing", "manage_task", { Action: "kill", TaskId: "unknown" });
  await f.tool("failed", "manage_task", { Action: "kill", TaskId: "d1" }, "failed");
  assert.equal(f.task("cmd:d1").status, "running");
  assert.equal(f.proxy.directNativePinReasons.size, 3);
  // Inherit the cleanup arguments on the terminal, nameless update.
  await f.tool("kill-1", "manage_task", { Action: "kill", TaskId: "d1" }, "in_progress");
  await f.update("tool_call_update", { toolCallId: "kill-1", status: "completed" });
  assert.equal(f.task("cmd:d1").status, "stopped");
  assert.equal(f.task("cmd:d1").taskKind, "daemon");
  assert.equal(f.task("cmd:d2").status, "running");
  assert.equal(f.proxy.directNativePinReasons.has("daemon"), true);
  // Bare title or non-colon suffix cannot match an unrelated daemon.
  await f.tool("kill-loose", "manage_task", { action: "kill", task_id: "native-id" });
  assert.equal(f.task("cmd:d2").status, "running");
  assert.equal(f.proxy.directNativePinReasons.has("daemon"), true);
  await f.tool("kill-2", "manage_task", { action: "kill", task_id: "cmd:d2" });
  assert.equal(f.task("cmd:d2").status, "stopped");
  assert.equal(f.task("cmd:d2").taskKind, "daemon");
  assert.equal(f.proxy.directNativePinReasons.has("daemon"), false);
  assert.equal(f.activity().knownCount, null);
  await f.tool("kill-timer", "manage_task", { action: "kill", task_id: "schedule:timer" });
  assert.equal(f.task("schedule:timer").status, "stopped");
  assert.deepEqual([...f.proxy.directNativePinReasons], ["workflow"]);
  await f.tool("kill-workflow", "manage_task", { Action: "kill", TaskId: "workflow:workflow" });
  assert.equal(f.task("workflow:workflow").status, "stopped");
  assert.equal(f.activity().knownCount, 0);
  assert.equal(f.proxy.directNativePinned, true);
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.proxy.directNativePinned, false);
});

const textResult = (text) => [{ type: "content", content: { type: "text", text } }];

for (const split of [false, true]) {
  test(`daemon commands that finish synchronously release their pin (${split ? "two" : "one"} frame)`, async (t) => {
    const f = await proxyFixture(t);
    await f.open("default");
    const rawInput = { IsDaemon: true, WaitMsBeforeAsync: 10_000 };
    for (const [id, exit, status] of [
      ["success", "Command exited with code 0.", "done"],
      ["failure", "Command exited with code 1.", "failed"],
      ["negative-exit", "Command exited with code -9.", "failed"],
      ["terminated", "Command was terminated by signal or canceled.", "stopped"],
      ["sync", "Command completed synchronously.", "done"],
    ]) {
      await f.prompt();
      const output = `Created At: 2026-12-06T17:06:44Z\nCompleted At: 2026-12-06T17:06:45Z\n${exit}`;
      if (split) {
        await f.tool(id, "run_command", rawInput, "in_progress");
        assert.equal(f.observedTask(`cmd:${id}`).status, "running");
        assert.deepEqual([...f.proxy.directNativePinReasons], ["daemon"]);
        assert.equal(f.proxy.directNativePinned, true);
        await f.update("tool_call_update", {
          toolCallId: id,
          status: "completed",
          rawOutput: output,
        });
      } else {
        await f.tool(id, "run_command", rawInput, "completed", textResult(output));
      }
      assert.equal(f.observedTask(`cmd:${id}`).status, status);
      assert.equal(f.task(`cmd:${id}`), undefined);
      assert.equal(f.observedTask(`cmd:${id}`).taskKind, "daemon");
      assert.equal(f.proxy.directNativePinReasons.size, 0);
      assert.equal(f.activity()?.state ?? "idle", "idle");
      assert.equal(f.activity()?.knownCount ?? 0, 0);
      await f.result("prompt", { stopReason: "end_turn" });
      assert.equal(f.proxy.directNativePinned, false);
    }
  });
}

test("native task IDs keep background daemons pinned even when other commands finish synchronously", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  const rawInput = { IsDaemon: true };
  await f.tool(
    "background",
    "run_command",
    rawInput,
    "completed",
    textResult("Tool is running as a background task with Task ID: conv/task-1"),
  );
  // Exit-like text does not prove synchronous execution if either output
  // channel identifies a native background task.
  await f.update("tool_call", {
    toolCallId: "raw-id",
    name: "run_command",
    rawInput,
    status: "completed",
    rawOutput: { taskId: "conv/task-2" },
    content: textResult("Command exited with code 1."),
  });
  await f.update("tool_call", {
    toolCallId: "content-id",
    name: "run_command",
    rawInput,
    status: "completed",
    rawOutput: "Command exited with code 0.",
    content: textResult("Task ID: conv/task-3"),
  });
  await f.tool("sync", "run_command", rawInput, "in_progress");
  await f.update("tool_call_update", {
    toolCallId: "sync",
    status: "completed",
    content: textResult("Command exited with code 0."),
  });
  assert.equal(f.observedTask("cmd:sync").status, "done");
  assert.equal(f.task("cmd:sync"), undefined);
  for (const id of ["background", "raw-id", "content-id"]) {
    assert.equal(f.task(`cmd:${id}`).status, "running");
    assert.equal(f.task(`cmd:${id}`).taskKind, "daemon");
  }
  assert.deepEqual([...f.proxy.directNativePinReasons], ["daemon"]);
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.proxy.directNativePinned, true);
  assert.equal(f.activity().state, "active");
  assert.equal(f.activity().knownCount, null);
});

test("commands that outlive WaitMsBeforeAsync remain active waiting commands, not passive daemons", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  await f.tool(
    "async-command",
    "run_command",
    { CommandLine: "sleep 2", WaitMsBeforeAsync: 500 },
    "in_progress",
  );
  assert.equal(f.observedTask("cmd:async-command").taskKind, "command");
  assert.equal(f.task("cmd:async-command"), undefined);
  await f.update("tool_call_update", {
    toolCallId: "async-command",
    status: "completed",
    rawOutput: { taskId: "conv/task-1" },
  });
  await f.result("prompt", { stopReason: "end_turn" });
  await f.update("tool_call_update", { toolCallId: "async-command", status: "completed" });
  assert.equal(f.task("cmd:async-command").status, "running");
  assert.equal(f.task("cmd:async-command").taskKind, "command");
  // Both kinds of background command share the same persistent pin reason.
  assert.deepEqual([...f.proxy.directNativePinReasons], ["daemon"]);
  assert.equal(f.proxy.directNativePinned, true);
  assert.equal(f.activity().knownCount, null);
  await f.prompt();
  await f.tool("kill", "manage_task", { Action: "kill", TaskId: "conv/task-1" });
  assert.equal(f.task("cmd:async-command").status, "stopped");
  assert.equal(f.task("cmd:async-command").taskKind, "command");
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.proxy.directNativePinned, false);
});

test("manage_task list clears only positively confirmed empty daemon, schedule and workflow lifetimes", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  await f.tool("d", "run_command", { IsDaemon: true });
  await f.tool("s", "schedule", { Prompt: "Reminder" });
  await f.tool("w", "run_workflow", {});
  await f.tool("swarm", "swarm", { action: "add", name: "worker" });
  await f.tool("cmd", "run_command", {}, "in_progress");
  for (const [index, content] of [
    undefined,
    textResult("Task list unavailable"),
    textResult("No completed tasks"),
    textResult("No running tasks? Running tasks: 2"),
    textResult("No running tasks.\nScheduled: Reminder"),
    textResult("Running tasks: [some-task]"),
  ].entries()) {
    await f.tool(`list-${index}`, "manage_task", { action: "list" }, "completed", content);
    assert.equal(f.proxy.directNativePinReasons.size, 4);
  }
  // A child conversation's empty task list cannot clear the owner's pins.
  await f.proxy.fromAgent({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: "native-child-session",
      update: {
        sessionUpdate: "tool_call",
        toolCallId: "child-list-empty",
        name: "manage_task",
        rawInput: { action: "list" },
        status: "completed",
        content: textResult("[]"),
      },
    },
  });
  assert.equal(f.proxy.directNativePinReasons.size, 4);
  await f.tool("list-failed", "manage_task", { action: "list" }, "failed", textResult("[]"));
  assert.equal(f.proxy.directNativePinReasons.size, 4);
  await f.tool("list-empty", "manage_task", { Action: "list" }, "in_progress");
  await f.update("tool_call_update", {
    toolCallId: "list-empty",
    status: "completed",
    content: textResult("Running tasks: []"),
  });
  for (const id of ["cmd:d", "schedule:s", "workflow:w"]) assert.equal(f.task(id).status, "done");
  assert.equal(f.task("cmd:d").taskKind, "daemon");
  assert.equal(f.observedTask("cmd:cmd").status, "running");
  assert.equal(f.task("swarm:worker").status, "running");
  assert.deepEqual([...f.proxy.directNativePinReasons], ["swarm"]);
  assert.equal(f.activity().knownCount, null);
  await f.tool("kill-swarm", "swarm", { action: "kill", name: "worker" });
  assert.equal(f.activity().knownCount, 1);
  await f.update("tool_call_update", { toolCallId: "cmd", status: "completed" });
  assert.equal(f.activity().knownCount, 0);
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.proxy.directNativePinned, false);
});

test("manage_task list recognizes empty results but cannot clear unsolicited activity", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.update("agent_message_chunk", { content: { type: "text", text: "Autonomous work" } });
  await f.prompt();
  for (const [index, result] of [
    "[]",
    "{}",
    "No active background tasks",
    "No running tasks",
    "0 running tasks",
    "Running tasks: none",
    "Running tasks: 0",
  ].entries()) {
    await f.tool(`daemon-${index}`, "run_command", { IsDaemon: true });
    await f.tool(
      `list-${index}`,
      "manage_task",
      { Action: "list" },
      "completed",
      textResult(result),
    );
    assert.equal(f.task(`cmd:daemon-${index}`).status, "done");
    assert.deepEqual([...f.proxy.directNativePinReasons], ["unsolicited"]);
    assert.equal(f.activity().knownCount, null);
  }
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.proxy.directNativePinned, true);
});

test("swarm add tracks each worker and killing one worker does not release its siblings", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  await f.tool(
    "shards",
    "swarm",
    { action: "add", name: "slice", tasks: ["a", "b"] },
    "in_progress",
  );
  await f.tool("n-workers", "swarm", { Action: "add", name: "team", n: 2 });
  await f.tool("fallback", "swarm", { action: "add" });
  assert.deepEqual(
    [...f.proxy.directNativeSwarmWorkers],
    ["slice-1", "slice-2", "team-1", "team-2", "fallback"],
  );
  assert.equal(f.activity().knownCount, null);
  assert.deepEqual(f.task("swarm:slice-1"), {
    entityType: "subagent",
    taskId: "swarm:slice-1",
    title: "slice-1",
    status: "running",
    taskKind: "swarm",
    startedAtMs: FIXTURE_NOW,
  });
  await f.tool("kill-one", "swarm", { action: "kill", name: "slice-1" });
  assert.equal(f.task("swarm:slice-1").status, "stopped");
  assert.equal(f.task("swarm:slice-2").status, "running");
  await f.update("tool_call_update", { toolCallId: "shards", status: "completed" });
  assert.equal(
    f.task("swarm:slice-1").status,
    "stopped",
    "late add completion cannot resurrect killed worker",
  );
  await f.tool("duplicate", "swarm", { action: "add", name: "team-1" }, "in_progress");
  await f.update("tool_call_update", { toolCallId: "duplicate", status: "failed" });
  assert.equal(f.task("swarm:team-1").status, "running");
  await f.tool("unknown", "swarm", { action: "kill", name: "not-a-worker" });
  assert.equal(f.proxy.directNativeSwarmWorkers.size, 4);
  await f.tool("kill-two", "swarm", { action: "kill", name: "slice-2" });
  await f.tool("kill-three", "swarm", { action: "kill", name: "team-1" });
  await f.tool("kill-four", "swarm", { action: "kill", name: "team-2" });
  assert.deepEqual([...f.proxy.directNativeSwarmWorkers], ["fallback"]);
  assert.equal(f.proxy.directNativePinReasons.has("swarm"), true);
  await f.tool("kill-last", "swarm", { action: "kill", name: "fallback" });
  assert.equal(f.proxy.directNativeSwarmWorkers.size, 0);
  assert.equal(f.proxy.directNativePinReasons.has("swarm"), false);
  assert.equal(f.activity().knownCount, 0);
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.proxy.directNativePinned, false);
});

test("manage_subagents kill targets observed IDs and kill_all leaves non-invocations alone", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  for (const id of ["one", "two", "three"]) await f.tool(id, "invoke_subagent", {}, "in_progress");
  await f.tool("command", "run_command", {}, "in_progress");
  assert.equal(f.activity().knownCount, 4);
  await f.tool("kill1", "manage_subagents", {
    Action: "kill",
    ConversationIds: ["one", "unknown"],
  });
  assert.equal(f.task("subagent:one").status, "stopped");
  assert.equal(f.activity().knownCount, 3);
  await f.tool("kill2", "manage_subagents", { action: "kill", conversation_ids: ["subagent:two"] });
  assert.equal(f.task("subagent:two").status, "stopped");
  assert.equal(f.activity().knownCount, 2);
  await f.tool("kill-all", "manage_subagents", { action: "kill_all" });
  assert.equal(f.task("subagent:three").status, "stopped");
  assert.equal(f.activity().knownCount, 1);
  assert.equal(f.proxy.directNativeOpenTools.size, 1);
  await f.result("prompt", { stopReason: "end_turn" });
  const count = f.pins().length;
  await f.update("tool_call_update", { toolCallId: "three", status: "completed" });
  assert.equal(f.pins().length, count);
  await f.update("tool_call_update", { toolCallId: "command", status: "completed" });
  assert.equal(f.proxy.directNativePinned, false);
  assert.equal(f.activity().knownCount, 0);
});

test("failed or cancelled background starts retire their own rows without pin leaks", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  await f.tool("daemon", "run_command", { IsDaemon: true }, "in_progress");
  await f.tool("timer", "schedule", {}, "in_progress");
  await f.tool("wf", "run_workflow", {}, "in_progress");
  await f.tool("sw", "swarm", { action: "add", name: "worker" }, "in_progress");
  assert.equal(f.proxy.directNativePinReasons.size, 4);
  for (const [id, taskId, status] of [
    ["daemon", "cmd:daemon", "failed"],
    ["timer", "schedule:timer", "cancelled"],
    ["wf", "workflow:wf", "failed"],
    ["sw", "swarm:worker", "failed"],
  ]) {
    await f.update("tool_call_update", { toolCallId: id, status });
    assert.equal(f.observedTask(taskId).status, status === "failed" ? "failed" : "stopped");
    if (id === "daemon") assert.equal(f.task(taskId), undefined);
    else assert.equal(f.task(taskId).status, status === "failed" ? "failed" : "stopped");
  }
  assert.equal(f.proxy.directNativePinReasons.size, 0);
  assert.equal(f.activity().knownCount, 0);
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.proxy.directNativePinned, false);
});

test("task membership is bounded with active rows first and exact counts beyond the wire cap", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  for (let i = 0; i < 70; i += 1) await f.tool(`sync-${i}`, "run_command", {});
  assert.equal(f.activity(), undefined, "foreground completions never publish task history");
  for (let i = 0; i < 70; i += 1) await f.tool(`done-${i}`, "run_command", {}, "in_progress");
  assert.equal(f.activity().knownCount, 70);
  assert.equal(f.activity().backgroundCount, 0);
  assert.deepEqual(f.activity().tasks, []);
  await f.result("prompt", { stopReason: "end_turn" });
  for (let i = 0; i < 70; i += 1) {
    await f.update("tool_call_update", { toolCallId: `done-${i}`, status: "completed" });
  }
  assert.equal(f.activity().tasks.length, 64);
  assert.equal(f.activity().tasks[0].taskId, "cmd:done-69");
  assert.equal(f.activity().tasks.at(-1).taskId, "cmd:done-6");
  await f.prompt();
  for (let i = 0; i < 70; i += 1) await f.tool(`live-${i}`, "run_command", {}, "in_progress");
  assert.equal(f.activity().knownCount, 70);
  assert.equal(f.activity().backgroundCount, 0);
  assert.equal(
    f.activity().tasks[0].taskId,
    "cmd:done-69",
    "foreground work cannot evict background history",
  );
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.activity().knownCount, 70);
  assert.equal(f.activity().tasks.length, 64);
  assert.ok(f.activity().tasks.every(({ status }) => status === "running"));
  for (let i = 0; i < 70; i += 1) {
    await f.update("tool_call_update", { toolCallId: `live-${i}`, status: "completed" });
  }
  assert.equal(f.activity().knownCount, 0);
  assert.equal(f.activity().tasks.length, 64);
  assert.equal(f.activity().tasks[0].taskId, "cmd:live-69");
  assert.equal(f.activity().tasks.at(-1).taskId, "cmd:live-6");
  assert.equal(f.proxy.directNativeTasks.size, 210);
  const count = f.pins().length;
  await f.update("tool_call_update", { toolCallId: "live-0", status: "completed" });
  assert.equal(f.pins().length, count, "old terminal rows are retained for delayed updates");
});

test("ordinary commands with a synchronous wait never enter background membership, only actual async results do", async (t) => {
  let now = FIXTURE_NOW;
  const f = await proxyFixture(t, { now: () => now });
  await f.open("default");
  await f.prompt();
  for (const code of [0, 127, 127]) {
    const id = `sync-${now}`;
    const rawInput = { CommandLine: "fixture", WaitMsBeforeAsync: 5000 };
    await f.tool(id, "run_command", rawInput, "in_progress");
    assert.equal(f.activity().knownCount, 1);
    assert.equal(f.activity().backgroundCount, 0);
    assert.deepEqual(f.activity().tasks, []);
    now += 1000;
    await f.update("tool_call_update", {
      toolCallId: id,
      status: "completed",
      content: textResult(
        `Created At: 2026-12-06T12:00:11Z\nCompleted At: 2026-12-06T12:00:12Z\nCommand exited with code ${code}.`,
      ),
    });
    assert.equal(f.activity().knownCount, 0);
    assert.deepEqual(f.activity().tasks, []);
    assert.equal(f.observedTask(`cmd:${id}`).outcome, `exit ${code}`);
  }
  await f.tool(
    "async",
    "run_command",
    { CommandLine: "fixture", WaitMsBeforeAsync: 5000 },
    "in_progress",
  );
  assert.equal(f.task("cmd:async"), undefined);
  now += 5001;
  await f.update("tool_call_update", {
    toolCallId: "async",
    status: "completed",
    content: textResult("Tool is running as a background task with Task ID: conv/task-async"),
  });
  assert.equal(f.task("cmd:async").status, "running");
  assert.equal(f.task("cmd:async").backgroundConfirmed, true);
  await f.result("prompt", { stopReason: "end_turn" });
  await f.update("tool_call_update", {
    toolCallId: "async",
    status: "failed",
    content: textResult("Command exited with code 1."),
  });
  assert.equal(f.task("cmd:async").status, "failed");
  assert.equal(f.task("cmd:async").outcome, "exit 1");
  assert.equal(f.task("cmd:async").endedAtMs, now);
  assert.equal(f.activity().knownCount, 0);
  assert.equal(f.proxy.directNativePinned, false);
});

test("a delayed terminal frame for a declared synchronous window is not async evidence", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  await f.tool(
    "late-sync",
    "run_command",
    { CommandLine: "fixture", WaitMsBeforeAsync: 5000 },
    "in_progress",
  );
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.proxy.directNativePinned, true);
  assert.equal(f.activity().backgroundCount, 0);
  assert.deepEqual(f.activity().tasks, []);
  await f.update("tool_call_update", {
    toolCallId: "late-sync",
    status: "completed",
    content: textResult(
      "Created At: 2026-12-06T12:00:11Z\nCompleted At: 2026-12-06T12:00:12Z\nCommand exited with code 127.",
    ),
  });
  assert.deepEqual(f.activity().tasks, []);
  assert.equal(f.proxy.directNativePinned, false);
});

test("overflow remains indeterminate even after every tracked worker is killed", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  await f.tool("many", "swarm", { action: "add", name: "worker", n: 1025 });
  assert.equal(f.activity().knownCount, null);
  assert.equal(f.activity().tasks.length, 64);
  assert.equal(f.proxy.directNativeSwarmWorkers.size, 1024);
  await f.tool("kill-all", "swarm", { action: "kill" });
  await f.tool("list", "manage_task", { action: "list" }, "completed", textResult("[]"));
  assert.deepEqual([...f.proxy.directNativePinReasons], ["overflow"]);
  assert.equal(f.activity().state, "active");
  assert.equal(f.activity().knownCount, null);
  assert.equal(f.proxy.directNativeSwarmWorkers.size, 0);
  assert.ok(f.activity().tasks.every(({ status }) => status === "stopped"));
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.proxy.directNativePinned, true);
});

test("successful persistent execution without a usable handle is fail-closed", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  await f.tool(undefined, "swarm", { action: "add" });
  assert.deepEqual([...f.proxy.directNativePinReasons], ["overflow"]);
  assert.equal(f.activity().knownCount, null);
  assert.deepEqual(f.activity().tasks, []);
  await f.tool("kill", "swarm", { action: "kill" });
  assert.equal(f.activity().state, "active");
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.proxy.directNativePinned, true);
});

test("late completion of a retained persistent task can settle during a queued prompt reservation", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  await f.tool("daemon", "run_command", { IsDaemon: true });
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.proxy.directNativeOpenTools.size, 0);
  assert.equal(f.activity().knownCount, null);
  let unblock;
  f.proxy.queue = new Promise((resolve) => {
    unblock = resolve;
  });
  const next = f.prompt();
  try {
    assert.equal(f.proxy.reservedTurns.has(f.sessionId), true);
    await f.update("tool_call_update", { toolCallId: "daemon", status: "cancelled" });
    assert.equal(f.task("cmd:daemon").status, "stopped");
    assert.equal(f.activity().knownCount, 0);
    assert.equal(f.proxy.directNativePinned, true);
    await f.client("cancel", "session/cancel", { sessionId: f.sessionId });
    assert.equal(f.proxy.reservedTurns.has(f.sessionId), false);
    assert.equal(f.proxy.directNativePinned, false);
  } finally {
    unblock();
    await next;
  }
});

test("Cowboy child pin clears cleanly once no running Cowboy child remains", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  f.proxy.subagents.children.set("child-1", { parent: f.sessionId, state: "running" });
  pinDirectNativeActivity(f.proxy, f.sessionId);
  assert.equal(f.proxy.directNativePinned, true);
  assert.equal(f.activity().state, "active");
  assert.equal(f.activity().knownCount, null);
  assert.deepEqual([...f.proxy.directNativePinReasons], ["cowboy_child"]);

  // Still pinned while the child is running.
  settleDirectNativeActivity(f.proxy, f.sessionId);
  assert.equal(f.proxy.directNativePinned, true);
  assert.equal(f.activity().state, "active");

  // Once the child settles to idle/completed, the pin releases cleanly.
  f.proxy.subagents.children.set("child-1", { parent: f.sessionId, state: "idle" });
  settleDirectNativeActivity(f.proxy, f.sessionId);
  assert.equal(f.proxy.directNativePinned, false);
  assert.equal(f.activity().state, "idle");
  assert.equal(f.activity().knownCount, 0);
  assert.deepEqual([...f.proxy.directNativePinReasons], []);
});

test("native timer titles, cancellation, and stable correlation", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  const id = "e24763d7-2265-4200-8718-09358612475e/task-247";
  await f.tool(
    "cancel",
    "schedule",
    { DurationSeconds: 45, Prompt: "Check quota" },
    "completed",
    textResult(
      "Wait cancelled (task 5fcf1b5f-0301-4c75-b034-23001db0f1a3/task-109 has already finished).",
    ),
  );
  assert.equal(f.task("schedule:cancel").title, "Timer 45s · Check quota");
  assert.equal(f.task("schedule:cancel").status, "stopped");
  assert.equal(f.proxy.directNativePinReasons.size, 0);
  await f.tool(
    "timer",
    "schedule",
    { DurationSeconds: "180", Prompt: "Check completion" },
    "in_progress",
  );
  await f.update("tool_call_update", {
    toolCallId: "timer",
    status: "completed",
    content: textResult(
      `Created At: 2026-12-06T17:06:44Z\nTool is running as a background task with task id: ${id}\nTask Description: Timer: 3m, Prompt: Check completion\nTask logs are available at: file:///tmp/log`,
    ),
  });
  assert.equal(f.task("schedule:timer").title, "Timer 3m · Check completion");
  assert.equal(
    f.proxy.directNativeTasks.values().find((e) => e.nativeTaskId === id).task.taskId,
    "schedule:timer",
  );
  await f.tool(
    "kill",
    "manage_task",
    { Action: "kill", TaskId: id },
    "failed",
    textResult(`cannot kill task "${id}": task is not running (status: DONE)`),
  );
  assert.equal(f.task("schedule:timer").status, "done");
  await f.tool(
    "cron",
    "schedule",
    { CronExpression: "*/5 * * * *", Prompt: "Check" },
    "completed",
    textResult(`Tool is running as a background task with task id: ${id}`),
  );
  assert.equal(f.task("schedule:cron").title, "Cron */5 * * * * · Check");
  await f.tool("kill2", "manage_task", { Action: "kill", TaskId: id });
  assert.equal(f.task("schedule:cron").status, "stopped");
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.proxy.directNativePinned, false);
});

test("complete native inventory reconciles known IDs only and respects registration races", async (t) => {
  const f = await proxyFixture(t);
  await f.open("default");
  await f.prompt();
  const live = "8e21d9de-97a4-40c1-918d-861ae36d7d93/task-223";
  for (const id of ["live", "absent"]) {
    await f.tool(
      id,
      "schedule",
      {},
      "completed",
      textResult(
        `Tool is running as a background task with task id: ${id === "live" ? live : "conv/task-224"}`,
      ),
    );
  }
  await f.tool("unknown", "schedule", {});
  for (const [i, output] of [
    "You have 2 background task(s) currently running:\n" + JSON.stringify([{ taskId: live }]),
    "You have 1 background task(s) currently running:\n[",
    "You have 1 background task(s) currently running:\n[{}]",
  ].entries()) {
    await f.tool(`bad-${i}`, "manage_task", { Action: "list" }, "completed", textResult(output));
    assert.equal(f.task("schedule:absent").status, "running");
  }
  await f.tool(
    "list",
    "manage_task",
    { Action: "list" },
    "completed",
    textResult(
      "Created At: 2026-12-06T16:18:53Z\nCompleted At: 2026-12-06T16:18:53Z\nYou have 1 background task(s) currently running:\n" +
        JSON.stringify([{ taskId: live }]),
    ),
  );
  assert.equal(f.task("schedule:absent").status, "done");
  assert.equal(f.task("schedule:live").status, "running");
  assert.equal(f.task("schedule:unknown").status, "running");
  await f.tool("starting", "schedule", {}, "in_progress");
  await f.tool("empty", "manage_task", { Action: "list" }, "in_progress");
  await f.tool("new", "schedule", {});
  await f.update("tool_call_update", { toolCallId: "starting", status: "completed" });
  await f.update("tool_call_update", {
    toolCallId: "empty",
    status: "completed",
    content: textResult(
      "Created At: 2026-12-06T17:43:55Z\nCompleted At: 2026-12-06T17:43:56Z\nNo background tasks are currently running.",
    ),
  });
  assert.equal(f.task("schedule:live").status, "done");
  assert.equal(f.task("schedule:unknown").status, "done");
  assert.equal(f.task("schedule:starting").status, "running");
  assert.equal(f.task("schedule:new").status, "running");
  await f.result("prompt", { stopReason: "end_turn" });
  assert.equal(f.proxy.directNativePinned, true);
});

test("direct-native sessions keep MCP tools eager under agy 1.5.26+", async () => {
  const { nativeSessionParams } = await import("./direct-native-runtime.mjs");
  const server = { name: "matrix", command: "/bin/matrix", args: [], env: [] };
  const bare = { cwd: "/w", mcpServers: [], _meta: { other: 1 } };
  nativeSessionParams(bare, [server], undefined, false);
  assert.deepEqual(bare._meta, { other: 1, antigravity: { forceAllToolsEager: true } });
  const projected = { cwd: "/w", _meta: { antigravity: { systemPrompt: { append: "A" } } } };
  nativeSessionParams(projected, [server], "P", false);
  assert.deepEqual(projected._meta, {
    antigravity: { systemPrompt: { append: "A\n\nP" }, forceAllToolsEager: true },
  });
});
