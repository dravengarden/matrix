import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { createServer } from "node:http";
import {
  existsSync,
  statSync,
  mkdtempSync,
  mkdirSync,
  readFileSync,
  readlinkSync,
  lstatSync,
  symlinkSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { PassThrough } from "node:stream";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  agyEnvironment,
  DELEGATION_PROFILE_FLAG,
  EXECUTOR_ROLE_PROMPT,
  runProxy,
} from "./launch.mjs";
import { memoryRelay, runMemoryMcp } from "./direct-native-memory-mcp.mjs";
import {
  nativeLocalMcpServers,
  prepareNativeExtensions,
  stageNativeGeminiConfig,
} from "./direct-native-runtime.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const { runtime } = JSON.parse(
  readFileSync(join(here, "../../../../plugins/antigravity/provider.json"), "utf8"),
);
const nativeArgs = runtime.arguments.map((arg) =>
  arg === "--cowboy-execution-mode=split-execution"
    ? runtime.environment.COWBOY_ANTIGRAVITY_COLOCATED_ARGUMENT
    : arg,
);

test("signed delegation profile preserves the colocated execution selection", () => {
  assert.deepEqual(runtime.delegation_profiles.executor_v1.arguments, [
    "acp",
    "--cowboy-execution-mode=split-execution",
    "--disable-telemetry",
    "--cowboy-delegation-profile=executor-v1",
  ]);
  assert.equal(
    runtime.environment.COWBOY_ANTIGRAVITY_COLOCATED_ARGUMENT,
    "--cowboy-execution-mode=direct-native",
  );
});

function fixture(t, { args = nativeArgs, descriptor, badHooks = false, setup = () => ({}) } = {}) {
  const root = realpathSync(mkdtempSync("/tmp/agy-native-"));
  const home = join(root, "home");
  const cwd = join(root, "worktree");
  const realHome = join(root, "owner's-home");
  for (const path of [home, cwd, realHome]) mkdirSync(path);
  const extraEnv = setup({ root, home, cwd, realHome });
  const agy = join(root, "agy");
  const marker = join(root, "started");
  writeFileSync(
    agy,
    `#!/bin/sh\n: > "${marker}"\nexec "${process.execPath}" "${join(here, "testdata/fake-native-agy.mjs")}" "$@"\n`,
    { mode: 0o700 },
  );
  const hooks = badHooks ? join(root, "bad-hooks.json") : join(here, "hooks.json");
  if (badHooks) writeFileSync(hooks, "{}");
  const input = new PassThrough();
  const output = new PassThrough();
  let connected = false;
  const run = runProxy({
    paths: {
      direct: true,
      archive: root,
      agy,
      hooks,
      settings: join(here, "settings.json"),
      hook: join(here, "hook.mjs"),
    },
    environment: {
      HOME: home,
      PATH: "/machine/native/bin:/usr/bin:/bin",
      TMPDIR: root,
      COWBOY_EXECUTION_DESCRIPTOR: descriptor,
      ...extraEnv,
    },
    cwd,
    realHome,
    args,
    input,
    output,
    connect: async () => {
      connected = true;
      throw new Error("native launch must not open an execution connection");
    },
  });
  const close = async () => {
    input.end();
    return await run;
  };
  t.after(async () => {
    await close();
    rmSync(root, { recursive: true, force: true });
  });
  const frames = [];
  const waiting = new Set();
  let buffered = "";
  output.on("data", (chunk) => {
    buffered += chunk;
    while (buffered.includes("\n")) {
      const newline = buffered.indexOf("\n");
      frames.push(JSON.parse(buffered.slice(0, newline)));
      buffered = buffered.slice(newline + 1);
      for (const wake of waiting) wake();
    }
  });
  function waitFor(predicate) {
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        waiting.delete(wake);
        reject(new Error("ACP response timeout"));
      }, 10000);
      const wake = () => {
        const found = frames.find(predicate);
        if (!found) return;
        clearTimeout(timer);
        waiting.delete(wake);
        resolve(found);
      };
      waiting.add(wake);
      wake();
    });
  }
  const send = (message) => input.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
  let next = 0;
  const call = (method, params) => {
    const id = ++next;
    send({ id, method, params });
    return waitFor((message) => message.id === id && !message.method);
  };
  return {
    root,
    realHome,
    home,
    cwd,
    marker,
    close,
    call,
    waitFor,
    send,
    frames,
    connected: () => connected,
  };
}

