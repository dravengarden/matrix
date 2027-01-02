import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  AGENT_CALLS_PROMPT,
  agentApiConfiguration,
  agentCallsConfiguration,
  agentCallsPrompt,
  API_KEY_AUTH_REQUEST,
  applyAwaitedMcpServers,
  applyDefaultAuthRequest,
  AWAIT_MCP_SERVERS_ENV,
  awaitedMcpServerNames,
  DELEGATION_CONFIG_ARGS_ENV,
  DELEGATION_MEMORY_RECALL_ENV,
  DELEGATION_PROFILE_ENV,
  DELEGATION_PROFILE_FLAG,
  defaultAuthRequest,
  EXECUTOR_COMPACT_PROMPT,
  EXECUTOR_ROLE_PROMPT,
  main,
  MANAGED_PROFILE_FLAG,
  managedMcpOverrides,
  managedRuleViolations,
  parseDelegationConfigArguments,
  splitConfigurationArguments,
  userCodexConfig,
} from "./launch.mjs";
import { spawnSync } from "node:child_process";
import { chmodSync } from "node:fs";
import { fileURLToPath } from "node:url";
import {
  agentApiServerName,
  handleTurnStartMemory,
  injectedMcpServerNames,
  shouldSkipDelegationMemoryRecall,
} from "./memory.mjs";
import { formatObservationHeaders } from "./otel-headers.mjs";
import {
  CODEX_OBSERVATION_ENV,
  CODEX_OBSERVATION_HEADER,
  REFRESH_REFUSED_URL,
  codexObservationConfiguration,
  hasEnvDumpingNodeDebug,
  hasExplicitCodexOtelPolicy,
  parseObservationBinding,
  probeCodexOtelConfig,
  readBoundedRegularFile,
  resolveCodexObservation,
  tomlHasOtelPolicy,
} from "./otel-observation.mjs";
import { nativeMcpServerNames, nativeMcpServers } from "./memory.mjs";

test("Cowboy MCP follows native execution placement without copying credentials", () => {
  assert.deepEqual(agentApiConfiguration(), []);
  const remote = agentApiConfiguration({
    environmentId: "fixture-target",
    cwd: "/target/project",
    callContext: "/runtime/must-not-copy",
  });
  assert.match(remote[1], /environment_id="fixture-target"/);
  assert.match(remote[1], /cwd="\/target\/project"/);
  assert.match(remote[1], /env=\{COWBOY_CALL_CONTEXT=""\}/);
  assert.doesNotMatch(remote[1], /runtime\/must-not-copy|env_vars/);
  const local = agentApiConfiguration({ callContext: "/private/context" });
  assert.match(local[1], /env_vars=\["MATRIX_CALL_CONTEXT","COWBOY_CALL_CONTEXT"\]/);
  assert.doesNotMatch(local[1], /private\/context|environment_id/);
  assert.match(local[1], /command="cowboy",args=\["mcp"\]/);
  assert.throws(() => agentApiConfiguration({ environmentId: "target" }), /working directory/);
});

