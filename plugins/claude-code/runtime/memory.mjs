import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, readFile, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
// The runtime build rewrites only this file's package import; other launcher
// modules reach the memory client through these re-exports.
import {
  callGuidance,
  ZionClient,
  memoryConfiguration,
  memoryToolNames,
  sessionExtensions,
} from "@cowboy/memory-client";
import { localMcpBindings, localNativeServers, projectConfigNotice } from "./mcp.mjs";
export { callGuidance, ZionClient, memoryConfiguration, memoryToolNames, sessionExtensions };
export function localControlPlaneName(callContext) {
  return callContext ? "matrix" : undefined;
}

const PROXY_AND_TLS_ENV_KEYS = [
  "HTTP_PROXY",
  "HTTPS_PROXY",
  "ALL_PROXY",
  "NO_PROXY",
  "http_proxy",
  "https_proxy",
  "all_proxy",
  "no_proxy",
  "FTP_PROXY",
  "ftp_proxy",
  "CLAUDE_CODE_HTTP_PROXY",
  "CLAUDE_CODE_HTTPS_PROXY",
  "GLOBAL_AGENT_HTTP_PROXY",
  "GLOBAL_AGENT_HTTPS_PROXY",
  "NPM_CONFIG_PROXY",
  "NPM_CONFIG_HTTPS_PROXY",
  "npm_config_proxy",
  "npm_config_https_proxy",
  "NODE_TLS_REJECT_UNAUTHORIZED",
];

const HARNESS_ENV_KEYS = ["CODEX_PATH", "CLAUDE_CODE_EXECUTABLE", "CLAUDE_AGENT_ACP_PROTOCOL"];

const BOUND_HOST_ENV_KEYS = [
  "ANTHROPIC_BASE_URL",
  "ANTHROPIC_CUSTOM_HEADERS",
  "DBUS_SESSION_BUS_ADDRESS",
  "GPG_AGENT_INFO",
  "SSH_AUTH_SOCK",
];

// Strip proxy overrides and host/harness metadata before spawning the native
// Claude executable. Bound sessions keep only COWBOY_CLAUDE_CONTEXT for the
// private execution mod and MCP relay; all other COWBOY_* variables are dropped.
export function scrubNativeEnvironment(environment, { keepContext = false, bound = false } = {}) {
  for (const key of Object.keys(environment)) {
    if (key.startsWith("COWBOY_") && !(keepContext && key === "COWBOY_CLAUDE_CONTEXT")) {
      delete environment[key];
    }
  }
  for (const key of PROXY_AND_TLS_ENV_KEYS) delete environment[key];
  for (const key of HARNESS_ENV_KEYS) delete environment[key];
  if (bound) {
    for (const key of BOUND_HOST_ENV_KEYS) delete environment[key];
  }
  return environment;
}

const callContext = () => process.env.MATRIX_CALL_CONTEXT ?? process.env.COWBOY_CALL_CONTEXT;

// The native environment is scrubbed, so a Matrix stdio server gets the
// session's call context (a descriptor path) in its own environment.
function withCallContext(server) {
  const path = callContext();
  return path ? { ...server, env: { MATRIX_CALL_CONTEXT: path } } : server;
}

const controlMcp = () => withCallContext({ command: "cowboy", args: ["mcp"] });

function nativeOption(args, name) {
  const index = args.findIndex((arg) => arg === name || arg.startsWith(name + "="));
  if (index < 0) return undefined;
  const joined = args[index] !== name;
  return { index, joined, value: joined ? args[index].slice(name.length + 1) : args[index + 1] };
}

function initializeSettings(args) {
  return nativeOption(args, "--initialize-fields")?.value?.split(",").includes("settings");
}

function denyLegacyControlPlane(settings = {}) {
  if (
    !settings ||
    typeof settings !== "object" ||
    Array.isArray(settings) ||
    (settings.deniedMcpServers !== undefined && !Array.isArray(settings.deniedMcpServers))
  ) {
    throw new Error("Invalid native Claude flag settings");
  }
  const denied = settings.deniedMcpServers ?? [];
  return {
    ...settings,
    deniedMcpServers: denied.some((entry) => entry?.serverName === "cowboy")
      ? denied
      : [...denied, { serverName: "cowboy" }],
  };
}

// Claude's native server deny-list is invocation-scoped. Preserve the SDK's
// delivery choice: settings sent in initialize must NOT also get --settings.
// Other flag settings are copied into the private stage, never edited in place.
export async function localControlPlaneArguments(args, core, stage) {
  if (core !== "matrix" || initializeSettings(args)) return args;
  const option = nativeOption(args, "--settings");
  let settings = {};
  if (option) {
    try {
      const value = option.value;
      if (!value.trimStart().startsWith("{")) {
        const info = await stat(value);
        if (!info.isFile() || info.size > 4 * 1024 * 1024) throw new Error("settings file");
        settings = JSON.parse(await readFile(value, "utf8"));
      } else {
        settings = JSON.parse(value);
      }
    } catch {
      throw new Error("Invalid native Claude flag settings");
    }
  }
  const path = join(stage, "matrix-control-settings.json");
  await writeFile(path, JSON.stringify(denyLegacyControlPlane(settings)), { mode: 0o600 });
  if (!option) return [...args, "--settings", path];
  const forwarded = [...args];
  forwarded[option.joined ? option.index : option.index + 1] = option.joined
    ? "--settings=" + path
    : path;
  return forwarded;
}

