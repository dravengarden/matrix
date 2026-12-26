import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { PassThrough } from "node:stream";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  AGY_ARGUMENTS,
  agyEnvironment,
  checkMirror,
  checkPolicy,
  createRuntimeDirectory,
  DELEGATION_PROFILE_FLAG,
  delegationProfile,
  directSettingsBytes,
  dropPreloadedAllocator,
  EXECUTOR_ROLE_PROMPT,
  extensionGuidance,
  loadFenceKey,
  NODE_FLAGS,
  openOwnerSocket,
  prepareRuntime,
  readDescriptor,
  resolveDirectAgentCwd,
  runProxy,
  stableEmptyWorkspace,
  sweepOldLogs,
  sweepStaleRuntimeDirs,
  unixSocketPathFits,
} from "./launch.mjs";
import { routingText, UNAVAILABLE_SKILLS_NOTE } from "./projection.mjs";
import { Connection } from "../../execution-connection.mjs";
import { fakeEndpoint } from "./test-endpoint.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const { runtime } = JSON.parse(
  readFileSync(join(here, "../../../../plugins/antigravity/provider.json"), "utf8"),
);
const splitArgs = runtime.arguments;
const managedArgs = runtime.managed_profiles.read_only_v1.arguments;
const modeFlag = "--cowboy-execution-mode";

/** A runtime archive layout, an account home with read-only policy and a target. */
function layout(t, { writablePolicy = false, managed = false } = {}) {
  // Unix socket paths must stay short; the nix shell TMPDIR is long.
  const base = realpathSync(mkdtempSync("/tmp/agy-proxy-"));
  // node runs `after` hooks in registration order and skips the rest once one
  // fails. This hook precedes every session on the layout, so it first closes
  // them (each resolves once its proxy is done and its agy closed) and only
  // then removes the directory they write into. Removing it first raced a live
  // agy (ENOTEMPTY), and the skipped session cleanup leaked that agy, which
  // kept the test file running.
  const sessions = [];
  t.after(async () => {
    await Promise.allSettled(sessions.map(async (close) => close()));
    rmSync(base, { recursive: true, force: true });
  });
  const archive = join(base, "runtime");
  for (const directory of ["bin", "policy", "proxy/app"]) {
    mkdirSync(join(archive, directory), { recursive: true });
  }
  copyFileSync(join(here, "hooks.json"), join(archive, "policy/hooks.json"));
  copyFileSync(join(here, "settings.json"), join(archive, "policy/settings.json"));
  writeFileSync(join(archive, "bin/agy-hook"), "#!/bin/sh\n", { mode: 0o755 });
  writeFileSync(
    join(archive, "bin/agy"),
    `#!/bin/sh\nexec ${JSON.stringify(process.execPath)} ${JSON.stringify(join(here, "testdata/fake-agy.mjs"))} "$@"\n`,
    { mode: 0o755 },
  );
  const home = join(base, "home");
  mkdirSync(join(home, ".gemini/config"), { recursive: true });
  mkdirSync(join(home, ".gemini/antigravity-cli"), { recursive: true });
  for (const [from, to] of [
    ["hooks.json", ".gemini/config/hooks.json"],
    ["settings.json", ".gemini/antigravity-cli/settings.json"],
  ]) {
    copyFileSync(join(here, from), join(home, to));
    if (!writablePolicy) chmodSync(join(home, to), 0o444);
  }
  const target = join(base, "target");
  // The session path the worker names; on the runtime side it does not exist.
  const virtual = join(base, "remote", "target");
  // The worker's own directory on the runtime Machine, where it opens sessions.
  const runtimeCwd = join(base, "runtime", "session");
  mkdirSync(target);
  writeFileSync(join(target, "hello.txt"), "TARGET_SENTINEL\n");
  const credentials = join(base, "credentials");
  mkdirSync(credentials, { mode: 0o700 });
  const socket = join(base, "exec.sock");
  writeFileSync(
    join(credentials, "descriptor"),
    JSON.stringify({
      schema: 1,
      endpoint: `unix:${socket}`,
      bearer_token: "b".repeat(64),
      binding: {
        schema: 1,
        runtime: { machine_id: "ovh", cwd: runtimeCwd },
        environment: { id: "env-1" },
        workspace: { cwd: virtual },
        ...(managed ? { managed: { parent_session_id: "parent-1", profile: "read_only_v1" } } : {}),
      },
    }),
    { mode: 0o600 },
  );
  const paths = {
    archive,
    agy: join(archive, "bin/agy"),
    hook: join(archive, "bin/agy-hook"),
    hooks: join(archive, "policy/hooks.json"),
    settings: join(archive, "policy/settings.json"),
    relay: join(here, "facade-relay.mjs"),
  };
  const tmp = join(base, "tmp");
  mkdirSync(tmp);
  return {
    base,
    archive,
    home,
    target,
    virtual,
    runtimeCwd,
    credentials,
    socket,
    paths,
    tmp,
    args: managed ? managedArgs : splitArgs,
    sessions,
  };
}

function session(t, setup, environment = {}, args = setup.args) {
  const input = new PassThrough();
  const output = new PassThrough();
  const replies = new Map();
  const notifications = [];
  let buffered = "";
  output.on("data", (chunk) => {
    buffered += chunk;
    let newline;
    while ((newline = buffered.indexOf("\n")) >= 0) {
      const message = JSON.parse(buffered.slice(0, newline));
      buffered = buffered.slice(newline + 1);
      if (message.id !== undefined) replies.get(message.id)?.(message);
      else notifications.push(message);
    }
  });
  const exited = runProxy({
    paths: setup.paths,
    environment: {
      HOME: setup.home,
      TMPDIR: setup.tmp,
      CREDENTIALS_DIRECTORY: setup.credentials,
      ...environment,
    },
    input,
    output,
    args,
    connect: setup.connect,
  });
  const close = () => {
    input.end();
    return exited;
  };
  // The layout closes it before removing its directory; closing again is a no-op.
  setup.sessions?.push(close);
  t.after(close);
  let next = 0;
  const call = (method, params) =>
    new Promise((resolve, reject) => {
      const id = ++next;
      const timer = setTimeout(() => reject(new Error(`${method} timed out`)), 20000);
      replies.set(id, (message) => {
        clearTimeout(timer);
        resolve(message);
      });
      input.write(`${JSON.stringify({ jsonrpc: "2.0", id, method, params })}\n`);
    });
  return { call, notifications, close };
}

test("the proxy relays ACP through the facade over one execution connection", async (t) => {
  const setup = layout(t);
  // The target user's home, read only when a session opens.
  const targetHome = join(setup.base, "target-home");
  mkdirSync(targetHome);
  writeFileSync(join(targetHome, "AGENTS.md"), "TARGET_HOME_GUIDANCE\n");
  const endpoint = await fakeEndpoint(setup.socket, setup.target, {
    virtual: setup.virtual,
    home: targetHome,
  });
  t.after(() => endpoint.close());
  const { call, notifications } = session(t, setup);
  const initialized = await call("initialize", {
    protocolVersion: 1,
    clientCapabilities: { fs: { readTextFile: true }, terminal: true },
  });
  const touchesHome = () =>
    endpoint.calls.some((entry) => String(entry.params?.path ?? "").includes(targetHome));
  assert.equal(touchesHome(), false, "initialize reads no home");
  assert.deepEqual(initialized.result.seen.clientCapabilities, {
    fs: { readTextFile: false, writeTextFile: false },
    terminal: false,
  });
  // The worker opens the session at its runtime directory; agy works in the
  // target's workspace.
  const created = await call("session/new", { cwd: setup.runtimeCwd, mcpServers: [] });
  assert.equal(created.result.sessionId, "fake-session");
  assert.equal(created.result.seen.params.cwd, setup.virtual);
  assert.equal(created.result.seen.hookProfile, "ordinary");
  assert.equal(touchesHome(), true, "the session projection reads the home");
  assert.deepEqual(created.result.seen.tools, [
    "ReadFile",
    "ListDirectory",
    "SearchFiles",
    "WriteFile",
    "EditFile",
    "RunCommand",
    "StopCommand",
    "UpdatePlan",
    "Subagent",
    "SendSubagentMessage",
    "ManageSubagents",
    "DefineSubagent",
    "StopSubagent",
  ]);
  const server = created.result.seen.params.mcpServers;
  assert.equal(server.length, 1);
  assert.equal(server[0].name, "matrix");
  assert.equal(server[0].command, process.execPath);
  assert.match(
    created.result.seen.params._meta.antigravity.systemPrompt.append,
    /<cowboy_routing>/,
  );
  const prompt = await call("session/prompt", {
    sessionId: "fake-session",
    prompt: [{ type: "text", text: "read hello.txt" }],
  });
  assert.equal(prompt.result.stopReason, "end_turn");
  assert.equal(prompt.result._meta.cowboy.antigravity_backend.class, "ok");
  assert.equal(notifications.at(-1).params.update.content.text, "TARGET_SENTINEL\n");
  // The facade's answer, which agy never reports, is shown on its call.
  const read = notifications.find(
    (message) =>
      message.params?.update?.toolCallId === "call-read" &&
      message.params.update.status === "completed",
  ).params.update;
  assert.equal(read.title, "Read hello.txt");
  assert.deepEqual(read.content, [
    { type: "content", content: { type: "text", text: "TARGET_SENTINEL\n" } },
  ]);
  const refused = await call("authenticate", { methodId: "oauth-personal" });
  assert.equal(refused.error.code, -32601);
  assert.equal(endpoint.calls.filter((entry) => entry.method === "initialize").length, 1);
});