test("Cowboy MCP avoids native table merges with existing server configuration", () => {
  const args = agentApiConfiguration({
    environmentId: "target",
    cwd: "/project",
    servers: ["cowboy", "cowboy_session", "cowboy_session_2", "other"],
  });
  assert.deepEqual(args.slice(0, 2), ["-c", "mcp_servers.cowboy.enabled=false"]);
  assert.match(args[3], /^mcp_servers.matrix=\{/);
  assert.doesNotMatch(args.join(" "), /mcp_servers.other|\.url=|\.env=/);
  assert.deepEqual(agentApiConfiguration({ servers: ["cowboy"] }), []);
  const occupied = agentApiConfiguration({
    callContext: "/fixture/context",
    servers: ["matrix", "matrix_session", "matrix_session_2", "cowboy", "other"],
  });
  assert.deepEqual(occupied.slice(0, 4), [
    "-c",
    "mcp_servers.cowboy.enabled=false",
    "-c",
    "mcp_servers.matrix.enabled=false",
  ]);
  assert.match(occupied[5], /^mcp_servers.matrix_session_3=\{/);
  const fresh = agentApiConfiguration({ callContext: "/fixture/context" });
  assert.equal(fresh.length, 2, "no override tables for absent servers");
  assert.match(fresh[1], /^mcp_servers.matrix=\{/);
});

test("managed profile refuses sandbox-bypassing allow rules", () => {
  const home = mkdtempSync(join(tmpdir(), "codex-managed-"));
  const rules = join(home, "rules");
  mkdirSync(rules);
  writeFileSync(
    join(rules, "default.rules"),
    'prefix_rule(pattern=["git", "status"], decision="prompt")\n',
  );
  assert.deepEqual(managedRuleViolations([rules, join(home, "missing")]), []);
  writeFileSync(
    join(rules, "extra.rules"),
    'prefix_rule(pattern=["nix", "shell"], decision = "allow")\n',
  );
  assert.deepEqual(managedRuleViolations([rules]), [join(rules, "extra.rules")]);
});

test("managed profile disables every configured MCP server by exact name", () => {
  assert.deepEqual(managedMcpOverrides("[]"), []);
  assert.deepEqual(
    managedMcpOverrides(JSON.stringify([{ name: "chrome-devtools" }, { name: "matrix_2" }])),
    ["-c", "mcp_servers.chrome-devtools.enabled=false", "-c", "mcp_servers.matrix_2.enabled=false"],
  );
  assert.throws(() => managedMcpOverrides('[{"name":"a.b"}]'), /cannot disable/);
  assert.throws(() => managedMcpOverrides('{"servers":[]}'), /could not read/);
});

test("managed profile arguments keep validated configuration pairs", () => {
  const split = splitConfigurationArguments([
    "-c",
    "sandbox_mode=read-only",
    "-c",
    "features.hooks=false",
  ]);
  assert.deepEqual(split.configuration, [
    "-c",
    "sandbox_mode=read-only",
    "-c",
    "features.hooks=false",
  ]);
  assert.deepEqual(split.arguments, []);
});

test("ordinary sessions learn Cowboy calls without replacing user instructions", () => {
  const added = agentCallsConfiguration(["-c", "approval_policy=never"], "");
  assert.equal(added[0], "-c");
  assert.match(added[1], /^developer_instructions="/);
  // The value is a TOML basic string the native CLI parses back intact.
  assert.equal(JSON.parse(added[1].slice("developer_instructions=".length)), AGENT_CALLS_PROMPT);
  assert.match(AGENT_CALLS_PROMPT, /`matrix review`/);
  // Both services read this text, so it names only commands that both have.
  assert.doesNotMatch(AGENT_CALLS_PROMPT, /cowboy|matrix (claude|codex)/);
  // Reviews are opt-in, skipping is the default, and the always-on text is a
  // pointer rather than a manual.
  assert.match(AGENT_CALLS_PROMPT, /Skip it by default/);
  assert.match(
    AGENT_CALLS_PROMPT,
    /read-only second opinion.*when requested or opted in by project guidance/,
  );
  assert.doesNotMatch(AGENT_CALLS_PROMPT, /at most once per task|missed bug/);
  assert.match(AGENT_CALLS_PROMPT, /`skipped:` line, or if the command is missing, say nothing/);
  assert.match(AGENT_CALLS_PROMPT, /`matrix review --ask`/);
  assert.match(AGENT_CALLS_PROMPT, /Never run hidden `codex exec`, `codex review` or `claude -p`/);
  assert.ok(AGENT_CALLS_PROMPT.length < 900, AGENT_CALLS_PROMPT.length);
  assert.doesNotMatch(AGENT_CALLS_PROMPT, /capabilities|"schema"/);
  // The user's own developer instructions, or Cowboy's, are never replaced.
  assert.deepEqual(
    agentCallsConfiguration([], 'model = "x"\ndeveloper_instructions = "mine"\n'),
    [],
  );
  assert.deepEqual(agentCallsConfiguration(["-c", 'developer_instructions="cowboy"'], ""), []);
  // A commented-out key is not a setting.
  assert.equal(agentCallsConfiguration([], '# developer_instructions = "old"\n').length, 2);
});

test("the Review Plugin renders Codex's guidance with Claude as its peer", () => {
  const { guidance } = JSON.parse(
    readFileSync(new URL("../../review/contract.json", import.meta.url), "utf8"),
  );
  const prompt = agentCallsPrompt({
    schema: 1,
    calls: { profiles: [{ guidance }] },
  });
  assert.match(
    prompt,
    /Matrix MCP \(matrix_read, help:'calls'\); CLI fallback `matrix claude --help`/,
  );
  assert.match(prompt, /`cowboy claude --help`/);
  assert.doesNotMatch(prompt, /\{\{|cowboy codex/);
  assert.equal(
    prompt,
    guidance.replaceAll("{{peer_command}}", "claude").replaceAll("{{peer}}", "Claude"),
  );
  // One resident pointer line; the review policy is read on demand from
  // calls.capabilities().review_selection.
  assert.match(prompt, /Cross-provider asks, reviews and delegation/);
  assert.match(prompt, /Never run hidden `codex exec`, `codex review` or `claude -p`/);
  assert.doesNotMatch(prompt, /review_selection|risk:'high'|opus-max|sol-6-2-max/);
  assert.ok(prompt.length < 240, prompt.length);
  assert.equal(agentCallsPrompt(null), AGENT_CALLS_PROMPT);
  const added = agentCallsConfiguration([], "", prompt);
  assert.equal(JSON.parse(added[1].slice("developer_instructions=".length)), prompt);
});

test("only a projected API key selects the adapter's API-key login", () => {
  // A ChatGPT account, valid or expired, must reach ACP authRequired.
  assert.equal(defaultAuthRequest({}), undefined);
  assert.equal(defaultAuthRequest({ OPENAI_API_KEY: "  " }), undefined);
  assert.equal(defaultAuthRequest({ DEFAULT_AUTH_REQUEST: API_KEY_AUTH_REQUEST }), undefined);
  for (const name of ["OPENAI_API_KEY", "CODEX_API_KEY"]) {
    assert.equal(defaultAuthRequest({ [name]: "sk-fixture" }), API_KEY_AUTH_REQUEST);
  }
  assert.deepEqual(JSON.parse(API_KEY_AUTH_REQUEST), { methodId: "api-key" });
  // A request carrying its own key, or another method, is kept as declared.
  const inline = JSON.stringify({
    methodId: "api-key",
    _meta: { "api-key": { apiKey: "sk-inline" } },
  });
  assert.equal(defaultAuthRequest({ DEFAULT_AUTH_REQUEST: inline }), inline);
  const chatgpt = JSON.stringify({ methodId: "chat-gpt" });
  assert.equal(defaultAuthRequest({ DEFAULT_AUTH_REQUEST: chatgpt }), chatgpt);
  assert.throws(
    () => defaultAuthRequest({ DEFAULT_AUTH_REQUEST: "{" }),
    /Invalid default Codex authentication request/,
  );

  const chatgptAccount = { DEFAULT_AUTH_REQUEST: API_KEY_AUTH_REQUEST };
  applyDefaultAuthRequest(chatgptAccount);
  assert.equal("DEFAULT_AUTH_REQUEST" in chatgptAccount, false);
  const keyAccount = { OPENAI_API_KEY: "sk-fixture" };
  applyDefaultAuthRequest(keyAccount);
  assert.equal(keyAccount.DEFAULT_AUTH_REQUEST, API_KEY_AUTH_REQUEST);
});

test("the package no longer declares an unconditional API-key login", () => {
  const manifest = JSON.parse(readFileSync(new URL("../provider.json", import.meta.url), "utf8"));
  assert.equal("DEFAULT_AUTH_REQUEST" in manifest.runtime.environment, false);
  assert.deepEqual(manifest.authentication.environment_projection, {
    OPENAI_API_KEY: "api_key",
  });
});

test("the bridge identifies its injected MCP servers", () => {
  assert.equal(agentApiServerName([]), "matrix");
  assert.equal(agentApiServerName(["cowboy"]), "matrix");
  assert.equal(agentApiServerName(["matrix"]), "matrix_session");
  assert.equal(
    agentApiServerName(["cowboy", "matrix", "matrix_session", "matrix_session_2"]),
    "matrix_session_3",
  );
  const zion = {
    server: "zion",
    tools: ["memory_search"],
    enableTools: true,
  };
  const listed = [];
  const listServers = () => {
    listed.push(true);
    return ["cowboy", "chrome-devtools"];
  };
  assert.deepEqual(injectedMcpServerNames({ cowboy: true, memory: zion, listServers }), [
    "matrix",
    "zion",
  ]);
  // Zion recall without enabled tools injects no memory MCP server.
  assert.deepEqual(
    injectedMcpServerNames({
      cowboy: true,
      memory: { ...zion, enableTools: false },
      listServers: () => [],
    }),
    ["matrix"],
  );
  listed.length = 0;
  assert.deepEqual(injectedMcpServerNames({ cowboy: false, memory: zion, listServers }), ["zion"]);
  assert.deepEqual(injectedMcpServerNames({ cowboy: false, memory: null, listServers }), []);
  assert.equal(listed.length, 0, "only core MCP naming lists native servers");
  assert.doesNotMatch(
    JSON.stringify(injectedMcpServerNames({ cowboy: true, memory: null, listServers })),
    /chrome-devtools/,
  );

  const environment = { [AWAIT_MCP_SERVERS_ENV]: '["stale"]' };
  applyAwaitedMcpServers([], environment);
  assert.equal(AWAIT_MCP_SERVERS_ENV in environment, false);
  applyAwaitedMcpServers(["cowboy", "matrix"], environment);
  assert.deepEqual(JSON.parse(environment[AWAIT_MCP_SERVERS_ENV]), ["cowboy", "matrix"]);
});

test("ordinary startup awaits enabled configured and injected servers", () => {
  const native = [
    { name: "chrome-devtools", enabled: true },
    { name: "openaiDeveloperDocs", enabled: true },
    { name: "disabled", enabled: false },
    { name: "overridden", enabled: true },
    { name: "a.b", enabled: true },
    { name: "cowboy", enabled: true },
  ];
  const configuration = ["-c", "mcp_servers.overridden.enabled=false"];
  assert.deepEqual(
    awaitedMcpServerNames(
      native,
      configuration,
      ["cowboy_session", "matrix", "binding", "a.b", "matrix"],
      true,
    ),
    ["chrome-devtools", "openaiDeveloperDocs", "cowboy_session", "matrix", "binding"],
  );
  assert.deepEqual(awaitedMcpServerNames(native, configuration, [], false), [
    "chrome-devtools",
    "openaiDeveloperDocs",
    "cowboy",
  ]);
  assert.deepEqual(awaitedMcpServerNames([], [], [], false), []);
});

test("Zion startup does not disable an independent Matrix control-plane server", () => {
  const native = [
    { name: "matrix", enabled: true },
    { name: "zion", enabled: true },
    { name: "other", enabled: true },
  ];
  const memory = { server: "zion", enableTools: true };
  const injected = injectedMcpServerNames({ cowboy: false, memory });
  assert.deepEqual(awaitedMcpServerNames(native, [], injected, false), ["matrix", "zion", "other"]);
  const both = injectedMcpServerNames({
    cowboy: true,
    memory,
    listServers: () => ["cowboy"],
  });
  assert.deepEqual(both, ["matrix", "zion"]);
  assert.deepEqual(
    awaitedMcpServerNames([{ name: "cowboy", enabled: true }], [], both, true),
    both,
  );
});

test("Cowboy core MCP uses the verified CLI alongside binding servers", () => {
  const args = agentApiConfiguration({
    environmentId: "target",
    cwd: "/project",
    command: "/nix/store/cli/bin/cowboy",
  });
  assert.match(args[1], /command="\/nix\/store\/cli\/bin\/cowboy"/);
});

test("codex manifest opts into signed request observation binding", () => {
  const manifest = JSON.parse(readFileSync(new URL("../provider.json", import.meta.url), "utf8"));
  assert.equal(manifest.runtime.environment[CODEX_OBSERVATION_ENV], "codex-otlp-http-v1");
});

test("parseObservationBinding accepts only valid loopback v1 bindings", () => {
  const valid = JSON.stringify({
    schema: 1,
    logs_endpoint: "http://127.0.0.1:4318/v1/logs",
    header_name: CODEX_OBSERVATION_HEADER,
    header_value: "secret-token-123",
  });
  const parsed = parseObservationBinding(valid);
  assert.deepEqual(parsed, {
    schema: 1,
    logs_endpoint: "http://127.0.0.1:4318/v1/logs",
    header_name: CODEX_OBSERVATION_HEADER,
    header_value: "secret-token-123",
  });
  for (const bad of [
    "",
    "{",
    JSON.stringify({
      schema: 2,
      logs_endpoint: "http://127.0.0.1:4318/v1/logs",
      header_name: CODEX_OBSERVATION_HEADER,
      header_value: "x",
    }),
    JSON.stringify({
      schema: 1,
      logs_endpoint: "https://example.com/v1/logs",
      header_name: CODEX_OBSERVATION_HEADER,
      header_value: "x",
    }),
    JSON.stringify({
      schema: 1,
      logs_endpoint: "http://127.0.0.1:4318/v1/traces",
      header_name: CODEX_OBSERVATION_HEADER,
      header_value: "x",
    }),
    JSON.stringify({
      schema: 1,
      logs_endpoint: "http://127.0.0.1:4318/v1/logs?q=1",
      header_name: CODEX_OBSERVATION_HEADER,
      header_value: "x",
    }),
    JSON.stringify({
      schema: 1,
      logs_endpoint: "http://127.0.0.1:4318/v1/logs",
      header_name: "authorization",
      header_value: "x",
    }),
    JSON.stringify({
      schema: 1,
      logs_endpoint: "http://127.0.0.1:4318/v1/logs",
      header_name: CODEX_OBSERVATION_HEADER,
      header_value: "bad\nvalue",
    }),
  ]) {
    assert.equal(parseObservationBinding(bad), null, bad);
  }
});

test("codex observation respects explicit user/project/managed OTel policies and fails closed", async () => {
  const root = mkdtempSync(join(tmpdir(), "codex-otel-test-"));
  const home = join(root, "home");
  const cleanProject = join(root, "clean-proj");
  const policyProject = join(root, "policy-proj");
  mkdirSync(home, { recursive: true });
  mkdirSync(join(cleanProject, ".git"), { recursive: true });
  mkdirSync(join(policyProject, ".git"), { recursive: true });
  mkdirSync(join(policyProject, ".codex"), { recursive: true });
  writeFileSync(join(policyProject, ".codex", "config.toml"), '[otel]\nexporter = "none"\n');
  const helper = join(root, "codex-otel-headers");
  writeFileSync(helper, "#!/bin/sh\nexit 0\n");
  chmodSync(helper, 0o755);

  const bindingRaw = JSON.stringify({
    schema: 1,
    logs_endpoint: "http://127.0.0.1:51234/v1/logs",
    header_name: CODEX_OBSERVATION_HEADER,
    header_value: "super-secret-value",
  });
  const baseEnv = {
    HOME: root,
    CODEX_HOME: home,
    [CODEX_OBSERVATION_ENV]: bindingRaw,
  };
  const emptyProbe = async () => ({ config: {}, origins: {}, layers: [], requirements: {} });

  // Clean environment attaches exporter via headers_helper with zero secrets in argv.
  const attached = await resolveCodexObservation({
    codexPath: "/exact/codex",
    configuration: ["-c", "approval_policy=never"],
    cwd: cleanProject,
    env: baseEnv,
    helperPath: helper,
    probeConfig: emptyProbe,
  });
  assert.equal(attached.keepEnv, true);
  assert.ok(attached.args.length >= 6);
  assert.doesNotMatch(attached.args.join(" "), /super-secret-value/);
  assert.ok(attached.args.includes("otel.log_user_prompt=false"));
  assert.ok(attached.args.includes("otel.log_agent_responses=false"));
  assert.ok(attached.args.includes("otel.log_sse_deltas=false"));
  // Every -c pair matches codex-acp's strict configuration regex.
  const validated = splitConfigurationArguments(attached.args);
  assert.deepEqual(validated.arguments, []);

  // Project `.codex/config.toml` declaring `[otel] exporter = "none"` declines.
  const declinedProject = await resolveCodexObservation({
    codexPath: "/exact/codex",
    configuration: [],
    cwd: policyProject,
    env: baseEnv,
    helperPath: helper,
    probeConfig: emptyProbe,
  });
  assert.deepEqual(declinedProject, { args: [], keepEnv: false });

  // Effective managed requirements or user config exporter declines.
  assert.equal(
    await hasExplicitCodexOtelPolicy({
      codexPath: "/exact/codex",
      cwd: cleanProject,
      env: baseEnv,
      probeConfig: async () => ({
        config: { otel: { exporter: "none" } },
        origins: {},
        layers: [],
        requirements: {},
      }),
    }),
    true,
  );
  assert.equal(
    await hasExplicitCodexOtelPolicy({
      codexPath: "/exact/codex",
      cwd: cleanProject,
      env: baseEnv,
      probeConfig: async () => ({
        config: {},
        origins: {},
        layers: [],
        requirements: { otel: { headers_helper: "/opt/corp/helper" } },
      }),
    }),
    true,
  );
  // Probe failure fails closed.
  assert.equal(
    await hasExplicitCodexOtelPolicy({
      codexPath: "/exact/codex",
      cwd: cleanProject,
      env: baseEnv,
      probeConfig: async () => null,
    }),
    true,
  );
  // Explicit `-c otel.*` or `OTEL_*` env declines.
  assert.equal(
    await hasExplicitCodexOtelPolicy({
      codexPath: "/exact/codex",
      configuration: ["-c", 'otel.exporter="none"'],
      cwd: cleanProject,
      env: baseEnv,
      probeConfig: emptyProbe,
    }),
    true,
  );
  assert.equal(
    await hasExplicitCodexOtelPolicy({
      codexPath: "/exact/codex",
      cwd: cleanProject,
      env: { ...baseEnv, OTEL_EXPORTER_OTLP_ENDPOINT: "http://127.0.0.1:4318" },
      probeConfig: emptyProbe,
    }),
    true,
  );
  // Commented-out TOML does not count as an OTel policy.
  assert.equal(tomlHasOtelPolicy('# [otel]\n# exporter = "none"\nmodel = "gpt-6.2-sol"\n'), false);
  assert.equal(tomlHasOtelPolicy('[otel]\nexporter = "none"\n'), true);

  // Dynamic headers helper emits exact JSON header map from env without disk/argv secrets.
  assert.deepEqual(JSON.parse(formatObservationHeaders(baseEnv)), {
    [CODEX_OBSERVATION_HEADER]: "super-secret-value",
  });
  const helperScript = fileURLToPath(new URL("./otel-headers.mjs", import.meta.url));
  const res = spawnSync(process.execPath, [helperScript], {
    env: { PATH: process.env.PATH, [CODEX_OBSERVATION_ENV]: bindingRaw },
    encoding: "utf8",
  });
  assert.equal(res.status, 0);
  assert.deepEqual(JSON.parse(res.stdout), {
    [CODEX_OBSERVATION_HEADER]: "super-secret-value",
  });
  assert.throws(
    () =>
      codexObservationConfiguration({
        binding: parseObservationBinding(bindingRaw),
        helperPath: "relative",
      }),
    /absolute/,
  );
});

test("codex OTLP observation handles inline/quoted/malformed TOML, FIFOs, NODE_DEBUG, split execution, and malformed probe replies", async () => {
  assert.equal(tomlHasOtelPolicy('otel = { exporter = "none" }\n'), true);
  assert.equal(tomlHasOtelPolicy('["otel"]\nexporter = "none"\n'), true);
  assert.equal(tomlHasOtelPolicy("['otel']\nheaders_helper = '/bin/true'\n"), true);
  assert.equal(tomlHasOtelPolicy('["otel"."exporter"]\nendpoint = "http://x"\n'), true);
  assert.equal(
    tomlHasOtelPolicy('model = "gpt-6.2-sol"\n[otel]\nlog_user_prompt = false\n'),
    false,
  );
  assert.equal(tomlHasOtelPolicy('otel = { exporter = "unterminated\n'), true);
  assert.equal(tomlHasOtelPolicy("[broken\n"), true);

  assert.equal(hasEnvDumpingNodeDebug({}), false);
  assert.equal(hasEnvDumpingNodeDebug({ NODE_DEBUG: "child_process" }), true);
  assert.equal(hasEnvDumpingNodeDebug({ NODE_DEBUG_NATIVE: "http" }), true);

  const dir = mkdtempSync(join(tmpdir(), "codex-otel-hardening-"));
  try {
    const helper = join(dir, "codex-otel-headers");
    writeFileSync(helper, "#!/bin/sh\n", { mode: 0o755 });
    const home = join(dir, "home");
    const project = join(dir, "project");
    mkdirSync(join(project, ".codex"), { recursive: true });
    mkdirSync(home, { recursive: true });
    const validBinding = JSON.stringify({
      schema: 1,
      logs_endpoint: "http://127.0.0.1:4318/v1/logs",
      header_name: CODEX_OBSERVATION_HEADER,
      header_value: "secret-token-xyz",
    });
    const cleanProbe = async () => ({ config: {}, origins: {}, layers: [], requirements: null });

    const withDebug = await resolveCodexObservation({
      codexPath: "/usr/bin/codex",
      cwd: project,
      env: { CODEX_HOME: home, NODE_DEBUG: "child_process" },
      rawBinding: validBinding,
      helperPath: helper,
      probeConfig: cleanProbe,
    });
    assert.deepEqual(withDebug, { args: [], keepEnv: false });

    const splitLaunch = {
      codexPath: "/usr/bin/codex",
      configuration: ["-c", "approval_policy=never"],
      cwd: project,
      env: { CODEX_HOME: home, COWBOY_EXECUTION_DESCRIPTOR: "/tmp/exec.json" },
      rawBinding: validBinding,
      helperPath: helper,
      probeConfig: cleanProbe,
    };
    let probeArgs;
    const withExec = await resolveCodexObservation({
      ...splitLaunch,
      probeConfig: async (...args) => {
        probeArgs = args;
        return cleanProbe();
      },
    });
    assert.deepEqual(withExec, {
      args: codexObservationConfiguration({
        binding: parseObservationBinding(validBinding),
        helperPath: helper,
      }),
      keepEnv: true,
    });
    assert.deepEqual(probeArgs, [
      splitLaunch.codexPath,
      splitLaunch.cwd,
      splitLaunch.env,
      5000,
      splitLaunch.configuration,
    ]);

    const declined = { args: [], keepEnv: false };
    for (const extraEnv of [
      { NODE_DEBUG: "child_process" },
      { NODE_DEBUG_NATIVE: "http" },
      { OTEL_EXPORTER_OTLP_ENDPOINT: "http://127.0.0.1:4318" },
    ]) {
      assert.deepEqual(
        await resolveCodexObservation({
          ...splitLaunch,
          env: { ...splitLaunch.env, ...extraEnv },
        }),
        declined,
      );
    }
    assert.deepEqual(
      await resolveCodexObservation({
        ...splitLaunch,
        configuration: ["-c", 'otel.exporter="none"'],
      }),
      declined,
    );
    for (const configFile of [join(home, "config.toml"), join(project, ".codex", "config.toml")]) {
      writeFileSync(configFile, '[otel]\nexporter = "none"\n');
      assert.deepEqual(await resolveCodexObservation(splitLaunch), declined);
      rmSync(configFile);
    }
    assert.deepEqual(
      await resolveCodexObservation({
        ...splitLaunch,
        probeConfig: async () => {
          throw new Error("config probe failed");
        },
      }),
      declined,
    );
    assert.deepEqual(
      await resolveCodexObservation({
        ...splitLaunch,
        probeConfig: async () => ({
          config: {},
          origins: {},
          layers: [],
          requirements: { otel: { exporter: "none" } },
        }),
      }),
      declined,
    );

    for (const bad of [
      null,
      {},
      { config: null, requirements: null },
      { config: {} },
      { config: {}, requirements: "bad" },
      { config: {}, origins: "bad", requirements: null },
      { config: {}, layers: "bad", requirements: null },
    ]) {
      const res = await resolveCodexObservation({
        codexPath: "/usr/bin/codex",
        cwd: project,
        env: { CODEX_HOME: home },
        rawBinding: validBinding,
        helperPath: helper,
        probeConfig: async () => bad,
      });
      assert.deepEqual(res, { args: [], keepEnv: false });
    }

    const bigConfig = join(project, ".codex", "config.toml");
    writeFileSync(bigConfig, "# " + "a".repeat(300 * 1024) + "\n");
    assert.equal(readBoundedRegularFile(bigConfig).status, "unreadable");
    assert.equal(
      await hasExplicitCodexOtelPolicy({
        codexPath: "/usr/bin/codex",
        cwd: project,
        env: { CODEX_HOME: home },
        probeConfig: cleanProbe,
      }),
      true,
    );

    rmSync(bigConfig);
    const fifoRes = spawnSync("mkfifo", [bigConfig]);
    if (fifoRes.status === 0) {
      assert.equal(readBoundedRegularFile(bigConfig).status, "unreadable");
      assert.equal(
        await hasExplicitCodexOtelPolicy({
          codexPath: "/usr/bin/codex",
          cwd: project,
          env: { CODEX_HOME: home },
          probeConfig: cleanProbe,
        }),
        true,
      );
    }
    rmSync(bigConfig, { force: true });

    const fakeCodex = join(dir, "fake-codex.mjs");
    writeFileSync(
      fakeCodex,
      `#!${process.execPath}
import readline from "node:readline";
const rl = readline.createInterface({ input: process.stdin });
const mode = process.env.FAKE_PROBE_MODE || "ok";
rl.on("line", (line) => {
  const msg = JSON.parse(line);
  if (msg.id === 1) {
    if (process.env.CODEX_REFRESH_TOKEN_URL_OVERRIDE !== ${JSON.stringify(REFRESH_REFUSED_URL)}) {
      process.exit(2);
    }
    if (!process.argv.includes("approval_policy=never")) {
      process.exit(3);
    }
    process.stdout.write(JSON.stringify({ id: 1, result: { ok: true } }) + "\\n");
  } else if (msg.id === 2) {
    if (mode === "null_frame") {
      process.stdout.write("null\\n");
      return;
    }
    if (mode === "null_result") {
      process.stdout.write(JSON.stringify({ id: 2, result: null }) + "\\n");
      return;
    }
    process.stdout.write(JSON.stringify({ id: 2, result: { config: {}, origins: {}, layers: [] } }) + "\\n");
  } else if (msg.id === 3) {
    if (mode === "missing_requirements") {
      process.stdout.write(JSON.stringify({ id: 3, result: {} }) + "\\n");
      return;
    }
    process.stdout.write(JSON.stringify({ id: 3, result: { requirements: null } }) + "\\n");
  }
});
`,
      { mode: 0o755 },
    );
    const ok = await probeCodexOtelConfig(
      fakeCodex,
      project,
      { ...process.env, FAKE_PROBE_MODE: "ok" },
      3000,
      ["-c", "approval_policy=never"],
    );
    assert.deepEqual(ok, { config: {}, origins: {}, layers: [], requirements: null });
    for (const mode of ["null_frame", "null_result", "missing_requirements"]) {
      const bad = await probeCodexOtelConfig(
        fakeCodex,
        project,
        { ...process.env, FAKE_PROBE_MODE: mode },
        3000,
        ["-c", "approval_policy=never"],
      );
      assert.equal(bad, null, `expected probe to fail closed on ${mode}`);
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("codex OTLP round-2 hardening: strict TOML scalars/duplicates, ordered probe layers, bounded userCodexConfig, and credential-free mcp list", async () => {
  // Invalid bare scalars and duplicate keys/tables fail closed
  assert.equal(tomlHasOtelPolicy("x = nope\n"), true);
  assert.equal(tomlHasOtelPolicy('model = "a"\nmodel = "b"\n'), true);
  assert.equal(tomlHasOtelPolicy("[a]\nx = 1\n[a]\ny = 2\n"), true);
  assert.equal(tomlHasOtelPolicy("count = 42\nenabled = true\nratio = 0.5\n"), false);

  const dir = mkdtempSync(join(tmpdir(), "codex-otel-r2-"));
  try {
    // userCodexConfig refuses oversized and FIFO files without hanging
    const bigHome = join(dir, "big-home");
    mkdirSync(bigHome, { recursive: true });
    writeFileSync(join(bigHome, "config.toml"), "# " + "z".repeat(300 * 1024) + "\n");
    assert.deepEqual(userCodexConfig({ CODEX_HOME: bigHome }), { status: "unreadable", text: "" });

    const fifoHome = join(dir, "fifo-home");
    mkdirSync(fifoHome, { recursive: true });
    const fifoPath = join(fifoHome, "config.toml");
    if (spawnSync("mkfifo", [fifoPath]).status === 0) {
      assert.deepEqual(userCodexConfig({ CODEX_HOME: fifoHome }), {
        status: "unreadable",
        text: "",
      });
    }

    // nativeMcpServerNames strips COWBOY_PRIVATE_CODEX_REQUEST_OBSERVATION and -c otel.* overrides
    const fakeMcp = join(dir, "fake-mcp.mjs");
    writeFileSync(
      fakeMcp,
      `#!${process.execPath}
if (process.env.COWBOY_PRIVATE_CODEX_REQUEST_OBSERVATION) process.exit(11);
if (process.argv.some((a) => a.startsWith("otel."))) process.exit(12);
process.stdout.write(JSON.stringify([{ name: "srv1" }, { name: "srv2", enabled: false }]));
`,
      { mode: 0o755 },
    );
    const prevObs = process.env[CODEX_OBSERVATION_ENV];
    process.env[CODEX_OBSERVATION_ENV] = "secret-must-not-leak";
    try {
      const names = nativeMcpServerNames(fakeMcp, [
        "-c",
        'otel.exporter={"otlp-http"={endpoint="http://127.0.0.1:9/v1/logs"}}',
        "-c",
        "approval_policy=never",
      ]);
      assert.deepEqual(names, ["srv1", "srv2"]);
      assert.deepEqual(nativeMcpServers(fakeMcp, []), [
        { name: "srv1", enabled: true },
        { name: "srv2", enabled: false },
      ]);
    } finally {
      if (prevObs === undefined) delete process.env[CODEX_OBSERVATION_ENV];
      else process.env[CODEX_OBSERVATION_ENV] = prevObs;
    }

    // Probe rejects misordered id=2 before initialize, omitted origins/layers, and malformed layer entries
    const fakeProbe = join(dir, "fake-probe-r2.mjs");
    writeFileSync(
      fakeProbe,
      `#!${process.execPath}
import readline from "node:readline";
const rl = readline.createInterface({ input: process.stdin });
const mode = process.env.FAKE_R2_MODE;
rl.on("line", (line) => {
  const msg = JSON.parse(line);
  if (msg.id === 1) {
    if (mode === "out_of_order") {
      process.stdout.write(JSON.stringify({ id: 2, result: { config: {}, origins: {}, layers: [] } }) + "\\n");
      process.stdout.write(JSON.stringify({ id: 3, result: { requirements: null } }) + "\\n");
      return;
    }
    process.stdout.write(JSON.stringify({ id: 1, result: { ok: true } }) + "\\n");
  } else if (msg.id === 2) {
    if (mode === "missing_origins") {
      process.stdout.write(JSON.stringify({ id: 2, result: { config: {}, layers: [] } }) + "\\n");
    } else if (mode === "missing_layers") {
      process.stdout.write(JSON.stringify({ id: 2, result: { config: {}, origins: {} } }) + "\\n");
    } else if (mode === "bad_layer") {
      process.stdout.write(JSON.stringify({ id: 2, result: { config: {}, origins: {}, layers: ["bad"] } }) + "\\n");
    }
  } else if (msg.id === 3) {
    process.stdout.write(JSON.stringify({ id: 3, result: { requirements: null } }) + "\\n");
  }
});
`,
      { mode: 0o755 },
    );
    for (const mode of ["out_of_order", "missing_origins", "missing_layers", "bad_layer"]) {
      const res = await probeCodexOtelConfig(
        fakeProbe,
        dir,
        { ...process.env, FAKE_R2_MODE: mode },
        2000,
      );
      assert.equal(res, null, `expected fail-closed null for ${mode}`);
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("codex OTLP round-3 hardening: scalar-then-table conflict, impossible dates, empty layer objects, and O(input) long table headers", async () => {
  assert.equal(tomlHasOtelPolicy("a = 1\n[a]\nb = 2\n"), true);
  assert.equal(tomlHasOtelPolicy("d = 2026-02-30\n"), true);
  assert.equal(tomlHasOtelPolicy("d = 2026-02-28\n"), false);
  // Long table header with many keys must stay fast and bounded
  const longHeader =
    `[${"a".repeat(500)}]\n` + Array.from({ length: 200 }, (_, i) => `k${i} = ${i}\n`).join("");
  assert.equal(tomlHasOtelPolicy(longHeader), false);

  // Empty/incomplete layer object in config/read must fail closed
  const dir = mkdtempSync(join(tmpdir(), "codex-otel-r3-"));
  try {
    const home = join(dir, "home");
    mkdirSync(home, { recursive: true });
    assert.equal(
      await hasExplicitCodexOtelPolicy({
        codexPath: "/usr/bin/codex",
        cwd: dir,
        env: { CODEX_HOME: home },
        probeConfig: async () => ({ config: {}, origins: {}, layers: [{}], requirements: null }),
      }),
      true,
    );
    assert.equal(
      await hasExplicitCodexOtelPolicy({
        codexPath: "/usr/bin/codex",
        cwd: dir,
        env: { CODEX_HOME: home },
        probeConfig: async () => ({
          config: {},
          origins: {},
          layers: [{ name: { type: "user", file: "relative/config.toml" }, config: {} }],
          requirements: null,
        }),
      }),
      true,
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("codex manifest declares signed delegation_profiles.executor_v1 without disabling hooks or plugins", () => {
  const manifest = JSON.parse(readFileSync(new URL("../provider.json", import.meta.url), "utf8"));
  const profile = manifest.runtime.delegation_profiles?.executor_v1;
  assert.ok(profile, "expected runtime.delegation_profiles.executor_v1");
  assert.equal(profile.arguments[0], DELEGATION_PROFILE_FLAG);
  const split = splitConfigurationArguments(profile.arguments.slice(1));
  assert.deepEqual(split.arguments, []);
  for (const arg of manifest.runtime.arguments) {
    assert.ok(split.configuration.includes(arg), `missing ordinary argument ${arg}`);
  }
  for (const expected of [
    "agents.enabled=false",
    "features.apps=false",
    "features.browser_use=false",
    "features.computer_use=false",
    "features.in_app_browser=false",
    "features.in_app_chat=false",
    "features.in_app_dictation=false",
    "features.in_app_local_automation=false",
    "features.in_app_voice=false",
    "features.image_generation=false",
    "tools.experimental_request_user_input.enabled=false",
    "features.tool_suggest=false",
    "features.daemon_updates=false",
    "notify=[]",
    "memories.generate_memories=false",
    "memories.use_memories=false",
  ]) {
    assert.ok(split.configuration.includes(expected), `missing ${expected}`);
  }
  assert.ok(
    !manifest.runtime.arguments.includes("tools.experimental_request_user_input.enabled=false"),
  );
  for (const managed of Object.values(manifest.runtime.managed_profiles)) {
    assert.ok(!managed.arguments.includes("tools.experimental_request_user_input.enabled=false"));
  }
  const joined = profile.arguments.join(" ");
  assert.doesNotMatch(joined, /features\.hooks|features\.plugins|skip_host_skill_discovery/);
});

test("parseDelegationConfigArguments enforces closed web_search and service_tier allowlist", () => {
  assert.deepEqual(parseDelegationConfigArguments(undefined), []);
  assert.deepEqual(parseDelegationConfigArguments(""), []);
  assert.deepEqual(parseDelegationConfigArguments("[]"), []);

  for (const valid of [
    'web_search="disabled"',
    'web_search="cached"',
    'web_search="live"',
    'service_tier="fast"',
    'service_tier="flex"',
  ]) {
    assert.deepEqual(parseDelegationConfigArguments(JSON.stringify(["-c", valid])), ["-c", valid]);
  }
  const combined = ["-c", 'web_search="cached"', "-c", 'service_tier="flex"'];
  assert.deepEqual(parseDelegationConfigArguments(JSON.stringify(combined)), combined);

  for (const invalid of [
    null,
    123,
    "{",
    "{}",
    '"-c"',
    "null",
    JSON.stringify(["-c"]),
    JSON.stringify(["-c", 'web_search="disabled"', "-c"]),
    JSON.stringify(["--config", 'web_search="disabled"']),
    JSON.stringify(["-x", 'web_search="disabled"']),
    JSON.stringify(["-c", "web_search=disabled"]),
    JSON.stringify(["-c", 'web_search="other"']),
    JSON.stringify(["-c", 'service_tier="standard"']),
    JSON.stringify(["-c", 'sandbox_mode="read-only"']),
    JSON.stringify(["-c", 'compact_prompt="custom"']),
    JSON.stringify(["-c", `compact_prompt=${JSON.stringify(EXECUTOR_COMPACT_PROMPT)}`]),
    JSON.stringify(["-c", 'web_search="disabled"\n']),
    JSON.stringify(["-c", 42]),
  ]) {
    assert.throws(
      () => parseDelegationConfigArguments(invalid),
      /delegation configuration argument/i,
      `expected rejection for ${String(invalid)}`,
    );
  }
});

test("shouldSkipDelegationMemoryRecall skips under executor-v1 unless explicitly opted in", () => {
  assert.equal(shouldSkipDelegationMemoryRecall({ [DELEGATION_PROFILE_ENV]: "executor-v1" }), true);
  assert.equal(
    shouldSkipDelegationMemoryRecall({
      [DELEGATION_PROFILE_ENV]: "executor-v1",
      [DELEGATION_MEMORY_RECALL_ENV]: "",
    }),
    true,
  );
  assert.equal(
    shouldSkipDelegationMemoryRecall({
      [DELEGATION_PROFILE_ENV]: "executor-v1",
      [DELEGATION_MEMORY_RECALL_ENV]: "0",
    }),
    true,
  );
  assert.equal(
    shouldSkipDelegationMemoryRecall({
      [DELEGATION_PROFILE_ENV]: "executor-v1",
      [DELEGATION_MEMORY_RECALL_ENV]: "1",
    }),
    false,
  );
  assert.equal(shouldSkipDelegationMemoryRecall({}), false);
  assert.equal(
    shouldSkipDelegationMemoryRecall({ [DELEGATION_PROFILE_ENV]: "other-profile" }),
    false,
  );
  assert.equal(shouldSkipDelegationMemoryRecall({ [DELEGATION_MEMORY_RECALL_ENV]: "0" }), false);
});

test("main handles executor-v1 delegation launch and strips inherited delegation env on ordinary launch", async () => {
  const dir = mkdtempSync(join(tmpdir(), "codex-delegation-launch-"));
  const home = join(dir, "home");
  mkdirSync(home, { recursive: true });
  const fakeCodex = join(dir, "fake-codex.mjs");
  writeFileSync(
    fakeCodex,
    `#!${process.execPath}
if (process.env.${DELEGATION_CONFIG_ARGS_ENV} !== undefined) process.exit(21);
process.stdout.write("[]");
`,
    { mode: 0o755 },
  );

  const savedArgv = [...process.argv];
  const touchedKeys = [
    "CODEX_PATH",
    "CODEX_HOME",
    "COWBOY_SESSION_EXTENSIONS",
    "COWBOY_CODEX_PROMPT_SUGGESTIONS",
    "COWBOY_PRIVATE_CODEX_ARGUMENTS",
    "COWBOY_PRIVATE_CODEX_EXECUTABLE",
    "COWBOY_PRIVATE_CODEX_BRIDGE",
    "COWBOY_PRIVATE_CODEX_MCP_NAMES",
    "COWBOY_PRIVATE_MANAGED_PROFILE",
    "COWBOY_EXECUTION_DESCRIPTOR",
    "COWBOY_CALL_CONTEXT",
    "MATRIX_CALL_CONTEXT",
    "DEFAULT_AUTH_REQUEST",
    AWAIT_MCP_SERVERS_ENV,
    CODEX_OBSERVATION_ENV,
    DELEGATION_PROFILE_ENV,
    DELEGATION_CONFIG_ARGS_ENV,
    DELEGATION_MEMORY_RECALL_ENV,
  ];
  const savedEnv = Object.fromEntries(touchedKeys.map((key) => [key, process.env[key]]));

  const resetEnv = () => {
    for (const key of touchedKeys) delete process.env[key];
    process.env.CODEX_PATH = fakeCodex;
    process.env.CODEX_HOME = home;
    process.env.COWBOY_SESSION_EXTENSIONS = "disabled";
  };

  try {
    // Delegated launch strips flag, injects EXECUTOR_ROLE_PROMPT, removes prompt suggestions,
    // appends allowlisted delegation config args, and stays on the ordinary launch path.
    resetEnv();
    process.env.COWBOY_CODEX_PROMPT_SUGGESTIONS = "1";
    process.env.MATRIX_CALL_CONTEXT = "/tmp/delegated-ctx";
    process.env[DELEGATION_MEMORY_RECALL_ENV] = "1";
    process.env[DELEGATION_CONFIG_ARGS_ENV] = JSON.stringify([
      "-c",
      'web_search="disabled"',
      "-c",
      'service_tier="fast"',
    ]);
    let loadedUpstream = null;
    await main(
      [
        DELEGATION_PROFILE_FLAG,
        "-c",
        "approval_policy=never",
        "-c",
        "sandbox_mode=danger-full-access",
        "-c",
        "tools.experimental_request_user_input.enabled=false",
        "--forwarded-arg",
      ],
      {
        loadUpstream: async (path) => {
          loadedUpstream = path;
        },
      },
    );
    assert.ok(loadedUpstream?.endsWith("@agentclientprotocol/codex-acp/dist/index.js"));
    assert.deepEqual(process.argv.slice(2), ["--forwarded-arg"]);
    assert.equal(process.env[DELEGATION_PROFILE_ENV], "executor-v1");
    assert.equal(process.env.COWBOY_CODEX_PROMPT_SUGGESTIONS, undefined);
    assert.equal(process.env[DELEGATION_CONFIG_ARGS_ENV], undefined);
    assert.equal(process.env[DELEGATION_MEMORY_RECALL_ENV], "1");
    assert.equal(process.env.COWBOY_PRIVATE_MANAGED_PROFILE, undefined);
    assert.ok(process.env.COWBOY_PRIVATE_CODEX_BRIDGE, "delegated launch keeps ordinary bridge");
    const delegatedArgs = JSON.parse(process.env.COWBOY_PRIVATE_CODEX_ARGUMENTS);
    assert.ok(delegatedArgs.includes("approval_policy=never"));
    assert.ok(delegatedArgs.includes("tools.experimental_request_user_input.enabled=false"));
    assert.ok(delegatedArgs.includes('web_search="disabled"'));
    assert.ok(delegatedArgs.includes('service_tier="fast"'));
    assert.ok(
      delegatedArgs.includes(`developer_instructions=${JSON.stringify(EXECUTOR_ROLE_PROMPT)}`),
    );
    const compactArg = `compact_prompt=${JSON.stringify(EXECUTOR_COMPACT_PROMPT)}`;
    const compactIdx = delegatedArgs.indexOf(compactArg);
    assert.ok(compactIdx > 0 && delegatedArgs[compactIdx - 1] === "-c");
    assert.equal(
      JSON.parse(delegatedArgs[compactIdx].slice("compact_prompt=".length)),
      EXECUTOR_COMPACT_PROMPT,
    );
    assert.equal(
      delegatedArgs.includes(`developer_instructions=${JSON.stringify(AGENT_CALLS_PROMPT)}`),
      false,
    );

    // Delegated launch fails closed on disallowed delegation config args.
    resetEnv();
    process.env[DELEGATION_PROFILE_ENV] = "executor-v1";
    process.env[DELEGATION_CONFIG_ARGS_ENV] = JSON.stringify(["-c", "features.hooks=false"]);
    await assert.rejects(
      () =>
        main([DELEGATION_PROFILE_FLAG, "-c", "approval_policy=never"], {
          loadUpstream: async () => {},
        }),
      /delegation configuration argument/i,
    );
    assert.equal(process.env[DELEGATION_CONFIG_ARGS_ENV], undefined);
    assert.equal(process.env[DELEGATION_PROFILE_ENV], undefined);

    // Ordinary launch strips inherited delegation env vars and keeps ordinary prompt + suggestions.
    resetEnv();
    process.env.COWBOY_CODEX_PROMPT_SUGGESTIONS = "1";
    process.env[DELEGATION_PROFILE_ENV] = "executor-v1";
    process.env[DELEGATION_CONFIG_ARGS_ENV] = JSON.stringify(["-c", 'web_search="disabled"']);
    process.env[DELEGATION_MEMORY_RECALL_ENV] = "1";
    await main(["-c", "approval_policy=never"], { loadUpstream: async () => {} });
    assert.equal(process.env[DELEGATION_PROFILE_ENV], undefined);
    assert.equal(process.env[DELEGATION_CONFIG_ARGS_ENV], undefined);
    assert.equal(process.env[DELEGATION_MEMORY_RECALL_ENV], undefined);
    assert.equal(process.env.COWBOY_CODEX_PROMPT_SUGGESTIONS, "1");
    const ordinaryArgs = JSON.parse(process.env.COWBOY_PRIVATE_CODEX_ARGUMENTS);
    assert.equal(ordinaryArgs.includes('web_search="disabled"'), false);
    assert.equal(
      ordinaryArgs.includes("tools.experimental_request_user_input.enabled=false"),
      false,
    );
    assert.ok(
      ordinaryArgs.includes(`developer_instructions=${JSON.stringify(AGENT_CALLS_PROMPT)}`),
    );
    assert.equal(
      ordinaryArgs.includes(`developer_instructions=${JSON.stringify(EXECUTOR_ROLE_PROMPT)}`),
      false,
    );
    assert.equal(
      ordinaryArgs.some((arg) => arg.startsWith("compact_prompt=")),
      false,
    );

    // Managed read-only launch never injects compact_prompt=.
    resetEnv();
    process.env[DELEGATION_PROFILE_ENV] = "executor-v1";
    process.env[DELEGATION_CONFIG_ARGS_ENV] = JSON.stringify(["-c", 'web_search="disabled"']);
    await main([MANAGED_PROFILE_FLAG, "-c", "sandbox_mode=read-only"], {
      loadUpstream: async () => {},
    });
    assert.equal(process.env.COWBOY_PRIVATE_MANAGED_PROFILE, "read-only-v1");
    assert.equal(process.env[DELEGATION_PROFILE_ENV], undefined);
    const managedArgs = JSON.parse(process.env.COWBOY_PRIVATE_CODEX_ARGUMENTS);
    assert.equal(
      managedArgs.some((arg) => arg.startsWith("compact_prompt=")),
      false,
    );
  } finally {
    process.argv = savedArgv;
    for (const key of touchedKeys) {
      if (savedEnv[key] === undefined) delete process.env[key];
      else process.env[key] = savedEnv[key];
    }
    rmSync(dir, { recursive: true, force: true });
  }
});

test("handleTurnStartMemory preserves turn segmentation and user observation when delegation skips recall", async () => {
  const calls = [];
  const memory = {
    async begin(query) {
      calls.push(["begin", query]);
      return "[Zion memory]\nrecalled";
    },
    async finish() {
      calls.push(["finish"]);
    },
    add(role, text) {
      calls.push(["add", role, text]);
    },
  };

  // Delegated executor_v1 default: skip recall, preserve finish + user observation, leave input untouched.
  const skippedMsg = {
    method: "turn/start",
    params: { input: [{ type: "text", text: "implement fix" }] },
  };
  await handleTurnStartMemory(skippedMsg, memory, {
    [DELEGATION_PROFILE_ENV]: "executor-v1",
  });
  assert.deepEqual(calls, [["finish"], ["add", "user", "implement fix"]]);
  assert.deepEqual(skippedMsg.params.input, [{ type: "text", text: "implement fix" }]);

  // Explicit opt-in memory_recall=true: call begin and prepend context.
  calls.length = 0;
  const optedInMsg = {
    method: "turn/start",
    params: { input: [{ type: "text", text: "use memory" }] },
  };
  await handleTurnStartMemory(optedInMsg, memory, {
    [DELEGATION_PROFILE_ENV]: "executor-v1",
    [DELEGATION_MEMORY_RECALL_ENV]: "1",
  });
  assert.deepEqual(calls, [["begin", "use memory"]]);
  assert.equal(optedInMsg.params.input.length, 2);
  assert.equal(optedInMsg.params.input[0].text, "[Zion memory]\nrecalled");
});