export function localControlPlaneInitialize(frame, args, core) {
  if (
    core !== "matrix" ||
    frame.type !== "control_request" ||
    frame.request?.subtype !== "initialize"
  )
    return frame;
  const request = { ...frame.request };
  if (initializeSettings(args)) request.settings = denyLegacyControlPlane(request.settings);
  // An SDK caller's stale explicit Matrix entry must not replace the bound
  // control plane. Other native servers (including Zion) are left alone.
  if (request.mcpServers && Object.hasOwn(request.mcpServers, "matrix")) {
    request.mcpServers = { ...request.mcpServers, matrix: controlMcp() };
  }
  return { ...frame, request };
}

export function claudePrompt(frame) {
  const content = frame.message?.content;
  return typeof content === "string"
    ? content
    : Array.isArray(content)
      ? content
          .filter((item) => item.type === "text")
          .map((item) => item.text)
          .join("\n")
      : "";
}
export function claudeObservation(frame) {
  if (frame.type !== "assistant") return null;
  const text = claudePrompt(frame);
  return text ? ["assistant", text] : null;
}

async function* frames(stream) {
  let pending = "";
  stream.setEncoding("utf8");
  for await (const chunk of stream) {
    pending += chunk;
    if (Buffer.byteLength(pending) > 32 * 1024 * 1024) {
      throw new Error("Native frame exceeds limit");
    }
    let newline;
    while ((newline = pending.indexOf("\n")) >= 0) {
      const line = pending.slice(0, newline);
      pending = pending.slice(newline + 1);
      if (line.trim()) yield JSON.parse(line);
    }
  }
  if (pending.trim()) throw new Error("Incomplete native frame");
}
async function send(stream, frame) {
  if (!stream.write(JSON.stringify(frame) + "\n")) await once(stream, "drain");
}

// Local sessions retain the upstream ACP tool surface. The remote Mods facade
// uses the same memory client but still owns every project tool separately.
//
// Native would read `.mcp.json` again after this checked it, so it runs with
// --strict-mcp-config and gets the servers it would have loaded from the
// bytes checked here. Our file comes first: an SDK caller's own --mcp-config
// still overrides a user's server of the same name.
export async function localMemoryNative(executable, args) {
  const environment = scrubNativeEnvironment({ ...process.env });
  const native = args.includes("--strict-mcp-config")
    ? { servers: {}, denied: [], notices: [] }
    : await localNativeServers(process.cwd(), {
        environment,
        scopes: nativeOption(args, "--setting-sources")?.value?.split(","),
        executable,
      });
  for (const file of native.denied) process.stderr.write(projectConfigNotice(file));
  for (const notice of native.notices) process.stderr.write(notice);
  const bindings = await localMcpBindings(await sessionExtensions());
  const config = await memoryConfiguration("claude");
  const memory = await ZionClient.open(config);
  const core = localControlPlaneName(callContext());
  const stage = await mkdtemp(join(tmpdir(), "cowboy-zion-"));
  const snapshot = join(stage, "native-mcp.json");
  await writeFile(snapshot, JSON.stringify({ mcpServers: native.servers }), { mode: 0o600 });
  const mcp = join(stage, "mcp.json");
  await writeFile(
    mcp,
    JSON.stringify({
      mcpServers: {
        ...(memory?.tools ? { [config.server]: memory.mcp() } : {}),
        ...(core ? { [core]: controlMcp() } : {}),
        ...Object.fromEntries(
          Object.entries(bindings).map(([name, server]) => [name, withCallContext(server)]),
        ),
      },
    }),
    { mode: 0o600 },
  );
  let nativeArgs;
  try {
    nativeArgs = await localControlPlaneArguments(args, core, stage);
  } catch (error) {
    await memory?.close();
    await rm(stage, { recursive: true, force: true });
    throw error;
  }
  const bridge = Boolean(memory || core === "matrix");
  const childEnv = {
    ...environment,
    ...(memory ? { CLAUDE_CODE_DISABLE_AUTO_MEMORY: "1" } : {}),
  };
  const child = spawn(
    executable,
    [
      "--strict-mcp-config",
      `--mcp-config=${snapshot}`,
      ...nativeArgs.filter((argument) => argument !== "--strict-mcp-config"),
      "--mcp-config",
      mcp,
    ],
    { env: childEnv, stdio: bridge ? ["pipe", "pipe", "inherit"] : "inherit" },
  );
  for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
    process.on(signal, () => child.kill(signal));
  }
  const exit = new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("exit", (code) => resolve(code ?? 1));
  });
  if (!bridge) {
    try {
      process.exitCode = await exit;
    } finally {
      await rm(stage, { recursive: true, force: true });
    }
    return;
  }
  const input = (async () => {
    for await (const incoming of frames(process.stdin)) {
      const frame = localControlPlaneInitialize(incoming, args, core);
      if (memory && frame.type === "user") {
        const prompt = claudePrompt(frame);
        if (prompt.trim() && !prompt.trimStart().startsWith("/")) {
          const context = await memory.begin(prompt);
          if (context) {
            const content = frame.message.content;
            frame.message.content = [
              { type: "text", text: context },
              ...(typeof content === "string" ? [{ type: "text", text: content }] : content),
            ];
          }
        }
      }
      await send(child.stdin, frame);
    }
    child.stdin.end();
  })();
  const output = (async () => {
    for await (const frame of frames(child.stdout)) {
      const observation = claudeObservation(frame);
      if (observation) memory?.add(...observation);
      if (memory && frame.type === "result" && !frame.local_command) {
        await memory.finish();
      }
      await send(process.stdout, frame);
    }
  })();
  Promise.all([input, output]).catch(() => {
    process.stderr.write(
      memory
        ? "Matrix session delivery failed; inspect its private queue\n"
        : "Matrix session bridge failed\n",
    );
    child.kill("SIGTERM");
  });
  try {
    process.exitCode = await exit;
  } finally {
    process.stdin.destroy();
    await memory?.close();
    await rm(stage, { recursive: true, force: true });
  }
}