test("split executor keeps bound extensions and observation without interactive routing or recall", {
  timeout: 60_000,
}, async (t) => {
  const setup = layout(t);
  const path = join(setup.credentials, "descriptor");
  const descriptor = JSON.parse(readFileSync(path, "utf8"));
  descriptor.extensions = {
    session: "sess-executor",
    memory: { enable_recall: true, observe: true, tools: true, server_name: "zion" },
  };
  writeFileSync(path, JSON.stringify(descriptor));
  const endpoint = await fakeEndpoint(setup.socket, setup.target, { virtual: setup.virtual });
  t.after(() => endpoint.close());
  const requests = [];
  let reportObservation;
  const observation = new Promise((resolve) => {
    reportObservation = resolve;
  });
  const tools = [
    { name: "cowboy_read", server: "cowboy", tool: "cowboy_read" },
    { name: "cowboy_execute", server: "cowboy", tool: "cowboy_execute" },
    { name: "folder_query", server: "folder", tool: "query" },
    { name: "memory_get", server: "zion", tool: "memory_get" },
  ];
  setup.connect = async (descriptor) => {
    const connection = await Connection.open(descriptor, { clientName: "cowboy-antigravity" });
    const call = connection.call.bind(connection);
    connection.call = async (method, params, options) => {
      if (method === "cowboy/extensions") {
        return {
          tools,
          instructions: "Fixture extension instructions.",
          guidance: ["Interactive: use calls.start with {{peer}}."],
          capabilities: { cowboyWorkflows: true },
        };
      }
      if (method === "cowboy/memory") {
        requests.push(params.path);
        if (params.path === "/v1/observe") reportObservation(JSON.parse(params.body));
        return { status: 200, body: '{"text":"Fixture recalled memory."}' };
      }
      return call(method, params, options);
    };
    return connection;
  };
  const { call, close } = session(t, setup, {}, [...splitArgs, DELEGATION_PROFILE_FLAG]);
  const initialized = await call("initialize", { protocolVersion: 1 });
  assert.equal(initialized.error, undefined);
  const created = await call("session/new", { cwd: setup.runtimeCwd, mcpServers: [] });
  assert.equal(created.error, undefined);
  const seen = created.result.seen;
  assert.equal(seen.hookProfile, "ordinary");
  for (const { name } of tools) assert.ok(seen.tools.includes(name), name);
  const projection = seen.params._meta.antigravity.systemPrompt.append;
  assert.equal(projection.split(EXECUTOR_ROLE_PROMPT).length, 2);
  assert.match(projection, /Fixture extension instructions/);
  assert.ok(projection.includes(UNAVAILABLE_SKILLS_NOTE));
  // The role itself names the calls it forbids; no remaining routing or
  // installed guidance should encourage them.
  assert.doesNotMatch(
    projection.replace(EXECUTOR_ROLE_PROMPT, ""),
    /Interactive:|calls\.start|review\.start|queue\.submit|mcp_matrix_Subagent|mcp_matrix_RunWorkflow/,
  );
  const prompt = await call("session/prompt", {
    sessionId: created.result.sessionId,
    prompt: [{ type: "text", text: "read hello.txt" }],
  });
  assert.equal(prompt.result.stopReason, "end_turn");
  const observed = await observation;
  assert.ok(
    observed.payload.events.some(({ role, text }) => role === "user" && text === "read hello.txt"),
  );
  assert.ok(
    observed.payload.events.some(
      ({ role, text }) => role === "assistant" && text.includes("TARGET_SENTINEL"),
    ),
  );
  assert.equal(requests.includes("/v1/context"), false);
  assert.equal(await close(), 0);
});

test("a backend refusal in the log turns the prompt into a fixed error", async (t) => {
  const setup = layout(t);
  const endpoint = await fakeEndpoint(setup.socket, setup.target, {
    virtual: setup.virtual,
  });
  t.after(() => endpoint.close());
  writeFileSync(join(setup.home, "refuse"), "");
  const { call } = session(t, setup);
  await call("initialize", { protocolVersion: 1 });
  await call("session/new", { cwd: setup.virtual, mcpServers: [] });
  const prompt = await call("session/prompt", { sessionId: "fake-session", prompt: [] });
  assert.equal(prompt.error.message, "antigravity_backend_refusal:rate_limited");
});

test("readiness refuses initialize without its preconditions", async (t) => {
  const writable = layout(t, { writablePolicy: true });
  const endpoint = await fakeEndpoint(writable.socket, writable.target, {
    virtual: writable.virtual,
  });
  t.after(() => endpoint.close());
  const first = session(t, writable);
  const refused = await first.call("initialize", { protocolVersion: 1 });
  assert.match(
    refused.error.message,
    /^cowboy_antigravity_unavailable: policy file .* is writable/,
  );
  const unreachable = layout(t);
  const second = session(t, unreachable);
  assert.match(
    (await second.call("initialize", { protocolVersion: 1 })).error.message,
    /^cowboy_antigravity_unavailable: Execution connection/,
  );
  const missing = layout(t);
  const third = session(t, missing, { CREDENTIALS_DIRECTORY: undefined });
  assert.match(
    (await third.call("initialize", { protocolVersion: 1 })).error.message,
    /no execution descriptor/,
  );
});