test("direct-native launch defaults to bypass and permits live mode changes without a facade", async (t) => {
  const f = fixture(t);
  const initialized = await f.call("initialize", { protocolVersion: 1 });
  assert.equal(existsSync(f.marker), true);
  assert.equal(initialized.result.cwd, f.cwd);
  assert.equal(initialized.result.home, f.home);
  assert.match(initialized.result.path, /:\/machine\/native\/bin:/);
  assert.equal(initialized.result.profile, "direct-native");
  assert.equal(initialized.result.descriptor, null);
  assert.equal(initialized.result.mode, "plan");
  assert.ok(!initialized.result.args.includes("--dangerously-skip-permissions"));
  const settings = JSON.parse(
    readFileSync(join(f.home, ".gemini/antigravity-cli/settings.json"), "utf8"),
  );
  assert.equal(settings.allowNonWorkspaceAccess, true);
  assert.ok(!settings.permissions.deny.includes("command(*)"));
  assert.ok(!settings.permissions.deny.includes("write_file(*)"));
  assert.ok(!settings.permissions.deny.includes("read_url(*)"));
  assert.ok(!settings.permissions.deny.includes("download_url(*)"));
  assert.ok(settings.permissions.deny.includes("execute_url(*)"));

  const wrong = await f.call("session/new", { cwd: f.home, mcpServers: [] });
  assert.match(wrong.error.message, /cwd differs from the bound worktree/);
  const opened = await f.call("session/new", { cwd: f.cwd, mcpServers: [] });
  assert.equal(opened.result.seen.cwd, f.cwd);
  assert.deepEqual(opened.result.seen.mcpServers, []);
  assert.equal(opened.result.seen._meta?.antigravity?.systemPrompt, undefined);
  assert.equal(opened.result.initialPolicy, "plan_mode_refused");
  assert.equal(opened.result.modes.currentModeId, "bypassPermissions");
  const sessionId = opened.result.sessionId;
  const loaded = await f.call("session/load", { sessionId, cwd: f.cwd, mcpServers: [] });
  assert.equal(loaded.result.sessionId, sessionId);
  assert.equal(loaded.result.initialPolicy, "plan_mode_refused");
  assert.equal(loaded.result.modes.currentModeId, "bypassPermissions");

  const prompt = () =>
    f.call("session/prompt", { sessionId, prompt: [{ type: "text", text: "fixture" }] });
  const nativeFile = join(f.cwd, "native.txt");
  assert.equal((await prompt()).result.stopReason, "end_turn");
  assert.equal(readFileSync(nativeFile, "utf8"), "native fixture\n");
  assert.equal(
    f.frames.some((frame) => frame.method === "session/request_permission"),
    false,
  );
  assert.equal(
    f.frames.some((frame) => frame.method === "_cowboy/direct_native_activity"),
    false,
  );

  const selected = await f.call("session/set_mode", { sessionId, modeId: "accept-edits" });
  assert.deepEqual(selected.result, {});
  rmSync(nativeFile);
  const explicit = prompt();
  const permission = await f.waitFor((frame) => frame.method === "session/request_permission");
  assert.equal(existsSync(nativeFile), false);
  assert.equal(permission.params.toolCall.name, "write_file");
  assert.deepEqual(
    permission.params.options.map((option) => option.optionId),
    ["once", "always", "reject"],
  );
  assert.deepEqual(permission.params.toolCall.rawInput, {
    path: "native.txt",
    content: "native fixture\n",
  });
  f.send({ id: permission.id, result: { outcome: { outcome: "selected", optionId: "always" } } });
  assert.equal((await explicit).result.stopReason, "end_turn");
  assert.equal(readFileSync(nativeFile, "utf8"), "native fixture\n");

  const plan = await f.call("session/set_config_option", {
    sessionId,
    configId: "mode",
    value: "plan",
  });
  assert.equal(plan.result.configOptions.find(({ id }) => id === "mode").currentValue, "plan");
  const resumed = await f.call("session/resume", { sessionId, cwd: f.cwd, mcpServers: [] });
  assert.equal(resumed.result.modes.currentModeId, "plan");
  const bypass = await f.call("session/set_config_option", {
    sessionId,
    configId: "mode",
    value: "bypassPermissions",
  });
  assert.equal(
    bypass.result.configOptions.find(({ id }) => id === "mode").currentValue,
    "bypassPermissions",
  );
  assert.equal((await prompt()).result.stopReason, "end_turn");
  assert.equal(f.frames.filter((frame) => frame.method === "session/request_permission").length, 1);
  assert.equal(f.connected(), false);
  assert.deepEqual((await f.call("session/close", { sessionId })).result, {});
  assert.deepEqual(
    f.frames
      .filter((frame) => frame.method === "_cowboy/direct_native_activity")
      .map((frame) => frame.params),
    [{ sessionId, state: "idle" }],
  );
  assert.equal(await f.close(), 0);
});

function skill(root, relative, name, description) {
  const dir = join(root, relative, name);
  mkdirSync(dir, { recursive: true });
  writeFileSync(
    join(dir, "SKILL.md"),
    `---\nname: ${name}\ndescription: ${description}\n---\nFixture.\n`,
  );
}

