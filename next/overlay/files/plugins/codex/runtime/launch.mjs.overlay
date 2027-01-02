import { codexMcpBindings, bindingConfiguration } from "./bindings.mjs";
// This Provider owns both argument parsing and its patched native RPC client.
// The client spawns the exact CODEX_PATH directly, including these -c options.
import { spawnSync } from "node:child_process";
import { readdirSync, readFileSync } from "node:fs";
import { isAbsolute, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import {
  callGuidance,
  injectedMcpServerNames,
  memoryConfiguration,
  memoryNative,
  nativeMcpServers,
  sessionExtensions,
} from "./memory.mjs";
import {
  CODEX_OBSERVATION_ENV,
  readBoundedRegularFile,
  resolveCodexObservation,
} from "./otel-observation.mjs";

export function splitConfigurationArguments(args) {
  const configuration = [];
  let index = 0;
  while (args[index] === "-c" || args[index] === "--config") {
    const value = args[index + 1];
    if (typeof value !== "string" || !/^[a-zA-Z0-9_.-]+=/.test(value)) {
      throw new Error("Invalid private Codex configuration argument");
    }
    configuration.push("-c", value);
    index += 2;
  }
  return { configuration, arguments: args.slice(index) };
}

// Cowboy managed agent calls, told to the native agent through its developer
// instructions. Without it an agent asked to "have Claude review this" starts
// a hidden `claude -p` that the user never sees and that ignores the session's
// Tools policy and model choice.
export const AGENT_CALLS_PROMPT = [
  "`matrix review` runs a read-only second opinion on this worktree's change when requested or opted in by project guidance (`--help`). Skip it by default.",
  "Fix real findings and mention them briefly; after a `skipped:` line, or if the command is missing, say nothing.",
  "If the user asks for a review, run `matrix review --ask`.",
  "Other delegation: Matrix MCP (matrix_read, help:'calls'). Never run hidden `codex exec`, `codex review` or `claude -p`.",
].join(" ");

// The agent-calls instructions as a native `-c` option, unless the user's
// own config or Cowboy's options already set developer instructions: those
// are never replaced.
export function agentCallsConfiguration(configuration, userConfig, prompt = AGENT_CALLS_PROMPT) {
  const own =
    /^\s*developer_instructions\s*=/m.test(userConfig ?? "") ||
    configuration.some((value) => value.startsWith("developer_instructions="));
  return own ? [] : ["-c", `developer_instructions=${JSON.stringify(prompt)}`];
}

/** The installed call profiles' guidance for a Codex caller. */
export function agentCallsPrompt(extensions) {
  return callGuidance(extensions, {
    peer: "Claude",
    peerCommand: "claude",
    fallback: AGENT_CALLS_PROMPT,
  });
}

export { agentApiConfiguration } from "./memory.mjs";

export function userCodexConfig(env = process.env) {
  const home = env.CODEX_HOME ?? join(env.HOME ?? "", ".codex");
  const read = readBoundedRegularFile(join(home, "config.toml"));
  if (read.status === "ok") return { status: "ok", text: read.text };
  if (read.status === "missing") return { status: "missing", text: "" };
  return { status: "unreadable", text: "" };
}

// codex-acp logs in with DEFAULT_AUTH_REQUEST whenever the native app-server
// reports that a login is required. Its API-key method reads only this
// process environment, so for a ChatGPT login that expired it fails with an
// internal "CODEX_API_KEY or OPENAI_API_KEY is not set" error. Without a
// default request the adapter answers ACP authRequired, which Cowboy turns
// into its "reconnect the account" state. Declare the API-key request only
// when the projected credential is an API key; keep any other explicit
// request (offline conformance fixtures select chat-gpt).
export const API_KEY_AUTH_REQUEST = JSON.stringify({ methodId: "api-key" });
const API_KEY_VARIABLES = ["CODEX_API_KEY", "OPENAI_API_KEY"];

export function defaultAuthRequest(environment) {
  const hasKey = API_KEY_VARIABLES.some(
    (name) => typeof environment[name] === "string" && environment[name].trim() !== "",
  );
  const declared = environment.DEFAULT_AUTH_REQUEST;
  if (declared === undefined || declared === "") {
    return hasKey ? API_KEY_AUTH_REQUEST : undefined;
  }
  let request;
  try {
    request = JSON.parse(declared);
  } catch {
    throw new Error("Invalid default Codex authentication request");
  }
  if (request?.methodId === "api-key" && !hasKey && !request?._meta?.["api-key"]?.apiKey) {
    return undefined;
  }
  return declared;
}

export function applyDefaultAuthRequest(environment = process.env) {
  const request = defaultAuthRequest(environment);
  if (request === undefined) delete environment.DEFAULT_AUTH_REQUEST;
  else environment.DEFAULT_AUTH_REQUEST = request;
}

// The patched adapter also awaits these natively configured servers when a
// session open asks for its bounded MCP startup wait. Ordinary launches
// include enabled native servers as well as injected servers.
export const AWAIT_MCP_SERVERS_ENV = "COWBOY_CODEX_AWAIT_MCP_SERVERS";

export function applyAwaitedMcpServers(names, environment = process.env) {
  if (names.length === 0) delete environment[AWAIT_MCP_SERVERS_ENV];
  else environment[AWAIT_MCP_SERVERS_ENV] = JSON.stringify(names);
}

export function awaitedMcpServerNames(nativeServers, configuration, injected, cowboyMcp) {
  const valid = (name) => /^[A-Za-z0-9_-]+$/.test(name);
  const disabled = (name) =>
    configuration.includes(`mcp_servers.${name}.enabled=false`) ||
    (cowboyMcp && ["cowboy", "matrix"].includes(name) && !injected.includes(name));
  return [
    ...new Set([
      ...nativeServers
        .filter(({ name, enabled }) => enabled && valid(name) && !disabled(name))
        .map(({ name }) => name),
      ...injected.filter(valid),
    ]),
  ];
}

// A signed managed launch profile selects this mode explicitly. It never
// inherits ordinary full-access arguments and never starts Zion memory.
export const MANAGED_PROFILE_FLAG = "--cowboy-managed-profile=read-only-v1";
export const IMAGE_PROFILE_FLAG = "--cowboy-managed-profile=image-v1";

// A signed delegation launch profile keeps the ordinary full-access launch
// flow (Matrix MCP, execution bridge, session MCP bindings, hooks, plugins,
// OTLP observation) while disabling interactive prompt suggestions,
// replacing the interactive call-guidance developer prompt with an unattended
// executor contract, and accepting only an explicit allowlist of per-run overrides.
export const DELEGATION_PROFILE_FLAG = "--cowboy-delegation-profile=executor-v1";
export const DELEGATION_PROFILE_ENV = "COWBOY_PRIVATE_DELEGATION_PROFILE";
export const DELEGATION_MEMORY_RECALL_ENV = "COWBOY_CODEX_DELEGATION_MEMORY_RECALL";
export const DELEGATION_CONFIG_ARGS_ENV = "COWBOY_CODEX_DELEGATION_CONFIG_ARGS";
export const EXECUTOR_ROLE_PROMPT =
  "You are an unattended Matrix delegation executor. Do not start reviews (matrix review / review.start / calls.start), do not delegate new tasks, never run hidden codex exec / codex review / claude -p, and never ask the human or start logins or approval flows. Follow the initial brief and report STATUS and EVIDENCE.";
export const EXECUTOR_COMPACT_PROMPT = [
  "Summarize this delegated executor session for continuation.",
  "Preserve:",
  "(1) task goal, owned files, and explicit constraints;",
  "(2) exact file paths, symbol/function names, and edits already made;",
  "(3) verification, build, test, and lint commands run with their exact pass/fail outcomes;",
  "(4) unresolved errors, blockers, or open questions; and",
  "(5) exact remaining checklist steps.",
  "Discard verbose command stdout/stderr dumps, raw directory listings, and superseded exploration.",
].join(" ");

const DELEGATION_CONFIG_ALLOWLIST = new Set([
  'web_search="disabled"',
  'web_search="cached"',
  'web_search="live"',
  'service_tier="fast"',
  'service_tier="flex"',
]);

export function parseDelegationConfigArguments(raw) {
  if (raw === undefined || raw === "") return [];
  if (typeof raw !== "string") {
    throw new Error("Invalid Codex delegation configuration arguments");
  }
  let parsed;
  try {
    parsed = JSON.parse(raw);
  } catch {
    throw new Error("Invalid Codex delegation configuration arguments");
  }
  if (!Array.isArray(parsed) || parsed.length % 2 !== 0) {
    throw new Error("Invalid Codex delegation configuration arguments");
  }
  const validated = [];
  for (let index = 0; index < parsed.length; index += 2) {
    const flag = parsed[index];
    const value = parsed[index + 1];
    if (flag !== "-c" || typeof value !== "string" || !DELEGATION_CONFIG_ALLOWLIST.has(value)) {
      throw new Error("Disallowed Codex delegation configuration argument");
    }
    validated.push("-c", value);
  }
  return validated;
}

// ExecPolicy `allow` rules run matching commands outside the sandbox, so a
// read-only child refuses to start while any such rule is configured.
export function managedRuleViolations(directories) {
  const violations = [];
  for (const directory of directories) {
    let entries;
    try {
      entries = readdirSync(directory);
    } catch (error) {
      if (error?.code === "ENOENT" || error?.code === "ENOTDIR") continue;
      throw error;
    }
    for (const name of entries.filter((entry) => entry.endsWith(".rules"))) {
      const text = readFileSync(join(directory, name), "utf8");
      if (/decision\s*=\s*["']allow["']/.test(text)) {
        violations.push(join(directory, name));
      }
    }
  }
  return violations;
}

// Disable every configured MCP server by exact name. Names that cannot be
// addressed through a dotted override fail closed instead of being skipped.
export function managedMcpOverrides(listing) {
  const servers = JSON.parse(listing);
  if (!Array.isArray(servers)) {
    throw new Error("Managed profile could not read the MCP server list");
  }
  const overrides = [];
  for (const server of servers) {
    const name = server?.name;
    if (typeof name !== "string" || !/^[A-Za-z0-9_-]+$/.test(name)) {
      throw new Error("Managed profile cannot disable an MCP server name");
    }
    overrides.push("-c", `mcp_servers.${name}.enabled=false`);
  }
  return overrides;
}

async function managedMain(args, profile, loadUpstream = (path) => import(path)) {
  delete process.env[CODEX_OBSERVATION_ENV];
  delete process.env[DELEGATION_PROFILE_ENV];
  delete process.env[DELEGATION_CONFIG_ARGS_ENV];
  delete process.env[DELEGATION_MEMORY_RECALL_ENV];
  const { configuration, arguments: forwarded } = splitConfigurationArguments(args);
  const codex = process.env.CODEX_PATH ?? "";
  if (!isAbsolute(codex)) {
    throw new Error("Managed Codex requires an exact Machine-bound CLI");
  }
  const home = process.env.CODEX_HOME ?? join(process.env.HOME ?? "", ".codex");
  const violations = managedRuleViolations([
    join(home, "rules"),
    join(process.cwd(), ".codex", "rules"),
  ]);
  if (violations.length > 0) {
    throw new Error(
      "Managed read-only Codex refuses ExecPolicy allow rules that bypass its sandbox",
    );
  }
  const listing = spawnSync(codex, [...configuration, "mcp", "list", "--json"], {
    cwd: process.cwd(),
    encoding: "utf8",
    timeout: 30_000,
  });
  if (listing.status !== 0) {
    throw new Error("Managed profile could not enumerate MCP servers");
  }
  configuration.push(...managedMcpOverrides(listing.stdout));
  process.env.COWBOY_PRIVATE_CODEX_ARGUMENTS = JSON.stringify(configuration);
  process.env.COWBOY_PRIVATE_MANAGED_PROFILE = profile;
  applyDefaultAuthRequest();
  applyAwaitedMcpServers([]);
  if (process.env.COWBOY_EXECUTION_DESCRIPTOR) {
    // Use the same native execution binding, without the ordinary session's
    // memory / Cowboy MCP enrollment. The keeper still enforces read-only.
    process.env.COWBOY_PRIVATE_CODEX_EXECUTABLE = codex;
    process.env.COWBOY_PRIVATE_CODEX_BRIDGE = fileURLToPath(
      new URL("./cowboy-execution.mjs", import.meta.url),
    );
  } else {
    delete process.env.COWBOY_PRIVATE_CODEX_EXECUTABLE;
    delete process.env.COWBOY_PRIVATE_CODEX_BRIDGE;
  }
  const upstream = fileURLToPath(
    new URL("./node_modules/@agentclientprotocol/codex-acp/dist/index.js", import.meta.url),
  );
  process.argv = [process.execPath, upstream, ...forwarded];
  await loadUpstream(upstream);
}

export async function main(args, { loadUpstream = (path) => import(path) } = {}) {
  if (args[0] === MANAGED_PROFILE_FLAG || args[0] === IMAGE_PROFILE_FLAG) {
    await managedMain(
      args.slice(1),
      args[0] === IMAGE_PROFILE_FLAG ? "image-v1" : "read-only-v1",
      loadUpstream,
    );
    return;
  }
  // An inherited marker must never put an ordinary session into managed mode.
  delete process.env.COWBOY_PRIVATE_MANAGED_PROFILE;
  if (args[0] === "--cowboy-private-cli") {
    await memoryNative(args);
    return;
  }
  const delegationProfile = args[0] === DELEGATION_PROFILE_FLAG ? "executor-v1" : null;
  const delegated = delegationProfile === "executor-v1";
  const effectiveArgs = delegated ? args.slice(1) : args;
  let delegationConfigArgs = [];
  if (delegated) {
    const rawDelegationConfigArgs = process.env[DELEGATION_CONFIG_ARGS_ENV];
    delete process.env[DELEGATION_CONFIG_ARGS_ENV];
    delete process.env[DELEGATION_PROFILE_ENV];
    delegationConfigArgs = parseDelegationConfigArguments(rawDelegationConfigArgs);
    process.env[DELEGATION_PROFILE_ENV] = delegationProfile;
    delete process.env.COWBOY_CODEX_PROMPT_SUGGESTIONS;
  } else {
    delete process.env[DELEGATION_PROFILE_ENV];
    delete process.env[DELEGATION_CONFIG_ARGS_ENV];
    delete process.env[DELEGATION_MEMORY_RECALL_ENV];
  }
  const { configuration, arguments: forwarded } = splitConfigurationArguments(effectiveArgs);
  if (delegated) {
    configuration.push(...delegationConfigArgs);
  }
  if (configuration.length && !isAbsolute(process.env.CODEX_PATH ?? "")) {
    throw new Error("Configured Codex requires an exact Machine-bound CLI");
  }
  // Strip the loopback observation credential from process.env immediately so
  // preflight children (MCP enumeration, policy probe, memory setup) never
  // inherit it or leak it via NODE_DEBUG. Re-attach only when approved below.
  const rawObservationEnv = process.env[CODEX_OBSERVATION_ENV];
  delete process.env[CODEX_OBSERVATION_ENV];
  const inspection =
    forwarded.length === 1 && ["--version", "-V", "--help", "-h"].includes(forwarded[0]);
  // The client passes these to the exact native CLI it launches.
  const extensions = inspection ? null : await sessionExtensions();
  if (!inspection && isAbsolute(process.env.CODEX_PATH ?? "")) {
    const userCfg = userCodexConfig();
    // Only inject default developer_instructions when user config was proven
    // absent or cleanly read; never override an unreadable (>256 KiB) config.
    if (userCfg.status !== "unreadable") {
      configuration.push(
        ...agentCallsConfiguration(
          configuration,
          userCfg.text,
          delegated ? EXECUTOR_ROLE_PROMPT : agentCallsPrompt(extensions),
        ),
      );
    }
    if (delegationProfile === "executor-v1") {
      configuration.push("-c", `compact_prompt=${JSON.stringify(EXECUTOR_COMPACT_PROMPT)}`);
    }
  }
  applyDefaultAuthRequest();
  const cowboyMcp = Boolean(
    process.env.COWBOY_EXECUTION_DESCRIPTOR ||
      (process.env.MATRIX_CALL_CONTEXT ?? process.env.COWBOY_CALL_CONTEXT),
  );
  // The bridge reads the same configuration again when it starts native.
  const memory = inspection ? null : await memoryConfiguration("codex", { extensions });
  delete process.env.COWBOY_PRIVATE_CODEX_MCP_NAMES;
  const ordinary = !inspection && isAbsolute(process.env.CODEX_PATH ?? "");
  const nativeServers = ordinary ? nativeMcpServers(process.env.CODEX_PATH, configuration) : [];
  const nativeNames = nativeServers.map(({ name }) => name);
  let bindings = [];
  if (!inspection && extensions?.mcp != null) {
    const { readExecutionDescriptor } = await import("./cowboy-execution.mjs");
    const path = process.env.COWBOY_EXECUTION_DESCRIPTOR;
    const descriptor = path ? await readExecutionDescriptor(path) : undefined;
    const reserved = memory?.tools ? [...nativeNames, memory.server] : nativeNames;
    bindings = await codexMcpBindings(extensions, descriptor, reserved);
    configuration.push(...bindingConfiguration(bindings, descriptor));
    nativeNames.push(...bindings.map((entry) => entry.name));
  }
  if (!inspection && (cowboyMcp || memory)) {
    if (!isAbsolute(process.env.CODEX_PATH ?? "")) {
      throw new Error("Remote execution requires an exact Machine-bound CLI");
    }
    process.env.COWBOY_PRIVATE_CODEX_EXECUTABLE = process.env.CODEX_PATH;
    process.env.COWBOY_PRIVATE_CODEX_BRIDGE = fileURLToPath(import.meta.url);
    process.env.COWBOY_PRIVATE_CODEX_MCP_NAMES = JSON.stringify(nativeNames);
  } else {
    delete process.env.COWBOY_PRIVATE_CODEX_EXECUTABLE;
    delete process.env.COWBOY_PRIVATE_CODEX_BRIDGE;
  }
  const injected = ordinary
    ? [
        ...injectedMcpServerNames({
          cowboy: cowboyMcp,
          memory,
          listServers: () => [...nativeNames],
        }),
        ...bindings.map((entry) => entry.name),
      ]
    : [];
  applyAwaitedMcpServers(awaitedMcpServerNames(nativeServers, configuration, injected, cowboyMcp));
  // Attach OTLP observation ONLY after all local MCP preflight enumerations
  // finish so preflight children never see the credential or -c otel.* overrides.
  if (!inspection && rawObservationEnv) {
    const observation = await resolveCodexObservation({
      codexPath: process.env.CODEX_PATH,
      configuration,
      cwd: process.cwd(),
      env: process.env,
      rawBinding: rawObservationEnv,
      helperPath: fileURLToPath(new URL("../bin/codex-otel-headers", import.meta.url)),
    });
    if (observation.keepEnv) {
      process.env[CODEX_OBSERVATION_ENV] = rawObservationEnv;
      configuration.push(...observation.args);
    }
  }
  process.env.COWBOY_PRIVATE_CODEX_ARGUMENTS = JSON.stringify(configuration);
  const upstream = fileURLToPath(
    new URL("./node_modules/@agentclientprotocol/codex-acp/dist/index.js", import.meta.url),
  );
  process.argv = [process.execPath, upstream, ...forwarded];
  await loadUpstream(upstream);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  await main(process.argv.slice(2));
}