test("descriptor, policy, mirror and environment checks", async (t) => {
  const setup = layout(t);
  const descriptor = await readDescriptor(setup.credentials);
  assert.equal(descriptor.endpoint, `unix:${setup.socket}`);
  chmodSync(join(setup.credentials, "descriptor"), 0o644);
  await assert.rejects(readDescriptor(setup.credentials), /private regular file/);
  chmodSync(join(setup.credentials, "descriptor"), 0o460);
  await assert.rejects(readDescriptor(setup.credentials), /private regular file/);
  // systemd's LoadCredential mode.
  chmodSync(join(setup.credentials, "descriptor"), 0o440);
  assert.equal((await readDescriptor(setup.credentials)).endpoint, `unix:${setup.socket}`);
  chmodSync(join(setup.credentials, "descriptor"), 0o600);
  writeFileSync(
    join(setup.credentials, "descriptor"),
    JSON.stringify({ ...descriptor, endpoint: "ws://127.0.0.1:1/" }),
  );
  await assert.rejects(readDescriptor(setup.credentials), /unsupported execution descriptor/);
  await checkPolicy(setup.home, setup.paths);
  // A hooks.json agy cannot parse would silently disable the gate.
  for (const path of [setup.paths.hooks, join(setup.home, ".gemini/config/hooks.json")]) {
    chmodSync(path, 0o644);
    writeFileSync(
      path,
      '{"cowboy-facade-gate":{"PreToolUse":[{"matcher":"read_file","hooks":[]}]}}',
    );
    chmodSync(path, 0o444);
  }
  await assert.rejects(checkPolicy(setup.home, setup.paths), /not Matrix's/);
  chmodSync(setup.paths.hooks, 0o644);
  copyFileSync(join(here, "hooks.json"), setup.paths.hooks);
  chmodSync(join(setup.home, ".gemini/config/hooks.json"), 0o644);
  writeFileSync(join(setup.home, ".gemini/config/hooks.json"), "{}");
  chmodSync(join(setup.home, ".gemini/config/hooks.json"), 0o444);
  await assert.rejects(checkPolicy(setup.home, setup.paths), /differs/);
  rmSync(join(setup.home, ".gemini/config/hooks.json"));
  await assert.rejects(checkPolicy(setup.home, setup.paths), /missing/);
  assert.doesNotThrow(() => checkMirror(join(setup.base, "absent")));
  assert.doesNotThrow(() => checkMirror(setup.tmp));
  assert.throws(() => checkMirror(setup.target), /not empty/);
  assert.throws(() => checkMirror("relative"), /absolute/);
  assert.deepEqual(
    agyEnvironment(
      {
        HOME: "/h",
        TMPDIR: "/t",
        CREDENTIALS_DIRECTORY: "/c",
        XDG_RUNTIME_DIR: "/x",
        GEMINI_API_KEY: "k",
      },
      "/rt",
    ),
    {
      HOME: "/h",
      PATH: "/rt/bin:/usr/bin:/bin",
      LANG: "C.UTF-8",
      TZ: "UTC",
      TMPDIR: "/t",
      AGY_CLI_DISABLE_AUTO_UPDATE: "true",
      DBUS_SESSION_BUS_ADDRESS: "unix:path=/nonexistent",
      COWBOY_HOOK_PROFILE: "ordinary",
      COWBOY_URL_FETCH_CONFINED: "1",
    },
  );
  // Direct mode (no systemd IPAddressDeny=) never advertises URL fetch confinement.
  assert.equal(
    agyEnvironment({ HOME: "/h" }, "/rt", { direct: true }).COWBOY_URL_FETCH_CONFINED,
    undefined,
  );
  assert.equal(
    agyEnvironment({ HOME: "/h" }, "/rt", { managed: true }).COWBOY_URL_FETCH_CONFINED,
    undefined,
  );
  assert.deepEqual(AGY_ARGUMENTS, [
    "acp",
    "--disable-telemetry",
    "--include-default-customizations=false",
  ]);
});

test("the relay refuses to start without a valid channel", async () => {
  const child = spawn(process.execPath, [join(here, "facade-relay.mjs"), "/nonexistent", "bad"]);
  const [code] = await new Promise((done) => child.once("exit", (...result) => done(result)));
  assert.equal(code, 2);
});

const ANNOUNCED = { schema: 1, profile: "read_only_v1", roundPath: "/m/child/round.json" };
const ROUND = { callId: "call-1", inputRevision: "rev-1", outputSchema: null };

test("a managed child gets only the read tools, no extensions, and its hook policy", async (t) => {
  const setup = layout(t, { managed: true });
  mkdirSync(join(setup.target, ".agents/skills/deploy"), { recursive: true });
  writeFileSync(
    join(setup.target, ".agents/skills/deploy/SKILL.md"),
    "---\nname: deploy\ndescription: Ship\n---\n",
  );
  const endpoint = await fakeEndpoint(setup.socket, setup.target, {
    virtual: setup.virtual,
    managed: ANNOUNCED,
  });
  t.after(() => endpoint.close());
  const { call } = session(t, setup);
  await call("initialize", { protocolVersion: 1 });
  const created = await call("session/new", { cwd: setup.runtimeCwd, mcpServers: [] });
  assert.deepEqual(created.result.seen.tools, [
    "ReadFile",
    "ListDirectory",
    "SearchFiles",
    "RunCommand",
    "UpdatePlan",
  ]);
  assert.equal(created.result.seen.hookProfile, "read-only-v1");
  const append = created.result.seen.params._meta.antigravity.systemPrompt.append;
  assert.match(append, /read-only Matrix managed call/);
  assert.doesNotMatch(append, /WriteFile|matrix_extensions|<skills>/);
  // No extension or memory request reached the worker's endpoint.
  assert.equal(
    endpoint.calls.some((entry) => entry.method.startsWith("cowboy/")),
    false,
  );
  const bare = await call("session/prompt", {
    sessionId: "fake-session",
    prompt: [{ type: "text", text: "read hello.txt" }],
  });
  assert.match(bare.error.message, /requires its Matrix managed-call round/);
  const structured = await call("session/prompt", {
    sessionId: "fake-session",
    prompt: [{ type: "text", text: "read hello.txt" }],
    _meta: { "cowboy.dev/managedCall": { ...ROUND, outputSchema: [] } },
  });
  assert.match(structured.error.message, /JSON Schema object/);
  const prompt = await call("session/prompt", {
    sessionId: "fake-session",
    prompt: [{ type: "text", text: "read hello.txt" }],
    _meta: { "cowboy.dev/managedCall": ROUND },
  });
  assert.equal(prompt.result.stopReason, "end_turn");
  assert.equal(prompt.result.seenMeta, null);
  const mode = await call("session/set_mode", { sessionId: "fake-session", modeId: "plan" });
  assert.match(mode.error.message, /not available in a Matrix managed call/);
});

test("a managed binding, its target and the launch profile must agree", async (t) => {
  // The binding is managed, the target enforces nothing.
  const unenforced = layout(t, { managed: true });
  const plain = await fakeEndpoint(unenforced.socket, unenforced.target, {
    virtual: unenforced.virtual,
  });
  t.after(() => plain.close());
  const first = session(t, unenforced);
  assert.match(
    (await first.call("initialize", { protocolVersion: 1 })).error.message,
    /requires its read-only execution environment/,
  );
  // The target enforces a profile the binding does not name.
  const unbound = layout(t);
  const announcing = await fakeEndpoint(unbound.socket, unbound.target, {
    virtual: unbound.virtual,
    managed: ANNOUNCED,
  });
  t.after(() => announcing.close());
  const second = session(t, unbound);
  assert.match(
    (await second.call("initialize", { protocolVersion: 1 })).error.message,
    /requires its read-only execution environment/,
  );
  // A launch flag or binding that disagrees before connecting starts no
  // agy ("a descriptor that does not validate starts no agy").
  assert.equal(
    agyEnvironment({ HOME: "/h" }, "/rt", { managed: true }).COWBOY_HOOK_PROFILE,
    "read-only-v1",
  );
});

test("the launcher refuses every managed profile and any unbound direct ACP launch", (t) => {
  const launcher = join(here, "..", "antigravity-launch", "launch.sh");
  for (const profile of ["read-only-v1", "image-v1"]) {
    const result = spawnSync("/bin/sh", [launcher, "acp", `--cowboy-managed-profile=${profile}`], {
      encoding: "utf8",
    });
    assert.equal(result.status, 64, profile);
    assert.match(result.stderr, /requires COWBOY_EXECUTION_DESCRIPTOR/);
  }

  // Unbound direct `acp` must exit 64, start no bare `agy`, and leave an existing
  // shared `$HOME/.gemini/config/hooks.json` untouched.
  const base = realpathSync(mkdtempSync(join(tmpdir(), "agy-launch-unbound-")));
  t.after(() => rmSync(base, { recursive: true, force: true }));
  const home = join(base, "home");
  const configDir = join(home, ".gemini", "config");
  const launchDir = join(base, "runtime", "provider_adapter-antigravity-launch", "content");
  const cliDir = join(base, "runtime", "provider_cli-antigravity", "content");
  mkdirSync(configDir, { recursive: true });
  mkdirSync(join(launchDir, "bin"), { recursive: true });
  mkdirSync(join(launchDir, "share"), { recursive: true });
  mkdirSync(cliDir, { recursive: true });
  copyFileSync(launcher, join(launchDir, "bin", "agy-launch"));
  chmodSync(join(launchDir, "bin", "agy-launch"), 0o755);
  copyFileSync(
    join(here, "..", "antigravity-launch", "hooks.json"),
    join(launchDir, "share", "hooks.json"),
  );
  const sentinelHooks = '{"cowboy-facade-gate":{"PreToolUse":[{"matcher":"*","hooks":[]}]}}\n';
  writeFileSync(join(configDir, "hooks.json"), sentinelHooks);
  const markerFile = join(base, "agy-ran");
  writeFileSync(join(cliDir, "antigravity"), `#!/bin/sh\ntouch "${markerFile}"\n`, {
    mode: 0o755,
  });
  const env = { ...process.env, HOME: home };
  delete env.COWBOY_EXECUTION_DESCRIPTOR;
  const unbound = spawnSync("/bin/sh", [join(launchDir, "bin", "agy-launch"), "acp"], {
    encoding: "utf8",
    env,
  });
  assert.equal(unbound.status, 64);
  assert.match(unbound.stderr, /COWBOY_EXECUTION_DESCRIPTOR/);
  assert.equal(existsSync(markerFile), false);
  assert.equal(readFileSync(join(configDir, "hooks.json"), "utf8"), sentinelHooks);
});

test("the launcher refuses delegation profile flags on every non-ACP invocation", () => {
  const launcher = join(here, "..", "antigravity-launch", "launch.sh");
  for (const args of [
    ["--version", DELEGATION_PROFILE_FLAG],
    ["--version", "--cowboy-delegation-profile"],
    ["--version", "--cowboy-delegation-profile=unknown"],
    ["--cowboy-probe", DELEGATION_PROFILE_FLAG],
    [DELEGATION_PROFILE_FLAG],
  ]) {
    const result = spawnSync("/bin/sh", [launcher, ...args], { encoding: "utf8" });
    assert.equal(result.status, 64, args.join(" "));
    assert.match(result.stderr, /delegation profile requires an ACP launch/);
  }
});

test("sweepOldLogs removes only expired logs of dead PIDs", async (t) => {
  const base = realpathSync(mkdtempSync(join(tmpdir(), "agy-sweep-")));
  t.after(() => rmSync(base, { recursive: true, force: true }));
  const logDir = join(base, ".gemini", "antigravity-cli", "log");
  mkdirSync(logDir, { recursive: true });
  const oldTime = new Date(Date.now() - 20 * 24 * 60 * 60 * 1000);
  const freshTime = new Date(Date.now() - 60 * 1000);
  const mk = (name, time) => {
    const p = join(logDir, name);
    writeFileSync(p, "log");
    utimesSync(p, time, time);
    return p;
  };
  const deadOld = mk("acp-server-20261001-11111.log", oldTime);
  const deadFresh = mk("acp-server-20261128-22222.log", freshTime);
  const aliveOld = mk("acp-server-20261001-33333.log", oldTime);
  const excludedOld = mk("acp-server-20261001-44444.log", oldTime);
  const noPidOld = mk("acp-server-20261001.log", oldTime);
  const target = join(base, "target.log");
  writeFileSync(target, "keep");
  const linkOld = join(logDir, "acp-server-20261001-55555.log");
  symlinkSync(target, linkOld);

  await sweepOldLogs(base, {
    excludePid: 44444,
    pidAlive: (pid) => pid === 33333,
  });

  assert.equal(existsSync(deadOld), false);
  assert.equal(existsSync(deadFresh), true);
  assert.equal(existsSync(aliveOld), true);
  assert.equal(existsSync(excludedOld), true);
  assert.equal(existsSync(noPidOld), true);
  assert.equal(existsSync(linkOld), true);
  assert.equal(existsSync(target), true);
});

test("a descriptor that does not validate starts no agy", async (t) => {
  const cases = [
    ["missing", () => ({ CREDENTIALS_DIRECTORY: undefined }), /no execution descriptor/],
    [
      "malformed",
      (setup) => {
        writeFileSync(join(setup.credentials, "descriptor"), "{not json");
        return {};
      },
      /JSON/,
    ],
    [
      "not private",
      (setup) => {
        chmodSync(join(setup.credentials, "descriptor"), 0o644);
        return {};
      },
      /private regular file/,
    ],
  ];
  const rewrite = (change) => (setup) => {
    const path = join(setup.credentials, "descriptor");
    const descriptor = JSON.parse(readFileSync(path, "utf8"));
    change(descriptor.binding);
    writeFileSync(path, JSON.stringify(descriptor));
    return {};
  };
  cases.push(
    [
      "managed without its parent",
      rewrite((binding) => {
        delete binding.managed.parent_session_id;
      }),
      /requires its read-only execution environment/,
    ],
    [
      "managed with an empty parent",
      rewrite((binding) => {
        binding.managed.parent_session_id = "";
      }),
      /requires its read-only execution environment/,
    ],
    [
      "managed with another profile",
      rewrite((binding) => {
        binding.managed.profile = "image_v1";
      }),
      /requires its read-only execution environment/,
    ],
    [
      "the managed flag with an ordinary binding",
      rewrite((binding) => {
        delete binding.managed;
      }),
      /requires a managed execution binding/,
      managedArgs,
    ],
    [
      "an unsupported profile flag",
      () => ({}),
      /Unsupported Matrix managed profile/,
      [...splitArgs, "--cowboy-managed-profile=image-v1"],
    ],
  );
  for (const [name, prepare, expected, args] of cases) {
    const setup = layout(t, { managed: true });
    // An agy that records that it ran.
    writeFileSync(
      setup.paths.agy,
      `#!/bin/sh\ntouch ${JSON.stringify(join(setup.base, "agy-started"))}\nexec ${JSON.stringify(process.execPath)} ${JSON.stringify(join(here, "testdata/fake-agy.mjs"))} "$@"\n`,
      { mode: 0o755 },
    );
    const { call, close } = session(t, setup, prepare(setup), args);
    const refused = await call("initialize", { protocolVersion: 1 });
    assert.match(refused.error.message, /^cowboy_antigravity_unavailable: /, name);
    assert.match(refused.error.message, expected, name);
    const opened = await call("session/new", { cwd: setup.virtual, mcpServers: [] });
    assert.match(opened.error.message, expected, name);
    assert.equal(existsSync(join(setup.base, "agy-started")), false, name);
    assert.equal(await close(), 64, name);
  }
});

test("installed ACP refuses invalid execution modes before touching policy or starting agy", async (t) => {
  const setup = layout(t);
  const descriptor = join(setup.credentials, "descriptor");
  setup.paths.direct = true;
  const installedHooks = join(setup.home, ".gemini/config/hooks.json");
  const sentinel = "preexisting policy";
  chmodSync(installedHooks, 0o600);
  writeFileSync(installedHooks, sentinel);
  const marker = join(setup.base, "agy-started");
  writeFileSync(
    setup.paths.agy,
    `#!/bin/sh
touch "${marker}"
`,
    { mode: 0o755 },
  );

  const cases = [
    ["missing", [], descriptor, /requires exactly one/],
    ["unknown", [`${modeFlag}=legacy`], descriptor, /Unsupported Antigravity execution mode/],
    [
      "duplicate",
      [...splitArgs, `${modeFlag}=split-execution`],
      descriptor,
      /requires exactly one/,
    ],
    [
      "direct native",
      [`${modeFlag}=direct-native`],
      descriptor,
      /direct-native execution cannot carry a remote execution descriptor/,
    ],
    [
      "descriptor only in credentials directory",
      splitArgs,
      undefined,
      /requires COWBOY_EXECUTION_DESCRIPTOR/,
    ],
    [
      "managed request with ordinary binding",
      [`${modeFlag}=managed-read-only`],
      descriptor,
      /disagrees with its managed profile or binding/,
    ],
    [
      "unknown delegation profile",
      [...splitArgs, "--cowboy-delegation-profile=unknown"],
      descriptor,
      /Unsupported or duplicate Matrix delegation profile/,
    ],
    [
      "bare delegation profile",
      [...splitArgs, "--cowboy-delegation-profile"],
      descriptor,
      /Unsupported or duplicate Matrix delegation profile/,
    ],
    [
      "duplicate delegation profile",
      [...splitArgs, DELEGATION_PROFILE_FLAG, DELEGATION_PROFILE_FLAG],
      descriptor,
      /Unsupported or duplicate Matrix delegation profile/,
    ],
    [
      "delegation with managed execution mode",
      ["acp", `${modeFlag}=managed-read-only`, DELEGATION_PROFILE_FLAG],
      descriptor,
      /executor-v1 delegation cannot combine with a managed profile/,
    ],
    [
      "delegation with managed profile",
      [...splitArgs, "--cowboy-managed-profile=read-only-v1", DELEGATION_PROFILE_FLAG],
      descriptor,
      /executor-v1 delegation cannot combine with a managed profile/,
    ],
  ];
  for (const [name, args, path, diagnostic] of cases) {
    const { call, close } = session(t, setup, { COWBOY_EXECUTION_DESCRIPTOR: path }, args);
    const reply = await call("initialize", { protocolVersion: 1 });
    assert.match(reply.error.message, diagnostic, name);
    assert.equal(await close(), 64, name);
    assert.equal(readFileSync(installedHooks, "utf8"), sentinel, name);
    assert.equal(existsSync(marker), false, name);
  }

  const managed = layout(t, { managed: true });
  for (const args of [splitArgs, [`${modeFlag}=managed-read-only`]]) {
    const { call, close } = session(t, managed, {}, args);
    const reply = await call("initialize", { protocolVersion: 1 });
    assert.match(reply.error.message, /disagrees with its managed profile or binding/);
    assert.equal(await close(), 64);
  }
});

test("delegation profile accepts exactly one executor-v1 flag, or no flag", () => {
  assert.equal(delegationProfile(splitArgs), undefined);
  assert.equal(delegationProfile([...splitArgs, DELEGATION_PROFILE_FLAG]), "executor-v1");
  for (const flags of [
    ["--cowboy-delegation-profile", "executor-v1"],
    ["--cowboy-delegation-profile="],
    ["--cowboy-delegation-profile=EXECUTOR-V1"],
    ["--cowboy-delegation-profile=unknown"],
    [DELEGATION_PROFILE_FLAG, DELEGATION_PROFILE_FLAG],
    [DELEGATION_PROFILE_FLAG, "--cowboy-delegation-profile=unknown"],
  ]) {
    assert.throws(
      () => delegationProfile([...splitArgs, ...flags]),
      /Unsupported or duplicate Matrix delegation profile/,
      flags.join(" "),
    );
  }
});

test("executor role matches Codex and is emitted even without extensions", () => {
  const codex = readFileSync(join(here, "../../../../plugins/codex/runtime/launch.mjs"), "utf8");
  assert.equal(
    JSON.stringify(EXECUTOR_ROLE_PROMPT),
    codex.match(/export const EXECUTOR_ROLE_PROMPT\s*=\s*("[^"\n]+");/)?.[1],
  );
  assert.equal(extensionGuidance(undefined), "");
  const guidance = extensionGuidance(undefined, { executor: true });
  assert.match(guidance, /^<matrix_extensions>\n/);
  assert.ok(guidance.endsWith(`${EXECUTOR_ROLE_PROMPT}\n</matrix_extensions>`));
});

test("executor launch refuses managed and child bindings, including at connection readiness", async (t) => {
  const cases = [
    ["managed", undefined],
    ["subagent_policy", { parent_session_id: "parent-1", read_only: false, allow_mcp: true }],
    [
      "swarm_policy",
      {
        swarm_id: "swarm-1",
        coordinator_session_id: "parent-1",
        member_id: "member-1",
        member_name: "member",
        depth: 1,
        read_only: false,
        allow_mcp: true,
      },
    ],
    [
      "workflow_agent_policy",
      {
        workflow_id: "workflow-1",
        agent_id: "agent-1",
        parent_session_id: "parent-1",
        read_only: false,
        allow_mcp: true,
      },
    ],
  ];
  for (const [policy, value] of cases) {
    const managed = policy === "managed";
    const setup = layout(t, { managed });
    const path = join(setup.credentials, "descriptor");
    const descriptor = JSON.parse(readFileSync(path, "utf8"));
    if (!managed) descriptor[policy] = value;
    writeFileSync(path, JSON.stringify(descriptor));
    const marker = join(setup.base, "agy-started");
    writeFileSync(setup.paths.agy, `#!/bin/sh\ntouch ${JSON.stringify(marker)}\n`, {
      mode: 0o755,
    });
    const refusal =
      policy === "workflow_agent_policy"
        ? /RunWorkflow was removed/
        : new RegExp(`executor-v1 delegation.*${policy}`);
    const { call, close } = session(t, setup, {}, [...splitArgs, DELEGATION_PROFILE_FLAG]);
    assert.match((await call("initialize", { protocolVersion: 1 })).error.message, refusal);
    assert.equal(await close(), 64, policy);
    assert.equal(existsSync(marker), false, policy);

    // prepareRuntime also validates the connected binding when invoked
    // directly, without runProxy's earlier argument/descriptor checks.
    let disconnected = false;
    let connected = false;
    await assert.rejects(
      prepareRuntime({
        ...(policy === "workflow_agent_policy" ? { descriptor } : {}),
        paths: setup.paths,
        home: setup.home,
        temporary: setup.tmp,
        credentials: setup.credentials,
        hookManaged: managed,
        delegationProfile: "executor-v1",
        connect: async () => {
          connected = true;
          return {
            managed: managed ? ANNOUNCED : undefined,
            close() {
              disconnected = true;
            },
          };
        },
      }),
      refusal,
    );
    // Retired workflow descriptors fail before any connection is opened.
    assert.equal(connected, policy !== "workflow_agent_policy", policy);
    assert.equal(disconnected, connected, policy);
  }
});

test("runProxy forwards both --canary-trace-file and --canary-nonce to the cowboy relay (R3-L1)", async (t) => {
  const setup = layout(t);
  const endpoint = await fakeEndpoint(setup.socket, setup.target, { virtual: setup.virtual });
  t.after(() => endpoint.close());
  const traceFile = join(setup.base, "canary-trace.jsonl");
  const { call } = session(t, setup, {}, [
    ...splitArgs,
    "--canary-trace-file",
    traceFile,
    "--canary-nonce",
    "launch-fixture-nonce-42",
  ]);
  await call("initialize", { protocolVersion: 1 });
  const created = await call("session/new", { cwd: setup.runtimeCwd, mcpServers: [] });
  const server = created.result.seen.params.mcpServers[0];
  assert.equal(server.name, "matrix");
  const traceFlag = server.args.indexOf("--canary-trace-file");
  const nonceFlag = server.args.indexOf("--canary-nonce");
  assert.ok(traceFlag >= 0 && server.args[traceFlag + 1] === traceFile);
  assert.ok(nonceFlag >= 0 && server.args[nonceFlag + 1] === "launch-fixture-nonce-42");
});

test("runProxy rejects missing --canary-nonce value when followed by another flag (R4-L2)", async (t) => {
  const setup = layout(t);
  const endpoint = await fakeEndpoint(setup.socket, setup.target, { virtual: setup.virtual });
  t.after(() => endpoint.close());
  const traceFile = join(setup.base, "canary-trace.jsonl");
  const { call } = session(t, setup, {}, [
    ...splitArgs,
    "--canary-nonce",
    "--canary-trace-file",
    traceFile,
  ]);
  await call("initialize", { protocolVersion: 1 });
  const created = await call("session/new", { cwd: setup.runtimeCwd, mcpServers: [] });
  const server = created.result.seen.params.mcpServers[0];
  assert.equal(server.name, "matrix");
  const traceFlag = server.args.indexOf("--canary-trace-file");
  assert.ok(traceFlag >= 0 && server.args[traceFlag + 1] === traceFile);
  assert.equal(server.args.includes("--canary-nonce"), false);
});

test("direct mode validates 0600 loopback descriptors, installs policy atomically, and delegates from launch.sh", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "cowboy-agy-direct-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const home = join(dir, "home");
  mkdirSync(home, { mode: 0o700 });
  const descPath = join(dir, "exec.json");
  const validDesc = {
    schema: 1,
    endpoint: "ws://127.0.0.1:41234",
    bearer_token: "b".repeat(64),
    binding: { schema: 1, environment: { id: "env-1" }, workspace: { cwd: "/work" } },
  };
  writeFileSync(descPath, JSON.stringify(validDesc), { mode: 0o600 });
  const parsed = await readDescriptor(undefined, descPath);
  assert.equal(parsed.endpoint, "ws://127.0.0.1:41234");
  chmodSync(descPath, 0o644);
  await assert.rejects(readDescriptor(undefined, descPath), /private regular file/);
  chmodSync(descPath, 0o600);
  writeFileSync(descPath, JSON.stringify({ ...validDesc, endpoint: "ws://192.168.1.5:41234" }), {
    mode: 0o600,
  });
  await assert.rejects(readDescriptor(undefined, descPath), /unsupported execution descriptor/);

  const directPaths = {
    direct: true,
    archive: dir,
    agy: join(dir, "agy"),
    hook: join(here, "hook.mjs"),
    hooks: join(here, "hooks.json"),
    settings: join(here, "settings.json"),
    relay: join(here, "facade-relay.mjs"),
  };
  await checkPolicy(home, directPaths);
  const installedHooks = join(home, ".gemini", "config", "hooks.json");
  const installedSettings = join(home, ".gemini", "antigravity-cli", "settings.json");
  assert.deepEqual(readFileSync(installedHooks), readFileSync(join(here, "hooks.json")));
  assert.deepEqual(
    readFileSync(installedSettings),
    directSettingsBytes(readFileSync(join(here, "settings.json"))),
  );
  const parsedDirectSettings = JSON.parse(readFileSync(installedSettings, "utf8"));
  assert.ok(parsedDirectSettings.permissions.deny.includes("read_url(*)"));
  assert.ok(parsedDirectSettings.permissions.deny.includes("download_url(*)"));
  assert.equal(lstatSync(installedSettings).mode & 0o777, 0o600);

  // Re-running checkPolicy on an identical 0600 regular file is idempotent (no inode churn).
  const inoBefore = lstatSync(installedSettings).ino;
  await checkPolicy(home, directPaths);
  assert.equal(lstatSync(installedSettings).ino, inoBefore);

  // A symlink or wrong-mode settings file is atomically replaced with a 0600 regular file.
  const decoy = join(dir, "decoy.json");
  writeFileSync(decoy, '{"permissions":{"deny":[]}}');
  rmSync(installedSettings);
  symlinkSync(decoy, installedSettings);
  await checkPolicy(home, directPaths);
  assert.equal(lstatSync(installedSettings).isSymbolicLink(), false);
  assert.equal(lstatSync(installedSettings).mode & 0o777, 0o600);
  assert.deepEqual(
    readFileSync(installedSettings),
    directSettingsBytes(readFileSync(join(here, "settings.json"))),
  );
  assert.equal(readFileSync(decoy, "utf8"), '{"permissions":{"deny":[]}}');

  // launch.sh delegates `acp` with COWBOY_EXECUTION_DESCRIPTOR (including managed profile) to sibling agy-proxy
  const runtime = join(dir, "runtime");
  const launchDir = join(runtime, "provider_adapter-antigravity", "content");
  const proxyDir = join(runtime, "provider_adapter-antigravity-proxy", "content");
  mkdirSync(join(launchDir, "bin"), { recursive: true });
  mkdirSync(join(launchDir, "share"), { recursive: true });
  mkdirSync(join(proxyDir, "bin"), { recursive: true });
  copyFileSync(
    join(here, "..", "antigravity-launch", "launch.sh"),
    join(launchDir, "bin", "agy-launch"),
  );
  chmodSync(join(launchDir, "bin", "agy-launch"), 0o755);
  copyFileSync(
    join(here, "..", "antigravity-launch", "hooks.json"),
    join(launchDir, "share", "hooks.json"),
  );
  writeFileSync(join(proxyDir, "bin", "agy-proxy"), '#!/bin/sh\nprintf "PROXY:%s\n" "$*"\n', {
    mode: 0o755,
  });
  const delegated = spawnSync("/bin/sh", [join(launchDir, "bin", "agy-launch"), ...managedArgs], {
    encoding: "utf8",
    env: { ...process.env, HOME: home, COWBOY_EXECUTION_DESCRIPTOR: descPath },
  });
  assert.equal(delegated.status, 0, delegated.stderr);
  assert.equal(delegated.stdout.trim(), `PROXY:${managedArgs.join(" ")}`);
  const nativeArgs = splitArgs.map((arg) =>
    arg === `${modeFlag}=split-execution` ? `${modeFlag}=direct-native` : arg,
  );
  const native = spawnSync("/bin/sh", [join(launchDir, "bin", "agy-launch"), ...nativeArgs], {
    encoding: "utf8",
    env: { ...process.env, HOME: home, COWBOY_EXECUTION_DESCRIPTOR: "" },
  });
  assert.equal(native.status, 0, native.stderr);
  assert.equal(native.stdout.trim(), `PROXY:${nativeArgs.join(" ")}`);
  for (const [args, path] of [
    [splitArgs, descPath],
    [nativeArgs, ""],
  ]) {
    const executorArgs = [...args, DELEGATION_PROFILE_FLAG];
    const executor = spawnSync("/bin/sh", [join(launchDir, "bin", "agy-launch"), ...executorArgs], {
      encoding: "utf8",
      env: { ...process.env, HOME: home, COWBOY_EXECUTION_DESCRIPTOR: path },
    });
    assert.equal(executor.status, 0, executor.stderr);
    assert.equal(executor.stdout.trim(), `PROXY:${executorArgs.join(" ")}`);
  }
  const unboundSplit = spawnSync("/bin/sh", [join(launchDir, "bin", "agy-launch"), ...splitArgs], {
    encoding: "utf8",
    env: { ...process.env, HOME: home, COWBOY_EXECUTION_DESCRIPTOR: "" },
  });
  assert.equal(unboundSplit.status, 64);
});

test("routingText reflects whether URL fetch confinement is active", () => {
  const direct = routingText({ urlFetchConfined: false });
  assert.match(direct, /Web search \(search_web\) remains available/);
  assert.doesNotMatch(direct, /read_url_content/);
  const confined = routingText({ urlFetchConfined: true });
  assert.match(confined, /reading public http\(s\) URLs \(read_url_content\) remain available/);
});

test("resolveDirectAgentCwd preserves safe remote paths and substitutes emptyDir on collisions", (t) => {
  const base = realpathSync(mkdtempSync(join(tmpdir(), "agy-agent-cwd-")));
  t.after(() => rmSync(base, { recursive: true, force: true }));
  const emptyDir = join(base, "empty-workspace");
  const emptyTarget = join(base, "empty-target");
  const nonEmptyTarget = join(base, "occupied");
  const runtimeHome = join(base, "runtime-home");
  const linkTarget = join(base, "link-target");
  const fileTarget = join(base, "file-target");
  mkdirSync(emptyDir, { mode: 0o700 });
  mkdirSync(emptyTarget, { mode: 0o700 });
  mkdirSync(nonEmptyTarget, { mode: 0o700 });
  mkdirSync(runtimeHome, { mode: 0o700 });
  writeFileSync(join(nonEmptyTarget, "README.md"), "hello");
  writeFileSync(fileTarget, "not a dir");
  symlinkSync(emptyTarget, linkTarget);

  assert.throws(() => resolveDirectAgentCwd("relative/path", { emptyDir }), /absolute/);
  // Non-existent remote target path outside avoidRoots is preserved as-is.
  const remoteAbsent = join(base, "absent-remote-repo");
  assert.equal(
    resolveDirectAgentCwd(remoteAbsent, { emptyDir, avoidRoots: [runtimeHome] }),
    remoteAbsent,
  );
  // Existing empty directory outside avoidRoots is preserved.
  assert.equal(
    resolveDirectAgentCwd(emptyTarget, { emptyDir, avoidRoots: [runtimeHome] }),
    emptyTarget,
  );
  // Colliding non-empty directory, symlink, regular file, and paths under avoidRoots
  // (including `..` traversal) all fall back to emptyDir instead of failing or leaking.
  assert.equal(
    resolveDirectAgentCwd(nonEmptyTarget, { emptyDir, avoidRoots: [runtimeHome] }),
    emptyDir,
  );
  assert.equal(
    resolveDirectAgentCwd(linkTarget, { emptyDir, avoidRoots: [runtimeHome] }),
    emptyDir,
  );
  assert.equal(
    resolveDirectAgentCwd(fileTarget, { emptyDir, avoidRoots: [runtimeHome] }),
    emptyDir,
  );
  assert.equal(
    resolveDirectAgentCwd(join(runtimeHome, "absent-sub"), {
      emptyDir,
      avoidRoots: [runtimeHome],
    }),
    emptyDir,
  );
  assert.equal(
    resolveDirectAgentCwd(join(base, "other", "..", "runtime-home", "repo"), {
      emptyDir,
      avoidRoots: [runtimeHome],
    }),
    emptyDir,
  );
});

test("direct runProxy isolates agy process cwd, handles colliding target cwd, and cleans up on spawn failure", async (t) => {
  const base = realpathSync(mkdtempSync("/tmp/agy-direct-e2e-"));
  t.after(() => rmSync(base, { recursive: true, force: true }));
  const home = join(base, "home");
  const tmp = join(base, "tmp");
  const target = join(base, "colocated-repo");
  const socket = join(base, "exec.sock");
  mkdirSync(home, { mode: 0o700 });
  mkdirSync(tmp, { mode: 0o700 });
  mkdirSync(target, { mode: 0o700 });
  writeFileSync(join(target, "hello.txt"), "co-located content\n");

  const endpoint = await fakeEndpoint(socket, target, { virtual: target });
  t.after(() => endpoint.close());
  const descPath = join(base, "exec.json");
  writeFileSync(
    descPath,
    JSON.stringify({
      schema: 1,
      endpoint: `unix:${socket}`,
      bearer_token: "c".repeat(64),
      binding: {
        schema: 1,
        environment: { id: "env-direct" },
        workspace: { cwd: target },
      },
    }),
    { mode: 0o600 },
  );

  // Fake agy wrapper that records its own process.cwd() entries and runs fake-agy.mjs.
  const cwdSnapshotFile = join(base, "agy-process-cwd.json");
  const agyWrapper = join(base, "agy");
  writeFileSync(
    agyWrapper,
    [
      "#!/bin/sh",
      `${JSON.stringify(process.execPath)} -e 'const fs=require("node:fs"); fs.writeFileSync(${JSON.stringify(cwdSnapshotFile)}, JSON.stringify({ cwd: process.cwd(), entries: fs.readdirSync(process.cwd()) }));'`,
      `exec ${JSON.stringify(process.execPath)} ${JSON.stringify(join(here, "testdata/fake-agy.mjs"))} "$@"`,
      "",
    ].join("\n"),
    { mode: 0o755 },
  );
  const directPaths = {
    direct: true,
    archive: base,
    agy: agyWrapper,
    hook: join(here, "hook.mjs"),
    hooks: join(here, "hooks.json"),
    settings: join(here, "settings.json"),
    relay: join(here, "facade-relay.mjs"),
  };

  const input = new PassThrough();
  const output = new PassThrough();
  const replies = new Map();
  let buf = "";
  output.on("data", (chunk) => {
    buf += chunk.toString();
    let nl;
    while ((nl = buf.indexOf("\n")) >= 0) {
      const line = buf.slice(0, nl);
      buf = buf.slice(nl + 1);
      if (!line.trim()) continue;
      const msg = JSON.parse(line);
      if (msg.id !== undefined) replies.get(msg.id)?.(msg);
    }
  });
  let nextId = 1;
  const call = (method, params) => {
    const id = nextId++;
    return new Promise((done) => {
      replies.set(id, done);
      input.write(`${JSON.stringify({ jsonrpc: "2.0", id, method, params })}\n`);
    });
  };
  const running = runProxy({
    paths: directPaths,
    environment: { HOME: home, TMPDIR: tmp, COWBOY_EXECUTION_DESCRIPTOR: descPath },
    args: splitArgs,
    input,
    output,
  });
  t.after(async () => {
    input.end();
    await running.catch(() => {});
  });

  const init = await call("initialize", { protocolVersion: 1 });
  assert.equal(init.error, undefined);
  // Colliding non-empty target path succeeds in direct mode by routing agy's cwd
  // to the private empty workspace dir while projecting the real target path.
  const created = await call("session/new", { cwd: target, mcpServers: [] });
  assert.equal(created.error, undefined);
  assert.notEqual(created.result.seen.params.cwd, target);
  assert.equal(
    created.result.seen.params.cwd,
    join(home, ".gemini", "antigravity-cli", "empty-workspace"),
  );
  assert.match(
    created.result.seen.params._meta.antigravity.systemPrompt.append,
    new RegExp(`Working directory: ${target.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}`),
  );
  const procCwd = JSON.parse(readFileSync(cwdSnapshotFile, "utf8"));
  assert.equal(procCwd.cwd, created.result.seen.params.cwd);
  assert.deepEqual(procCwd.entries, []);

  // A prompt on the colliding co-located target still reads files via the Cowboy facade.
  const prompted = await call("session/prompt", {
    sessionId: "fake-session",
    prompt: [{ type: "text", text: "read hello" }],
  });
  assert.equal(prompted.error, undefined);
  assert.equal(prompted.result.stopReason, "end_turn");

  input.end();
  assert.equal(await running, 0);
  // Temp dirs (cowboy-agy-* and cowboy-agy-bin-*) are cleaned up after exit.
  assert.deepEqual(readdirSync(tmp), []);

  // Missing agy binary fails cleanly on spawn error and still cleans up temp dirs.
  const input2 = new PassThrough();
  const output2 = new PassThrough();
  input2.end();
  const exitCode = await runProxy({
    paths: { ...directPaths, agy: join(base, "missing-agy") },
    environment: { HOME: home, TMPDIR: tmp, COWBOY_EXECUTION_DESCRIPTOR: descPath },
    args: splitArgs,
    input: input2,
    output: output2,
  });
  assert.equal(exitCode, 1);
  assert.deepEqual(readdirSync(tmp), []);
});

/** Replace the layout's agy with one that records its working directory first. */
function recordAgyCwd(setup) {
  const record = join(setup.base, "agy-cwd.log");
  writeFileSync(
    setup.paths.agy,
    [
      "#!/bin/sh",
      `pwd -P >> ${JSON.stringify(record)}`,
      `exec ${JSON.stringify(process.execPath)} ${JSON.stringify(join(here, "testdata/fake-agy.mjs"))} "$@"`,
      "",
    ].join("\n"),
    { mode: 0o755 },
  );
  return () => readFileSync(record, "utf8").trim().split("\n");
}

/** One split launch that opens a session at `cwd` and returns its fence, then exits. */
async function launchFence(t, setup, cwd = setup.runtimeCwd) {
  const { call, close } = session(t, setup);
  const initialized = await call("initialize", { protocolVersion: 1 });
  assert.equal(initialized.error, undefined);
  const created = await call("session/new", { cwd, mcpServers: [] });
  assert.equal(created.error, undefined);
  const append = created.result.seen.params._meta.antigravity.systemPrompt.append;
  await close();
  const fences = new Set(append.match(/COWBOY_UNTRUSTED_[0-9a-f]{32}/g));
  assert.equal(fences.size, 1);
  return [...fences][0];
}

test("split launches of one session keep its fence; another session directory gets another", async (t) => {
  const setup = layout(t);
  writeFileSync(join(setup.target, "AGENTS.md"), "TARGET_GUIDANCE\n");
  // Not a repository, so each session directory shows only its own guidance.
  mkdirSync(join(setup.target, "sub"));
  writeFileSync(join(setup.target, "sub", "AGENTS.md"), "SUB_GUIDANCE\n");
  const endpoint = await fakeEndpoint(setup.socket, setup.target, { virtual: setup.virtual });
  t.after(() => endpoint.close());
  const first = await launchFence(t, setup);
  const keyPath = join(setup.home, ".gemini", "antigravity-cli", ".cowboy-fence-key");
  const key = lstatSync(keyPath);
  assert.ok(key.isFile());
  assert.equal(key.mode & 0o777, 0o600);
  assert.equal(key.size, 32);
  const keyBytes = readFileSync(keyPath);
  // A restart (session/load or session/resume) emits the same prompt prefix.
  assert.equal(await launchFence(t, setup), first);
  assert.deepEqual(readFileSync(keyPath), keyBytes, "the key is created once");
  const other = await launchFence(t, setup, join(setup.virtual, "sub"));
  assert.notEqual(other, first);
  // A symlinked key is refused; the launch still works with a key in memory.
  rmSync(keyPath);
  symlinkSync(join(setup.base, "elsewhere"), keyPath);
  writeFileSync(join(setup.base, "elsewhere"), keyBytes, { mode: 0o600 });
  const unlinked = await launchFence(t, setup);
  assert.notEqual(unlinked, first);
  assert.ok(lstatSync(keyPath).isSymbolicLink());
});

test("split launches run agy in the account's stable empty workspace, or a private fresh one", async (t) => {
  const setup = layout(t);
  const endpoint = await fakeEndpoint(setup.socket, setup.target, { virtual: setup.virtual });
  t.after(() => endpoint.close());
  const recorded = recordAgyCwd(setup);
  const stable = join(setup.home, ".gemini", "antigravity-cli", "empty-workspace");
  const launch = async () => {
    const { call, close } = session(t, setup);
    assert.equal((await call("initialize", { protocolVersion: 1 })).error, undefined);
    await close();
    return recorded().at(-1);
  };
  assert.equal(await launch(), stable);
  assert.equal(await launch(), stable, "the same directory after a restart");
  const info = lstatSync(stable);
  assert.ok(info.isDirectory());
  assert.equal(info.mode & 0o777, 0o700);
  assert.deepEqual(readdirSync(stable), []);
  const isFresh = (cwd) =>
    cwd.startsWith(join(setup.tmp, "cowboy-agy-")) && cwd.endsWith("/workspace");
  // A non-empty directory is never used.
  writeFileSync(join(stable, "stray.txt"), "stray\n");
  assert.ok(isFresh(await launch()));
  // Nor is a symlink, even to an empty directory.
  rmSync(stable, { recursive: true });
  mkdirSync(join(setup.base, "empty-elsewhere"), { mode: 0o700 });
  symlinkSync(join(setup.base, "empty-elsewhere"), stable);
  assert.ok(isFresh(await launch()));
  // Nor is a symlinked parent state directory under HOME (neither workspace nor fence key).
  const symlinkHome = join(setup.base, "symlink-state-home");
  const redirected = join(setup.base, "redirected-state");
  mkdirSync(join(symlinkHome, ".gemini"), { recursive: true, mode: 0o700 });
  mkdirSync(join(redirected, "empty-workspace"), { recursive: true, mode: 0o700 });
  symlinkSync(redirected, join(symlinkHome, ".gemini", "antigravity-cli"));
  assert.equal(await stableEmptyWorkspace(symlinkHome), undefined);
  const k1 = await loadFenceKey(symlinkHome);
  const k2 = await loadFenceKey(symlinkHome);
  assert.equal(k1.length, 32);
  assert.notDeepEqual(k1, k2, "symlinked state dir must fall back to ephemeral keys");
  assert.equal(existsSync(join(redirected, ".cowboy-fence-key")), false);
  // Each fresh one is removed with its runtime directory.
  assert.deepEqual(readdirSync(setup.tmp), []);
});

test("dropPreloadedAllocator strips host jemalloc vars and agyEnvironment never forwards them", () => {
  const env = {
    HOME: "/tmp/h",
    LD_PRELOAD: "/usr/lib/x86_64-linux-gnu/libjemalloc.so.2",
    MALLOC_CONF: "narenas:1",
    COWBOY_NODE_ALLOCATOR: "jemalloc",
    OTHER: "keep",
  };
  const agyEnv = agyEnvironment(env, "/opt/archive", { direct: true });
  assert.equal("LD_PRELOAD" in agyEnv, false);
  assert.equal("MALLOC_CONF" in agyEnv, false);
  assert.equal("COWBOY_NODE_ALLOCATOR" in agyEnv, false);

  dropPreloadedAllocator(env);
  assert.equal("LD_PRELOAD" in env, false);
  assert.equal("MALLOC_CONF" in env, false);
  assert.equal("COWBOY_NODE_ALLOCATOR" in env, false);
  assert.equal(env.OTHER, "keep");

  const unrelated = { LD_PRELOAD: "/custom.so" };
  dropPreloadedAllocator(unrelated);
  assert.equal(unrelated.LD_PRELOAD, "/custom.so");
});

test("sweepStaleRuntimeDirs removes only verified ECONNREFUSED dead sockets and old legacy shims", async (t) => {
  const tmpRoot = mkdtempSync("/tmp/agy-sweep-dirs-");
  t.after(() => rmSync(tmpRoot, { recursive: true, force: true }));
  const old = new Date(Date.now() - 2 * 60 * 60 * 1000);
  const veryOld = new Date(Date.now() - 48 * 60 * 60 * 1000);

  // 1. Live owner.sock -> retained even when old.
  const liveDir = join(tmpRoot, "cowboy-agy-LIVE01");
  mkdirSync(liveDir);
  const liveOwner = await openOwnerSocket(liveDir);
  t.after(async () => {
    await liveOwner.close().catch(() => {});
  });
  utimesSync(liveDir, old, old);

  // 2. Dead owner.sock left after SIGKILL -> ECONNREFUSED -> removed.
  const deadDir = join(tmpRoot, "cowboy-agy-DEAD02");
  mkdirSync(deadDir);
  const deadSock = join(deadDir, "owner.sock");
  spawnSync(
    process.execPath,
    [
      "-e",
      `const net = require("node:net"); const s = net.createServer(); s.listen(${JSON.stringify(deadSock)}, () => process.kill(process.pid, "SIGKILL"));`,
    ],
    { stdio: "ignore" },
  );
  utimesSync(deadDir, old, old);

  // 3. Socketless directory -> retained (no dead-owner proof).
  const noSockDir = join(tmpRoot, "cowboy-agy-NOSK03");
  mkdirSync(noSockDir);
  utimesSync(noSockDir, old, old);

  // 4. Current directory -> retained even if old.
  const currentDir = join(tmpRoot, "cowboy-agy-CURR04");
  mkdirSync(currentDir);
  utimesSync(currentDir, old, old);

  // 5. Legacy cowboy-agy-bin-* shim-only dir older than 24h -> removed; extra files or fresh -> retained.
  const oldBin = join(tmpRoot, "cowboy-agy-bin-OLD005");
  mkdirSync(oldBin);
  writeFileSync(join(oldBin, "agy-hook"), "#!/bin/sh\n");
  utimesSync(oldBin, veryOld, veryOld);

  const dirtyBin = join(tmpRoot, "cowboy-agy-bin-DIRT06");
  mkdirSync(dirtyBin);
  writeFileSync(join(dirtyBin, "agy-hook"), "#!/bin/sh\n");
  writeFileSync(join(dirtyBin, "extra"), "keep");
  utimesSync(dirtyBin, veryOld, veryOld);

  const freshBin = join(tmpRoot, "cowboy-agy-bin-NEW007");
  mkdirSync(freshBin);
  writeFileSync(join(freshBin, "agy-hook"), "#!/bin/sh\n");

  const removed = await sweepStaleRuntimeDirs(tmpRoot, { currentDir, platform: "linux" });
  assert.equal(removed, 2);
  assert.equal(existsSync(liveDir), true);
  assert.equal(existsSync(deadDir), false);
  assert.equal(existsSync(noSockDir), true);
  assert.equal(existsSync(currentDir), true);
  assert.equal(existsSync(oldBin), false);
  assert.equal(existsSync(dirtyBin), true);
  assert.equal(existsSync(freshBin), true);
});

test("Unix socket limits count UTF-8 path bytes and the terminating NUL", () => {
  for (const name of ["owner.sock", "facade.sock"]) {
    const tail = `/${name}`;
    const path = `/é${"a".repeat(100 - Buffer.byteLength(tail))}${tail}`;
    assert.equal(Buffer.byteLength(path), 103);
    assert.equal(unixSocketPathFits(path, "darwin"), true);
    assert.equal(unixSocketPathFits(`/a${path.slice(1)}`, "darwin"), false);
    assert.equal(unixSocketPathFits(`/aaaa${path.slice(1)}`, "linux"), true);
    assert.equal(unixSocketPathFits(`/aaaaa${path.slice(1)}`, "linux"), false);
  }
});

test("Darwin places the owner and facade sockets in a short private directory", async (t) => {
  const setup = layout(t);
  const longTmp = join(setup.tmp, "long-tmp-".repeat(12));
  mkdirSync(longTmp);
  const temporary = await createRuntimeDirectory(longTmp, "darwin");
  t.after(() => rmSync(temporary, { recursive: true, force: true }));
  assert.match(temporary, /^\/tmp\/cb-agy-[A-Za-z0-9]{6}$/);
  const info = lstatSync(temporary);
  assert.equal(info.uid, process.getuid());
  assert.equal(info.mode & 0o777, 0o700);

  const owner = await openOwnerSocket(temporary);
  t.after(() => owner.close());
  const endpoint = await fakeEndpoint(setup.socket, setup.target, { virtual: setup.virtual });
  t.after(() => endpoint.close());
  const runtime = await prepareRuntime({
    paths: setup.paths,
    home: setup.home,
    temporary,
    credentials: setup.credentials,
    connect: (descriptor) => Connection.open(descriptor, { clientName: "cowboy-antigravity" }),
    agyPid: process.pid,
    node: process.execPath,
  });
  t.after(() => {
    runtime.server.close();
    runtime.connection.close();
  });
  const facadeSocket = runtime.server.address();
  assert.equal(owner.socketPath, join(temporary, "owner.sock"));
  assert.equal(dirname(dirname(facadeSocket)), temporary);
  assert.equal(facadeSocket, join(dirname(facadeSocket), "facade.sock"));
  assert.equal(unixSocketPathFits(owner.socketPath, "darwin"), true);
  assert.equal(unixSocketPathFits(facadeSocket, "darwin"), true);
  assert.deepEqual(readdirSync(longTmp), []);
});

test("Darwin crash cleanup removes only private directories with a dead owner", async (t) => {
  const tmpRoot = mkdtempSync("/tmp/agy-darwin-sweep-");
  t.after(() => rmSync(tmpRoot, { recursive: true, force: true }));
  const candidates = [
    { name: "cb-agy-DEAD01", mode: 0o700, removed: true },
    { name: "cb-agy-OPEN02", mode: 0o755, removed: false },
    { name: "cowboy-agy-OLD003", mode: 0o700, removed: false },
  ];
  for (const { name, mode } of candidates) {
    const directory = join(tmpRoot, name);
    mkdirSync(directory, { mode });
    chmodSync(directory, mode);
    const child = spawnSync(process.execPath, [
      "-e",
      `require("node:net").createServer().listen(${JSON.stringify(join(directory, "owner.sock"))}, () => process.kill(process.pid, "SIGKILL"))`,
    ]);
    assert.equal(child.signal, "SIGKILL");
  }
  assert.equal(await sweepStaleRuntimeDirs(tmpRoot, { olderThanMs: 0, platform: "darwin" }), 1);
  for (const { name, removed } of candidates) {
    assert.equal(existsSync(join(tmpRoot, name)), !removed);
  }
});

test("prepareRuntime selects native cowboy-agy-relay when executable and NODE_FLAGS fallback otherwise", async (t) => {
  const setup = layout(t);
  const endpoint = await fakeEndpoint(setup.socket, setup.target, { virtual: setup.virtual });
  t.after(() => endpoint.close());
  mkdirSync(join(setup.base, "bin"), { recursive: true });
  const nativeBin = join(setup.base, "bin", "cowboy-agy-relay");
  writeFileSync(nativeBin, "#!/bin/sh\nexit 0\n", { mode: 0o755 });
  const connect = (descriptor) => Connection.open(descriptor, { clientName: "cowboy-antigravity" });
  const rtNative = await prepareRuntime({
    paths: { ...setup.paths, nativeRelay: nativeBin },
    home: setup.home,
    temporary: setup.tmp,
    credentials: setup.credentials,
    connect,
    agyPid: process.pid,
    node: process.execPath,
  });
  t.after(() => {
    rtNative.server.close();
    rtNative.connection.close();
  });
  const ch1 = rtNative.newChannel();
  const srv1 = rtNative.mcpServer(ch1);
  assert.equal(srv1.command, nativeBin);
  assert.equal(srv1.args[0], "relay");
  assert.equal(srv1.args[2], ch1);

  const rtFallback = await prepareRuntime({
    paths: { ...setup.paths, nativeRelay: join(setup.base, "missing-relay") },
    home: setup.home,
    temporary: setup.tmp,
    credentials: setup.credentials,
    connect,
    agyPid: process.pid,
    node: process.execPath,
  });
  t.after(() => {
    rtFallback.server.close();
    rtFallback.connection.close();
  });
  const ch2 = rtFallback.newChannel();
  const srv2 = rtFallback.mcpServer(ch2);
  assert.equal(srv2.command, process.execPath);
  assert.deepEqual(srv2.args.slice(0, NODE_FLAGS.length), [...NODE_FLAGS]);
  assert.equal(srv2.args[NODE_FLAGS.length], setup.paths.relay);
});

test("initialize runs only readiness probe (no repo guidance) and first session/new reuses it once", async (t) => {
  const setup = layout(t);
  writeFileSync(join(setup.target, "AGENTS.md"), "REPO_GUIDANCE\n");
  mkdirSync(join(setup.target, "sub"));
  const endpoint = await fakeEndpoint(setup.socket, setup.target, {
    virtual: setup.virtual,
  });
  t.after(() => endpoint.close());

  const countProbes = () =>
    endpoint.calls.filter(
      (entry) =>
        entry.method === "process/start" &&
        Array.isArray(entry.params?.argv) &&
        entry.params.argv[0] === "/bin/sh" &&
        String(entry.params.argv[2] ?? "").includes("git rev-parse --show-toplevel"),
    ).length;
  const touchesRepoAgents = () =>
    endpoint.calls.some(
      (entry) =>
        entry.method === "fs/readFile" && String(entry.params?.path ?? "").endsWith("/AGENTS.md"),
    );

  // Full proxy flow: initialize runs readiness probe only; first session/new reuses it.
  {
    const { call } = session(t, setup);
    await call("initialize", { protocolVersion: 1, clientCapabilities: {} });
    assert.equal(countProbes(), 1, "initialize runs readiness probe once");
    assert.equal(touchesRepoAgents(), false, "initialize must not read repo AGENTS.md");

    const first = await call("session/new", { cwd: setup.runtimeCwd, mcpServers: [] });
    assert.equal(countProbes(), 1, "first session/new at workspace root reuses startup probe");
    assert.equal(touchesRepoAgents(), true, "session/new reads repo AGENTS.md");
    assert.match(first.result.seen.params._meta.antigravity.systemPrompt.append, /REPO_GUIDANCE/);
  }

  // Direct runtime flow: verify single-use probe reuse + fresh probe on second call & subdir.
  const beforeDirect = countProbes();
  const temp = mkdtempSync(join(tmpdir(), "agy-probe-reuse-"));
  t.after(() => rmSync(temp, { recursive: true, force: true }));
  const rt = await prepareRuntime({
    paths: setup.paths,
    home: setup.home,
    temporary: temp,
    credentials: setup.credentials,
    connect: (descriptor) => Connection.open(descriptor, { clientName: "cowboy-antigravity" }),
    agyPid: process.pid,
    node: process.execPath,
  });
  t.after(() => {
    rt.server.close();
    rt.connection.close();
  });
  assert.equal(countProbes(), beforeDirect + 1, "prepareRuntime runs readiness probe once");
  const p1 = await rt.projection(setup.virtual);
  assert.match(p1, /REPO_GUIDANCE/);
  assert.equal(countProbes(), beforeDirect + 1, "first projection at root reuses startup probe");
  await rt.projection(setup.virtual);
  assert.equal(countProbes(), beforeDirect + 2, "second projection at root runs a fresh probe");
  await rt.projection(join(setup.virtual, "sub"));
  assert.equal(countProbes(), beforeDirect + 3, "subdirectory projection probes fresh");
});

test("only the signed executor choice reaches the hook environment", () => {
  const env = { HOME: "/h", COWBOY_HOOK_EXECUTOR: "executor-v1" };
  assert.equal(agyEnvironment(env, "/rt").COWBOY_HOOK_EXECUTOR, undefined);
  assert.equal(agyEnvironment(env, "/rt", { executor: true }).COWBOY_HOOK_EXECUTOR, "executor-v1");
  assert.equal(agyEnvironment(env, "/rt", { managed: true }).COWBOY_HOOK_EXECUTOR, undefined);
});

test("split agy forwards only the scoped loopback HTTP CONNECT environment", () => {
  const proxy = "http://127.0.0.1:43111";
  const env = {
    HOME: "/h",
    HTTP_PROXY: proxy,
    HTTPS_PROXY: proxy,
    NO_PROXY: "127.0.0.1,localhost",
    NODE_USE_ENV_PROXY: "1",
    ALL_PROXY: "socks://host",
  };
  const result = agyEnvironment(env, "/rt", { direct: true });
  for (const name of ["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY", "NODE_USE_ENV_PROXY"]) {
    assert.equal(result[name], env[name]);
  }
  assert.equal(result.ALL_PROXY, undefined);
  for (const override of [
    { NODE_USE_ENV_PROXY: undefined },
    { HTTP_PROXY: "http://host:80", HTTPS_PROXY: "http://host:80" },
    { NO_PROXY: "*" },
  ]) {
    assert.equal(agyEnvironment({ ...env, ...override }, "/rt").HTTP_PROXY, undefined);
  }
  assert.equal(
    agyEnvironment({ HOME: "/h" }, "/rt", { native: true, realHome: "/home" }).HTTP_PROXY,
    undefined,
  );
});