async function memoryFixture(t) {
  const requests = [];
  let reportObservation;
  const observation = new Promise((resolve) => {
    reportObservation = resolve;
  });
  const token = "native-fixture-token-not-a-real-credential";
  const server = createServer(async (req, res) => {
    let body = "";
    for await (const chunk of req) body += chunk;
    const message = JSON.parse(body);
    requests.push({ path: req.url, auth: req.headers.authorization, message });
    if (req.headers.authorization !== `Bearer ${token}`) {
      res.writeHead(401).end();
      return;
    }
    res.setHeader("Content-Type", "application/json");
    if (req.url === "/v1/context") {
      res.end(JSON.stringify({ text: "Fixture memory recalled." }));
    } else if (req.url === "/v1/observe") {
      res.end(JSON.stringify({ events: ["fixture"] }));
      reportObservation(message);
    } else if (req.url === "/mcp") {
      if (message.method === "notifications/initialized") {
        res.writeHead(202).end();
        return;
      }
      const result =
        message.method === "initialize"
          ? {
              protocolVersion: "2025-11-25",
              capabilities: { tools: {} },
              serverInfo: { name: "zion", version: "fixture" },
            }
          : message.method === "tools/list"
            ? {
                tools: ["memory_search", "memory_forget"].map((name) => ({
                  name,
                  inputSchema: { type: "object" },
                })),
              }
            : { content: [{ type: "text", text: "Fixture MCP result" }] };
      res.end(JSON.stringify({ jsonrpc: "2.0", id: message.id, result }));
    } else {
      res.writeHead(404).end();
    }
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  return { token, endpoint: `http://127.0.0.1:${server.address().port}`, requests, observation };
}

async function runBridge(server, messages) {
  const register = fileURLToPath(
    new URL("../../../../tools/register-memory-client.mjs", import.meta.url),
  );
  const child = spawn(server.command, ["--import", register, ...server.args], {
    env: Object.fromEntries(server.env.map(({ name, value }) => [name, value])),
    stdio: ["pipe", "pipe", "pipe"],
  });
  let stdout = "";
  let stderr = "";
  child.stdout.on("data", (data) => {
    stdout += data;
  });
  child.stderr.on("data", (data) => {
    stderr += data;
  });
  child.stdin.end(
    messages.map((message) => JSON.stringify({ jsonrpc: "2.0", ...message })).join("\n") + "\n",
  );
  const [code] = await once(child, "close");
  assert.equal(code, 0, stderr);
  return stdout.trim().split("\n").map(JSON.parse);
}

test("native launch attaches Cowboy, direct Zion recall/observe and stdio MCP, and the owner's context and skills", async (t) => {
  const memory = await memoryFixture(t);
  let extensionsPath;
  const f = fixture(t, {
    setup({ root, cwd, realHome }) {
      extensionsPath = join(root, "sess-memory.json");
      writeFileSync(
        extensionsPath,
        JSON.stringify({
          schema: 1,
          calls: {
            profiles: [{ guidance: "Call {{peer}} with {{peer_command}}. Fixture call guidance." }],
          },
          memory: {
            plugin: { id: "zion" },
            protocol: "zion_http_v1",
            enable_recall: true,
            observe: true,
            enable_tools: true,
            tools: ["memory_search"],
            mcp_path: "/mcp",
            relay: { endpoint: memory.endpoint, token: memory.token },
          },
        }),
        { mode: 0o600 },
      );
      mkdirSync(join(realHome, ".gemini/config/agents"), { recursive: true });
      writeFileSync(join(realHome, "AGENTS.md"), "Fixture owner host guidance.");
      skill(realHome, ".agents/skills", "shared", "Owner duplicate.");
      skill(realHome, ".codex/skills", "user-codex", "Codex skill.");
      skill(realHome, ".claude/skills", "user-claude", "Claude skill.");
      skill(cwd, ".agents/skills", "shared", "Worktree skill wins.");
      skill(cwd, ".codex/skills", "repo-codex", "Worktree Codex skill.");
      skill(cwd, ".claude/skills", "repo-claude", "Worktree Claude skill.");
      writeFileSync(
        join(realHome, ".claude.json"),
        JSON.stringify({
          mcpServers: {
            docs: { command: "top-level-docs" },
            global: { command: "global-server", args: ["serve"] },
            disabled: { command: "ignored", disabled: true },
            remote: { type: "http", url: "https://example.org" },
            bad: { type: "sse", command: "ignored" },
            "invalid,name": { command: "ignored" },
            cowboy: { command: "not-cowboy" },
            matrix: { command: "not-matrix" },
          },
          projects: {
            [cwd]: {
              mcpServers: {
                docs: {
                  type: "stdio",
                  command: "project-docs",
                  args: ["serve"],
                  env: { FIXTURE: "docs" },
                },
                extra: { command: "extra-server" },
              },
            },
          },
        }),
      );
      return {
        COWBOY_CALL_CONTEXT: join(root, "call-context.json"),
        COWBOY_MCP_COMMAND: "/fixture/bin/cowboy",
        COWBOY_SESSION_EXTENSIONS: extensionsPath,
        ANTHROPIC_API_KEY: "not-forwarded",
      };
    },
  });
  const initialized = await f.call("initialize", { protocolVersion: 1 });
  assert.equal(initialized.result.extensions, null);
  assert.equal(
    readlinkSync(join(f.home, ".gemini/config/agents")),
    join(f.realHome, ".gemini/config/agents"),
  );
  assert.equal(initialized.result.localHook, "force_ask");
  assert.deepEqual(
    new Set(initialized.result.servers.split(",")),
    new Set(["matrix", "zion", "docs", "global", "extra"]),
  );
  const opened = await f.call("session/new", {
    cwd: f.cwd,
    mcpServers: [
      { name: "cowboy", command: "not-cowboy", args: [], env: [] },
      { name: "docs", command: "caller-docs", args: [], env: [] },
      { name: "caller", command: "caller-server", args: [], env: [] },
    ],
    _meta: { fixture: true, antigravity: { systemPrompt: { append: "Caller context." } } },
  });
  const sessionId = opened.result.sessionId;
  const seen = opened.result.seen;
  const servers = Object.fromEntries(seen.mcpServers.map((server) => [server.name, server]));
  assert.equal(seen.mcpServers.length, 6);
  assert.equal(servers.matrix.command, "/fixture/bin/cowboy");
  assert.deepEqual(servers.matrix.args, ["mcp"]);
  assert.deepEqual(servers.matrix.env, [
    { name: "COWBOY_CALL_CONTEXT", value: join(f.root, "call-context.json") },
    { name: "COWBOY_SESSION_EXTENSIONS", value: extensionsPath },
  ]);
  assert.deepEqual(servers.docs, {
    name: "docs",
    command: "project-docs",
    args: ["serve"],
    env: [{ name: "FIXTURE", value: "docs" }],
  });
  assert.equal(servers.global.command, "global-server");
  assert.equal(servers.extra.command, "extra-server");
  assert.equal(servers.caller.command, "caller-server");
  assert.equal(servers.zion.command, process.execPath);
  assert.ok(servers.zion.args.at(-1).endsWith("/direct-native-memory-mcp.mjs"));
  assert.deepEqual(servers.zion.env, [
    { name: "COWBOY_SESSION_EXTENSIONS", value: extensionsPath },
  ]);
  assert.ok(!JSON.stringify(seen).includes(memory.token));
  const projection = seen._meta.antigravity.systemPrompt.append;
  assert.equal(seen._meta.fixture, true);
  for (const text of [
    "Caller context.",
    "Fixture owner host guidance.",
    "<skills>",
    "Worktree skill wins.",
    "repo-codex",
    "repo-claude",
    "user-codex",
    "user-claude",
    "<matrix_extensions>",
    "Call Codex with codex.",
    "with read_file",
  ])
    assert.ok(projection.includes(text), text);
  assert.doesNotMatch(projection, /Owner duplicate|mcp_cowboy_ReadFile|built-in file, command/);
  const commands = await f.waitFor(
    (frame) => frame.params?.update?.sessionUpdate === "available_commands_update",
  );
  assert.deepEqual(
    new Set(commands.params.update.availableCommands.map(({ name }) => name)),
    new Set(["shared", "repo-codex", "repo-claude", "user-codex", "user-claude"]),
  );

  const prompt = await f.call("session/prompt", {
    sessionId,
    prompt: [{ type: "text", text: "Recall fixture" }],
  });
  assert.equal(prompt.result.stopReason, "end_turn");
  const received = await f.waitFor((frame) => frame.params?.update?._meta?.receivedPrompt);
  assert.match(
    received.params.update._meta.receivedPrompt[0].text,
    /<matrix_memory_context>\s*Fixture memory recalled\./,
  );
  assert.equal(statSync(join(f.home, ".cache/cowboy-memory/sess-memory")).mode & 0o777, 0o700);
  for (
    let attempt = 0;
    attempt < 100 && !memory.requests.some(({ path }) => path === "/v1/observe");
    attempt++
  ) {
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  const observed = memory.requests.find(({ path }) => path === "/v1/observe");
  assert.ok(observed, "memory observation reached the relay");
  assert.ok(
    observed.message.payload.events.some(
      ({ role, text }) => role === "user" && text.includes("Recall fixture"),
    ),
  );
  assert.ok(
    observed.message.payload.events.some(
      ({ role, text }) => role === "assistant" && text.includes("Fixture response."),
    ),
  );

  await f.call("session/prompt", { sessionId, prompt: [{ type: "text", text: "/shared do it" }] });
  const expanded = f.frames.filter((frame) => frame.params?.update?._meta?.receivedPrompt).at(-1);
  assert.match(
    expanded.params.update._meta.receivedPrompt[0].text,
    /first read .*SKILL\.md with read_file/,
  );
  assert.match(expanded.params.update._meta.receivedPrompt[0].text, /Request: do it/);

  const active = join(f.root, "active-plugin");
  symlinkSync(here, active, "dir");
  const bridge = {
    ...servers.zion,
    args: [...servers.zion.args.slice(0, -1), join(active, "direct-native-memory-mcp.mjs")],
  };
  const replies = await runBridge(bridge, [
    { id: 1, method: "initialize", params: { protocolVersion: "2025-11-25" } },
    { method: "notifications/initialized" },
    { id: 2, method: "tools/list" },
    {
      id: 3,
      method: "tools/call",
      params: { name: "memory_search", arguments: { query: "fixture" } },
    },
    { id: 4, method: "tools/call", params: { name: "memory_forget", arguments: {} } },
  ]);
  assert.deepEqual(
    replies.map(({ id }) => id),
    [1, 2, 3, 4],
  );
  assert.equal(replies[0].result.serverInfo.name, "zion");
  assert.deepEqual(
    replies[1].result.tools.map(({ name }) => name),
    ["memory_search"],
  );
  assert.equal(replies[2].result.content[0].text, "Fixture MCP result");
  assert.equal(replies[3].error.code, -32601);
  assert.deepEqual(
    memory.requests.filter(({ path }) => path === "/mcp").map(({ message }) => message.method),
    ["initialize", "notifications/initialized", "tools/list", "tools/call"],
  );
  assert.ok(memory.requests.every(({ auth }) => auth === `Bearer ${memory.token}`));
  assert.equal(await f.close(), 0);
});

test("native executor skips ambient MCP and recall but retains bindings, Zion tools, observation, and host guidance", {
  timeout: 60_000,
}, async (t) => {
  const memory = await memoryFixture(t);
  let extensionsPath;
  let command;
  const bindingPath = "/fixture/bindings/docs.json";
  const f = fixture(t, {
    args: [...nativeArgs, DELEGATION_PROFILE_FLAG],
    setup({ root, cwd, realHome }) {
      for (const [name, path] of [
        ["ambient_claude", join(realHome, ".claude.json")],
        ["ambient_gemini", join(realHome, ".gemini/config/mcp_config.json")],
        ["ambient_cli", join(realHome, ".gemini/antigravity-cli/mcp_config.json")],
        ["ambient_repo", join(cwd, ".mcp.json")],
      ]) {
        mkdirSync(dirname(path), { recursive: true });
        writeFileSync(path, JSON.stringify({ mcpServers: { [name]: { command: "unused" } } }));
      }
      writeFileSync(join(realHome, "AGENTS.md"), "Fixture host AGENTS instructions.");
      writeFileSync(join(realHome, ".gemini/GEMINI.md"), "Distinct host Gemini instructions.");
      skill(realHome, ".codex/skills", "owner-skill", "Owner skill.");
      skill(cwd, ".agents/skills", "repo-skill", "Repository skill.");

      command = join(root, "cowboy");
      const capabilities = {
        schema: 1,
        descriptor_schema: 1,
        relay_schema: 1,
        grant_mcp: true,
        transport: "stdio_tool_only_v1",
      };
      writeFileSync(
        command,
        `#!/bin/sh\n[ "$*" = "mcp --binding-capabilities" ] || exit 1\nprintf '%s\\n' '${JSON.stringify(capabilities)}'\n`,
        { mode: 0o700 },
      );
      extensionsPath = join(root, "sess-executor.json");
      writeFileSync(
        extensionsPath,
        JSON.stringify({
          schema: 1,
          calls: { profiles: [{ guidance: "Fixture interactive call guidance." }] },
          mcp: {
            schema: 1,
            command,
            bindings: [{ name: "docs", descriptor: bindingPath }],
          },
          memory: {
            plugin: { id: "zion" },
            protocol: "zion_http_v1",
            enable_recall: true,
            observe: true,
            enable_tools: true,
            tools: ["memory_search"],
            mcp_path: "/mcp",
            relay: { endpoint: memory.endpoint, token: memory.token },
          },
        }),
        { mode: 0o600 },
      );
      return {
        COWBOY_CALL_CONTEXT: join(root, "call-context.json"),
        COWBOY_SESSION_EXTENSIONS: extensionsPath,
      };
    },
  });
  const initialized = await f.call("initialize", { protocolVersion: 1 });
  assert.equal(initialized.error, undefined);
  assert.equal(f.connected(), false);
  assert.equal(initialized.result.args.includes(DELEGATION_PROFILE_FLAG), false);
  const opened = await f.call("session/new", { cwd: f.cwd, mcpServers: [] });
  assert.equal(opened.error, undefined);
  const seen = opened.result.seen;
  const servers = Object.fromEntries(seen.mcpServers.map((server) => [server.name, server]));
  const expected = new Set(["cowboy_binding_docs", "matrix", "zion"]);
  assert.deepEqual(new Set(initialized.result.servers.split(",")), expected);
  assert.deepEqual(new Set(Object.keys(servers)), expected);
  assert.deepEqual(servers.cowboy_binding_docs, {
    name: "cowboy_binding_docs",
    command,
    args: ["mcp", "--binding", bindingPath],
    env: [],
  });
  assert.equal(servers.matrix.command, command);
  assert.deepEqual(servers.matrix.args, ["mcp"]);
  assert.equal(servers.zion.command, process.execPath);
  assert.ok(servers.zion.args.at(-1).endsWith("/direct-native-memory-mcp.mjs"));
  assert.deepEqual(servers.zion.env, [
    { name: "COWBOY_SESSION_EXTENSIONS", value: extensionsPath },
  ]);
  assert.ok(!JSON.stringify(seen).includes(memory.token));
  const projection = seen._meta.antigravity.systemPrompt.append;
  for (const text of [
    "<host_agents>",
    "Fixture host AGENTS instructions.",
    "<host_gemini>",
    "Distinct host Gemini instructions.",
    "<skills>",
    "owner-skill: Owner skill.",
    "repo-skill: Repository skill.",
    "<matrix_extensions>",
    "mcp_matrix_<tool>",
    EXECUTOR_ROLE_PROMPT,
  ]) {
    assert.ok(projection.includes(text), text);
  }
  assert.doesNotMatch(projection, /Fixture interactive call guidance/);
  const sessionId = opened.result.sessionId;
  const prompt = [{ type: "text", text: "Execute fixture" }];
  assert.equal(
    (await f.call("session/prompt", { sessionId, prompt })).result.stopReason,
    "end_turn",
  );
  const received = await f.waitFor((frame) => frame.params?.update?._meta?.receivedPrompt);
  assert.deepEqual(received.params.update._meta.receivedPrompt, prompt);
  const observed = await memory.observation;
  assert.ok(
    observed.payload.events.some(({ role, text }) => role === "user" && text === prompt[0].text),
  );
  assert.ok(
    observed.payload.events.some(
      ({ role, text }) => role === "assistant" && text.includes("Fixture response."),
    ),
  );
  assert.equal(
    memory.requests.some(({ path }) => path === "/v1/context"),
    false,
  );

  const replies = await runBridge(servers.zion, [
    { id: 1, method: "initialize", params: { protocolVersion: "2025-11-25" } },
    { method: "notifications/initialized" },
    { id: 2, method: "tools/list" },
  ]);
  assert.deepEqual(
    replies[1].result.tools.map(({ name }) => name),
    ["memory_search"],
  );
  assert.equal(await f.close(), 0);
});

test("native executor always has its role guidance, even without control plane or observation", async (t) => {
  const f = fixture(t, { args: [...nativeArgs, DELEGATION_PROFILE_FLAG] });
  const initialized = await f.call("initialize", { protocolVersion: 1 });
  assert.equal(initialized.error, undefined);
  const opened = await f.call("session/new", { cwd: f.cwd, mcpServers: [] });
  const guidance = `<matrix_extensions>\n${EXECUTOR_ROLE_PROMPT}\n</matrix_extensions>`;
  assert.equal(opened.result.seen._meta.antigravity.systemPrompt.append, guidance);
  assert.deepEqual(opened.result.seen.mcpServers, []);
  assert.equal(await f.close(), 0);

  // Recall-only configuration must not start a local memory client, but
  // configured explicit memory tools are independent of that client.
  const extensionsPath = join(f.root, "sess-recall-only.json");
  writeFileSync(
    extensionsPath,
    JSON.stringify({
      schema: 1,
      memory: {
        plugin: { id: "zion" },
        protocol: "zion_http_v1",
        enable_recall: true,
        observe: false,
        enable_tools: true,
        tools: ["memory_search"],
        relay: { endpoint: "http://127.0.0.1:1234", token: "fixture" },
      },
    }),
    { mode: 0o600 },
  );
  const result = await prepareNativeExtensions({
    cwd: f.cwd,
    home: f.home,
    realHome: f.realHome,
    environment: { COWBOY_SESSION_EXTENSIONS: extensionsPath },
    delegationProfile: "executor-v1",
  });
  // If a regression opened the client, still close it before cleanup.
  await result.memory?.close();
  assert.equal(result.memory, null);
  assert.equal(result.guidance, guidance);
  assert.equal(result.controlPlane, undefined);
  assert.deepEqual(
    result.servers.map(({ name }) => name),
    ["zion"],
  );
});

test("direct-native dev environment admits only named variables and uses existing real-home fallbacks", (t) => {
  const root = realpathSync(mkdtempSync("/tmp/agy-dev-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const home = join(root, "account");
  const realHome = join(root, "owner's-home");
  for (const rel of [
    ".cargo",
    ".rustup",
    ".config/gh",
    ".ssh",
    "go/pkg/mod",
    ".npm",
    ".local/state/cowboy-auth",
    ".docker",
    ".config/gcloud",
  ])
    mkdirSync(join(realHome, rel), { recursive: true });
  mkdirSync(home);
  writeFileSync(join(realHome, ".gitconfig"), "[user]\n");
  writeFileSync(join(realHome, ".ssh/config"), "Host fixture\n");
  const names =
    "TERM COLORTERM EDITOR VISUAL PAGER SSH_AUTH_SOCK SSL_CERT_FILE NIX_SSL_CERT_FILE CURL_CA_BUNDLE NODE_EXTRA_CA_CERTS XDG_CONFIG_HOME XDG_CACHE_HOME XDG_DATA_HOME XDG_STATE_HOME GOPATH GOMODCACHE NPM_CONFIG_CACHE PNPM_HOME UV_CACHE_DIR PIP_CACHE_DIR GIT_AUTHOR_NAME GIT_AUTHOR_EMAIL GIT_COMMITTER_NAME GIT_COMMITTER_EMAIL HTTP_PROXY HTTPS_PROXY NO_PROXY http_proxy https_proxy no_proxy NIX_CONF_DIR LOCALE_ARCHIVE TZDIR INFOPATH MANPATH TERMINFO_DIRS GOPROXY GOPRIVATE NPM_CONFIG_REGISTRY VASCO_WORKTREE_ROOT VASCO_SESSION_WORKTREE_ROOT SCCACHE_DIR SCCACHE_CACHE_SIZE VITEST_MAX_WORKERS VITEST_MAX_FORKS VITEST_MAX_THREADS COWBOY_AUTH_STATE_DIR DOCKER_CONFIG CLOUDSDK_CONFIG WRANGLER_HOME".split(
      " ",
    );
  const environment = {
    HOME: home,
    PATH: "/fixture/bin",
    ...Object.fromEntries(names.map((name) => [name, `fixture-${name}`])),
    COWBOY_EXECUTION_DESCRIPTOR: "/not-forwarded",
    COLUMBUS_WORKTREE_ROOT: "/retired-worktrees",
    LASSO_WORKTREE_ROOT: "/retired-worktrees",
    LASSO_SESSION_WORKTREE_ROOT: "/retired-sessions",
    LATTICE_WORKTREE_ROOT: "/retired-worktrees",
    LATTICE_SESSION_WORKTREE_ROOT: "/retired-sessions",
    ANTHROPIC_API_KEY: "not-forwarded",
    OPENAI_API_KEY: "not-forwarded",
    GEMINI_API_KEY: "not-forwarded",
    COWBOY_SESSION_EXTENSIONS: "/not-forwarded",
  };
  const reserved = [
    "HOME",
    "PATH",
    "COWBOY_CALL_CONTEXT",
    "COWBOY_SESSION_EXTENSIONS",
    "COWBOY_HOOK_PROFILE",
    "COWBOY_HOOK_EXECUTOR",
    "COWBOY_DIRECT_NATIVE_MODE_FILE",
    "COWBOY_DIRECT_NATIVE_MCP_SERVERS",
    "COWBOY_EXECUTION_DESCRIPTOR",
    "COWBOY_LAUNCH_GATE",
    "COWBOY_ANTIGRAVITY_COLOCATED_ARGUMENT",
    "AGY_CLI_DISABLE_AUTO_UPDATE",
    "DBUS_SESSION_BUS_ADDRESS",
  ];
  environment.COWBOY_MACHINE_EXECUTION_ENV = JSON.stringify({
    ...Object.fromEntries(reserved.map((name) => [name, "blocked"])),
    TERM: "blocked",
    CUSTOM_BUILD_VARIABLE: "configured",
    "BAD-NAME": "blocked",
  });
  const env = agyEnvironment(environment, root, { native: true, direct: true, realHome });
  assert.equal(env.CUSTOM_BUILD_VARIABLE, "configured");
  assert.equal(env["BAD-NAME"], undefined);
  for (const retired of [
    "COLUMBUS_WORKTREE_ROOT",
    "LASSO_WORKTREE_ROOT",
    "LASSO_SESSION_WORKTREE_ROOT",
    "LATTICE_WORKTREE_ROOT",
    "LATTICE_SESSION_WORKTREE_ROOT",
  ]) {
    assert.equal(env[retired], undefined);
  }
  assert.equal(env.VASCO_WORKTREE_ROOT, "fixture-VASCO_WORKTREE_ROOT");
  assert.equal(env.VASCO_SESSION_WORKTREE_ROOT, "fixture-VASCO_SESSION_WORKTREE_ROOT");
  for (const name of reserved) assert.notEqual(env[name], "blocked");
  for (const raw of ["{bad", "[]", "null", '{"CUSTOM_BUILD_VARIABLE":"configured","BAD":1}']) {
    assert.equal(
      agyEnvironment({ ...environment, COWBOY_MACHINE_EXECUTION_ENV: raw }, root, {
        native: true,
        direct: true,
        realHome,
      }).CUSTOM_BUILD_VARIABLE,
      undefined,
    );
  }
  const fallback = agyEnvironment({ HOME: home }, root, { native: true, direct: true, realHome });
  for (const [name, path] of Object.entries({
    GOPATH: "go",
    GOMODCACHE: "go/pkg/mod",
    NPM_CONFIG_CACHE: ".npm",
    COWBOY_AUTH_STATE_DIR: ".local/state/cowboy-auth",
    DOCKER_CONFIG: ".docker",
    CLOUDSDK_CONFIG: ".config/gcloud",
  }))
    assert.equal(fallback[name], join(realHome, path), name);
  for (const name of names) assert.equal(env[name], environment[name], name);
  for (const [name, relative] of Object.entries({
    GIT_CONFIG_GLOBAL: ".gitconfig",
    CARGO_HOME: ".cargo",
    RUSTUP_HOME: ".rustup",
    GH_CONFIG_DIR: ".config/gh",
  })) {
    assert.equal(env[name], join(realHome, relative), name);
    environment[name] = `explicit-${name}`;
  }
  assert.equal(
    env.GIT_SSH_COMMAND,
    `ssh -F '${join(realHome, ".ssh/config").replaceAll("'", "'\\''")}'`,
  );
  environment.GIT_SSH_COMMAND = "explicit-ssh";
  const explicit = agyEnvironment(environment, root, { native: true, direct: true, realHome });
  for (const name of [
    "GIT_CONFIG_GLOBAL",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "GH_CONFIG_DIR",
    "GIT_SSH_COMMAND",
  ])
    assert.equal(explicit[name], environment[name]);
  assert.equal(env.HOME, home);
  assert.equal(env.DBUS_SESSION_BUS_ADDRESS, "unix:path=/nonexistent");
  assert.equal(env.AGY_CLI_DISABLE_AUTO_UPDATE, "true");
  for (const name of [
    "COWBOY_EXECUTION_DESCRIPTOR",
    "COWBOY_SESSION_EXTENSIONS",
    "ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
    "GEMINI_API_KEY",
  ])
    assert.equal(env[name], undefined);
  const split = agyEnvironment(environment, root, { direct: true, realHome });
  for (const name of [
    ...names,
    "GIT_CONFIG_GLOBAL",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "GH_CONFIG_DIR",
    "GIT_SSH_COMMAND",
  ])
    assert.equal(split[name], undefined);
});

test("native config stages customization links while preserving session files", (t) => {
  const root = realpathSync(mkdtempSync("/tmp/agy-config-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const home = join(root, "home");
  const realHome = join(root, "owner");
  const source = join(realHome, ".gemini/config");
  const target = join(home, ".gemini/config");
  mkdirSync(join(source, "agents"), { recursive: true });
  mkdirSync(join(source, "rules"));
  symlinkSync(join(source, "agents"), join(source, "plugins"), "dir");
  stageNativeGeminiConfig(home, realHome);
  for (const name of ["agents", "rules", "plugins"])
    assert.equal(readlinkSync(join(target, name)), join(source, name));
  for (const name of ["settings.json", "hooks.json", "mcp_config.json"])
    writeFileSync(join(target, name), name);
  rmSync(join(target, "agents"));
  symlinkSync(join(root, "old"), join(target, "agents"), "dir");
  rmSync(join(target, "rules"));
  mkdirSync(join(target, "rules"));
  writeFileSync(join(target, "rules/local.md"), "local");
  rmSync(join(source, "plugins"));
  stageNativeGeminiConfig(home, realHome);
  assert.equal(readlinkSync(join(target, "agents")), join(source, "agents"));
  assert.equal(lstatSync(join(target, "plugins"), { throwIfNoEntry: false }), undefined);
  assert.equal(readFileSync(join(target, "rules/local.md"), "utf8"), "local");
  for (const name of ["settings.json", "hooks.json", "mcp_config.json"])
    assert.equal(readFileSync(join(target, name), "utf8"), name);
});

test("missing or malformed owner MCP config is best-effort and discovers gemini and repo MCP configs", async (t) => {
  const root = realpathSync(mkdtempSync("/tmp/agy-mcp-"));
  const repo = join(root, "repo");
  mkdirSync(join(root, ".gemini", "config"), { recursive: true });
  mkdirSync(join(root, ".gemini", "antigravity-cli"), { recursive: true });
  mkdirSync(repo, { recursive: true });
  t.after(() => rmSync(root, { recursive: true, force: true }));
  assert.deepEqual(await nativeLocalMcpServers(root, repo), []);
  writeFileSync(join(root, ".claude.json"), "{invalid");
  assert.deepEqual(await nativeLocalMcpServers(root, repo), []);
  writeFileSync(
    join(root, ".gemini", "config", "mcp_config.json"),
    JSON.stringify({ mcpServers: { docs: { command: "docs-mcp", args: ["--global"] } } }),
  );
  writeFileSync(
    join(repo, ".mcp.json"),
    JSON.stringify({
      mcpServers: {
        docs: { command: "docs-mcp", args: ["--repo"] },
        lint: { command: "lint-mcp" },
      },
    }),
  );
  // The repository's own file starts nothing until the owner approves it.
  const docs = { name: "docs", command: "docs-mcp", args: ["--global"], env: [] };
  assert.deepEqual(await nativeLocalMcpServers(root, repo), [docs]);
  const project = join(repo, ".mcp.json");
  const digest = createHash("sha256").update(readFileSync(project)).digest("hex");
  writeFileSync(
    join(root, ".claude.json"),
    JSON.stringify({ matrixApprovedMcpConfigs: { [project]: "sha256:" + digest } }),
  );
  const discovered = await nativeLocalMcpServers(root, repo);
  assert.deepEqual(discovered, [
    { name: "docs", command: "docs-mcp", args: ["--repo"], env: [] },
    { name: "lint", command: "lint-mcp", args: [], env: [] },
  ]);
  writeFileSync(project, readFileSync(project, "utf8") + " ");
  assert.deepEqual(await nativeLocalMcpServers(root, repo), [docs]);
});

test("direct-native rejects a managed or remote binding and an invalid hook before spawning agy", async (t) => {
  for (const options of [
    { descriptor: "/remote/descriptor" },
    { args: [...nativeArgs, "--cowboy-managed-profile=read-only-v1"] },
    { args: [...nativeArgs, DELEGATION_PROFILE_FLAG, "--cowboy-managed-profile=read-only-v1"] },
    { badHooks: true },
  ]) {
    const f = fixture(t, options);
    const result = await f.call("initialize", { protocolVersion: 1 });
    assert.match(
      result.error.message,
      /cowboy_antigravity_unavailable: (direct-native|hook_configuration_invalid|An Antigravity executor-v1 delegation cannot combine with a managed profile)/,
    );
    assert.equal(await f.close(), 64);
    assert.equal(existsSync(f.marker), false);
    assert.equal(f.connected(), false);
  }
});

test("direct-native memory MCP bridge follows Zion resources over SSE with its session binding", async (t) => {
  const root = realpathSync(mkdtempSync("/tmp/agy-mem-sse-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const seen = [];
  const server = createServer(async (req, res) => {
    let body = "";
    for await (const chunk of req) body += chunk;
    const message = JSON.parse(body);
    seen.push({
      method: message.method,
      path: req.url,
      authorization: req.headers.authorization,
      name: req.headers["mcp-name"],
      accept: req.headers.accept,
      protocol: req.headers["mcp-protocol-version"],
      session: req.headers["mcp-session-id"],
    });
    res.setHeader("content-type", "text/event-stream");
    res.setHeader("mcp-session-id", "sess-stream-1");
    if (message.method === "initialize") {
      res.end(
        `event: message\ndata: ${JSON.stringify({ jsonrpc: "2.0", id: message.id, result: { protocolVersion: "2025-06-18", capabilities: { tools: {}, resources: {} } } })}\n\n`,
      );
      return;
    }
    const result = {
      "tools/list": { tools: [{ name: "memory_search" }, { name: "unlisted_tool" }] },
      "tools/call": { content: [{ type: "resource_link", uri: "zion://memory/mem-01234567" }] },
      "resources/list": { resources: [] },
      "resources/templates/list": { resourceTemplates: [{ uriTemplate: "zion://memory/{id}" }] },
      "resources/read": { contents: [{ uri: message.params?.uri, text: "fixture memory" }] },
    }[message.method];
    res.end(
      `event: message\ndata: ${JSON.stringify({ jsonrpc: "2.0", id: message.id, result })}\n\n`,
    );
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => server.close());
  const { port } = server.address();
  const extensionsPath = join(root, "extensions.json");
  writeFileSync(
    extensionsPath,
    JSON.stringify({
      schema: 1,
      memory: {
        plugin: { id: "zion" },
        protocol: "zion_http_v1",
        mcp_path: "/mcp/direct",
        enable_tools: true,
        tools: ["memory_search"],
        relay: { endpoint: `http://127.0.0.1:${port}`, token: "test-relay-token" },
      },
    }),
    { mode: 0o600 },
  );
  const input = new PassThrough();
  const output = new PassThrough();
  const lines = [];
  output.on("data", (chunk) => {
    for (const line of chunk.toString("utf8").split("\n")) {
      if (line.trim()) lines.push(JSON.parse(line));
    }
  });
  const done = runMemoryMcp({ input, output, extensionsPath });
  const uri = "zion://memory/mem-01234567";
  const commands = [
    ["initialize", {}],
    ["tools/list", {}],
    ["tools/call", { name: "memory_search", arguments: { query: "fixture" } }],
    ["resources/list", {}],
    ["resources/templates/list", {}],
    ["resources/read", { uri }],
    ["tools/call", { name: "unlisted_tool" }],
    ["tools/call", { name: "memory_get" }], // not enabled for this session
    ["resources/subscribe", { uri }],
  ];
  for (const [i, [method, params]] of commands.entries()) {
    input.write(`${JSON.stringify({ jsonrpc: "2.0", id: i + 1, method, params })}\n`);
  }
  input.end();
  assert.equal(await done, 0);
  assert.deepEqual(
    seen.map((request) => request.method),
    commands.slice(0, 6).map(([method]) => method),
  );
  assert.equal(seen[0].accept, "application/json, text/event-stream");
  assert.equal(seen[0].protocol, "2025-06-18");
  assert.ok(seen.every((request) => request.path === "/mcp"));
  assert.ok(seen.every((request) => request.authorization === "Bearer test-relay-token"));
  assert.ok(seen.slice(1).every((request) => request.session === "sess-stream-1"));
  assert.equal(seen[2].name, "memory_search");
  assert.equal(seen[5].name, uri);
  assert.deepEqual(
    lines[1].result.tools.map((tool) => tool.name),
    ["memory_search"],
  );
  assert.equal(lines[2].result.content[0].uri, uri);
  assert.deepEqual(lines[3].result.resources, []);
  assert.equal(lines[4].result.resourceTemplates[0].uriTemplate, "zion://memory/{id}");
  assert.deepEqual(lines[5].result.contents, [{ uri, text: "fixture memory" }]);
  assert.ok(lines.slice(6).every((reply) => reply.error?.code === -32601));
});

test("direct-native mounts Cowboy-managed MCP server bindings via prepareMcpBindings", async (t) => {
  const root = realpathSync(mkdtempSync("/tmp/agy-bindings-"));
  const repo = join(root, "repo");
  const home = join(root, "home");
  mkdirSync(repo, { recursive: true });
  mkdirSync(home, { recursive: true });
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const extensionsPath = join(root, "extensions.json");
  writeFileSync(
    extensionsPath,
    JSON.stringify({
      schema: 1,
      mcp: {
        schema: 1,
        command: "/fixture/bin/cowboy",
        bindings: [{ name: "suger", descriptor: "/fixture/bindings/suger.json" }],
      },
    }),
    { mode: 0o600 },
  );
  const probed = [];
  const result = await prepareNativeExtensions({
    cwd: repo,
    home,
    realHome: root,
    environment: {
      COWBOY_SESSION_EXTENSIONS: extensionsPath,
      COWBOY_CALL_CONTEXT: "/fixture/call.json",
    },
    probeMcp: async (argv) => {
      probed.push(argv);
      return {
        exitCode: 0,
        exited: true,
        output: JSON.stringify({
          schema: 1,
          descriptor_schema: 1,
          relay_schema: 1,
          grant_mcp: true,
          transport: "stdio_tool_only_v1",
        }),
      };
    },
  });
  assert.deepEqual(probed, [["/fixture/bin/cowboy", "mcp", "--binding-capabilities"]]);
  assert.deepEqual(
    result.servers.map((server) => ({
      name: server.name,
      command: server.command,
      args: server.args,
    })),
    [
      {
        name: "cowboy_binding_suger",
        command: "/fixture/bin/cowboy",
        args: ["mcp", "--binding", "/fixture/bindings/suger.json"],
      },
      {
        name: "matrix",
        command: "/fixture/bin/cowboy",
        args: ["mcp"],
      },
    ],
  );
});

test("native memory relay accepts only Zion's protocol, ID and tools", () => {
  const memory = {
    plugin: { id: "zion" },
    protocol: "zion_http_v1",
    relay: { endpoint: "http://127.0.0.1:1234/", token: "fixture" },
    tools: ["memory_search"],
  };
  assert.equal(memoryRelay(memory).server, "zion");
  assert.equal(memoryRelay({ ...memory, mcp_path: "/mcp/direct" }).mcpPath, "/mcp");
  assert.equal(memoryRelay({ ...memory, mcp_path: "/mcp/blitz" }), undefined);
  assert.equal(memoryRelay({ ...memory, protocol: "matrix_http_v1" }), undefined);
  assert.equal(memoryRelay({ ...memory, plugin: { id: "matrix" } }), undefined);
  assert.equal(memoryRelay({ ...memory, tools: ["memory_read"] }), undefined);
});
