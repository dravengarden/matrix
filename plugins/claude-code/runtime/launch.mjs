import { agentCallsPrompt } from "./agent-calls.mjs";
import { installSteeringPriority } from "./steering.mjs";
import { installNativeCycles } from "./native-cycle.mjs";
import { BACKGROUND_TOOLS, backgroundOff, hookAsks, hookNotice } from "./one-turn.mjs";
import { configurationEquivalence, installConfigurationEquivalence } from "./configuration.mjs";
import { disableIdleCompaction } from "./idle-compaction.mjs";
import { spawn } from "node:child_process";
import { constants as fsConstants, mkdtempSync, rmSync } from "node:fs";
import { createConnection, createServer } from "node:net";
import { randomUUID } from "node:crypto";
import { once } from "node:events";
import {
  access,
  chmod,
  copyFile,
  lstat,
  mkdir,
  mkdtemp,
  readdir,
  readFile,
  rename,
  rm,
  writeFile,
} from "node:fs/promises";
import { homedir, tmpdir } from "node:os";
import { basename, dirname, isAbsolute, join, posix } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { bindingKey, DESCRIPTIONS, NATIVE_TOOLS, WorkspaceTools } from "./tools.mjs";
import { startModBridge } from "./mod-bridge.mjs";
import { keeperMirrorHooks, mirrorBridgePath } from "./keeper-mirrors.mjs";
import {
  MANAGED_PROFILE_ENV,
  EXECUTOR_PROFILE_ENV,
  executorArguments,
  executorNativeArguments,
  managedArguments,
  managedCommandRefused,
  managedConstraint,
  managedControlRefused,
  managedNativeArguments,
  parseRound,
  structuredMessage,
} from "./managed.mjs";
import {
  mcpToolPrefix,
  nativeMcpServers,
  projectConfigNotices,
  sessionMcpServers,
  targetMcpServers,
} from "./mcp.mjs";
import {
  BUNDLED_SKILLS,
  SKILL_PLUGIN,
  targetSkills,
  UNAVAILABLE_BUNDLED,
  writeSkillPlugin,
} from "./skills.mjs";
import {
  claudeObservation,
  claudePrompt,
  localMemoryNative,
  ZionClient,
  memoryConfiguration,
  memoryToolNames,
  scrubNativeEnvironment,
  sessionExtensions,
} from "./memory.mjs";
export { scrubNativeEnvironment };

const privateCli = "COWBOY_PRIVATE_CLAUDE_EXECUTABLE";
export const POST_EDIT_DIAGNOSTICS_CAPABILITY = "cowboy.dev/postEditDiagnostics";
export const ATTEMPT_NONCE_META_KEY = "cowboy.dev/attemptNonce";
export const TURN_NONCE_FILE_ENV = "COWBOY_CLAUDE_TURN_NONCE_FILE";

// Every session keeps an adapter, a private CLI and one relay per target MCP
// server resident, all idle-dominated. V8's size-optimized heap policy holds
// about half their anonymous memory at no measurable relay throughput cost
// (OVH, Node 24, 2026-10-27). The bin/ wrappers (build.ts) pass the same flag.
export const NODE_FLAGS = ["--optimize-for-size"];

// The bin/ wrappers preload the host's jemalloc for this Node process only
// (build.ts). Native Claude, hooks, MCP servers and every other child keep
// the environment they would have had without it.
export function dropPreloadedAllocator(environment) {
  if (environment.COWBOY_NODE_ALLOCATOR !== "jemalloc") return;
  delete environment.LD_PRELOAD;
  delete environment.MALLOC_CONF;
  delete environment.COWBOY_NODE_ALLOCATOR;
}
const nodeArgv = [process.execPath, ...NODE_FLAGS];

// The packaged native MCP relay and task waiter (relay/, Linux only): it
// speaks the Node helpers' bridge protocol in a few pages instead of a V8 heap.
const NATIVE_RELAY = fileURLToPath(new URL("../bin/cowboy-mcp-relay", import.meta.url));

async function executable(path) {
  return await access(path, fsConstants.X_OK).then(
    () => true,
    () => false,
  );
}

// The command native runs, with a job identity appended, for a background
// task that stands for a target command left running.
export async function taskWaitCommand(stage, nativeRelay = NATIVE_RELAY) {
  if (await executable(nativeRelay)) {
    return `${shellQuote(nativeRelay)} task-wait`;
  }
  const taskWait = join(stage, "task-wait.mjs");
  await copyFile(new URL("./task-wait.mjs", import.meta.url), taskWait);
  return `${nodeArgv.map(shellQuote).join(" ")} ${shellQuote(taskWait)}`;
}

// How native starts the relay of a target stdio MCP server.
export async function mcpRelay(stage, contextPath, nativeRelay = NATIVE_RELAY) {
  if (await executable(nativeRelay)) {
    return { command: nativeRelay, args: [contextPath] };
  }
  const proxy = join(stage, "mcp-proxy.mjs");
  await copyFile(new URL("./mcp-proxy.mjs", import.meta.url), proxy);
  return {
    command: process.execPath,
    args: [...NODE_FLAGS, proxy, contextPath],
  };
}

// Startup milestones, logged by the worker beside the adapter's own
// `[session/create]` phases: where a slow start spent its time. The SDK
// discards this process's stderr, so the adapter relays them (startupTrace).
export const STARTUP_TRACE = "COWBOY_CLAUDE_STARTUP_TRACE";

// Without eager input streaming the API buffers a tool's whole input, so a
// Write showed "Preparing file…" until the model had produced the entire file
// and its path arrived together with the content. Claude Code enables it for
// first-party requests only behind a server flag; an explicit setting wins.
export const TOOL_STREAMING = "CLAUDE_CODE_ENABLE_FINE_GRAINED_TOOL_STREAMING";

export function toolStreamingEnvironment(environment) {
  return { [TOOL_STREAMING]: environment[TOOL_STREAMING] ?? "1" };
}

// Native Claude is a Bun executable; Bun checks whether to collect on a
// timer. Every 100 ms instead of the default: on OVH, 40 scripted turns peaked
// at 147 instead of 182 MiB anonymous memory and settled at 109 instead of
// 122 MiB, with no more CPU busy or idle. An explicit setting wins.
export const BUN_GC_TIMER = "BUN_GC_TIMER_INTERVAL";

export function nativeRuntimeEnvironment(environment) {
  return { [BUN_GC_TIMER]: environment[BUN_GC_TIMER] ?? "100" };
}

// On a subscription Claude Code asks for a one-hour prompt cache only in the
// main conversation; subagents get five minutes. Subagents here often wait
// longer than that on a gate, a build or their next message, and then write
// their whole context again. In 24 hours on OVH (2026-12-23) that was 106 of
// the 152 million tokens subagents wrote. One-hour writes cost 2x instead of
// 1.25x input, but that day's requests would have cost 37% less. An explicit
// setting wins.
export const SUBAGENT_CACHE_TTL = "CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL";

export function promptCacheEnvironment(environment) {
  return { [SUBAGENT_CACHE_TTL]: environment[SUBAGENT_CACHE_TTL] ?? "1h" };
}

// ACP 0.99 implements promptRequired but only advertises generic steering.
// Advertise the pinned adapter's explicit no-new-turn contract to Cowboy.
export function advertiseCurrentTurn(Agent) {
  const prioritySupported = installSteeringPriority(Agent);
  // Outermost: a steer addressed to a self-started cycle never reaches the
  // ordinary priority path unless that cycle already has a turn.
  installNativeCycles(Agent);
  const initialize = Agent.prototype.initialize;
  Agent.prototype.initialize = async function (...args) {
    const result = await initialize.apply(this, args);
    if (result._meta?.steering?.supported === true) {
      result._meta.steering.idleBehavior = "promptRequired";
      if (prioritySupported) result._meta.steering.priorities = ["now", "next"];
    }
    return result;
  };
}
async function writeTurnNonceFile(filePath, payload) {
  const temp = `${filePath}.${process.pid}.${randomUUID().slice(0, 8)}.tmp`;
  await writeFile(temp, JSON.stringify(payload), { mode: 0o600, flag: "wx" });
  try {
    await chmod(temp, 0o600);
    await rename(temp, filePath);
  } catch (error) {
    await rm(temp, { force: true }).catch(() => {});
    throw error;
  }
}

export async function readTurnNonceState(filePath) {
  if (typeof filePath !== "string" || !isAbsolute(filePath)) {
    return { supported: false, turnNonce: null };
  }
  try {
    const info = await lstat(filePath);
    const uid = process.getuid?.();
    if (
      !info.isFile() ||
      info.size > 4096 ||
      (info.mode & 0o077) !== 0 ||
      (uid !== undefined && info.uid !== uid)
    ) {
      return { supported: false, turnNonce: null };
    }
    const parsed = JSON.parse(await readFile(filePath, "utf8"));
    const turnNonce =
      typeof parsed?.turnNonce === "string" &&
      parsed.turnNonce.length > 0 &&
      parsed.turnNonce.length <= 256
        ? parsed.turnNonce
        : null;
    const supported = parsed?.supported === true || turnNonce !== null;
    return { supported, turnNonce };
  } catch {
    return { supported: false, turnNonce: null };
  }
}

export async function readTurnNonceFile(filePath) {
  return (await readTurnNonceState(filePath)).turnNonce;
}

// Advertise diagnostics-only attempt nonce eligibility (`cowboy.dev/postEditDiagnostics`)
// to the Worker, strip `cowboy.dev/attemptNonce` before upstream vendor sees it, and
// share the active turn nonce with Process B over a private 0600 file.
export function installPostEditDiagnostics(
  Agent,
  {
    nonceFile = process.env[TURN_NONCE_FILE_ENV],
    enabled = Boolean(process.env.COWBOY_EXECUTION_DESCRIPTOR),
  } = {},
) {
  const proto = Agent.prototype;
  const initialize = proto.initialize;
  if (typeof initialize === "function") {
    proto.initialize = async function (...args) {
      const result = await initialize.apply(this, args);
      if (enabled && result && typeof result === "object") {
        const meta =
          result._meta && typeof result._meta === "object" && !Array.isArray(result._meta)
            ? { ...result._meta }
            : {};
        meta[POST_EDIT_DIAGNOSTICS_CAPABILITY] = { v: 1 };
        return { ...result, _meta: meta };
      }
      return result;
    };
  }
  let activeSeq = 0;
  let activeSessionId = null;
  let nonceSupported = false;
  const prompt = proto.prompt;
  if (typeof prompt === "function") {
    proto.prompt = async function (request, ...rest) {
      let forwarded = request;
      let nonce = null;
      if (
        request &&
        typeof request === "object" &&
        request._meta &&
        typeof request._meta === "object" &&
        !Array.isArray(request._meta) &&
        Object.hasOwn(request._meta, ATTEMPT_NONCE_META_KEY)
      ) {
        const raw = request._meta[ATTEMPT_NONCE_META_KEY];
        if (typeof raw === "string" && raw.length > 0 && raw.length <= 256) {
          nonce = raw;
        }
        const strippedMeta = { ...request._meta };
        delete strippedMeta[ATTEMPT_NONCE_META_KEY];
        forwarded = { ...request };
        if (Object.keys(strippedMeta).length > 0) forwarded._meta = strippedMeta;
        else delete forwarded._meta;
      }
      const mySeq = ++activeSeq;
      const sessionId = typeof request?.sessionId === "string" ? request.sessionId : null;
      if (enabled && nonceFile && nonce) {
        nonceSupported = true;
        activeSessionId = sessionId;
        await writeTurnNonceFile(nonceFile, {
          supported: true,
          sessionId,
          turnNonce: nonce,
        }).catch(() => {});
      } else if (enabled && nonceFile) {
        activeSessionId = null;
        await writeTurnNonceFile(nonceFile, {
          supported: nonceSupported,
          sessionId: null,
          turnNonce: null,
        }).catch(() => {});
      }
      try {
        return await prompt.call(this, forwarded, ...rest);
      } finally {
        if (enabled && nonceFile && activeSeq === mySeq) {
          activeSessionId = null;
          await writeTurnNonceFile(nonceFile, {
            supported: nonceSupported,
            sessionId: null,
            turnNonce: null,
          }).catch(() => {});
        }
      }
    };
  }
  const cancel = proto.cancel;
  if (typeof cancel === "function") {
    proto.cancel = async function (request, ...rest) {
      const sessionId = typeof request?.sessionId === "string" ? request.sessionId : null;
      if (enabled && nonceFile && (sessionId === null || sessionId === activeSessionId)) {
        activeSeq++;
        activeSessionId = null;
        await writeTurnNonceFile(nonceFile, {
          supported: nonceSupported,
          sessionId: null,
          turnNonce: null,
        }).catch(() => {});
      }
      return await cancel.call(this, request, ...rest);
    };
  }
}

// A v2 insertion reply can arrive before any tools run. Keep the nonce
// bound to the SDK's turn until its authoritative idle edge or query exit.
export function cowboyV2Hooks({
  readOnly,
  nonceFile = process.env[TURN_NONCE_FILE_ENV],
  enabled = Boolean(process.env.COWBOY_EXECUTION_DESCRIPTOR),
}) {
  const nonces = new WeakMap();
  let owner;
  let supported = false;
  let writes = Promise.resolve();
  const write = (sessionId, turnNonce) => {
    if (!nonceFile || !enabled) return writes;
    writes = writes
      .then(() =>
        writeTurnNonceFile(nonceFile, {
          supported,
          sessionId,
          turnNonce,
        }),
      )
      .catch(() => {});
    return writes;
  };
  return {
    readOnly,
    ...(!readOnly && enabled ? keeperMirrorHooks(nonceFile) : {}),
    postEditDiagnostics: enabled,
    configureOptions: configurationEquivalence,
    preparePrompt(params) {
      const meta = params._meta;
      if (!meta || !Object.hasOwn(meta, ATTEMPT_NONCE_META_KEY)) return params;
      const { [ATTEMPT_NONCE_META_KEY]: nonce, ...forwarded } = meta;
      const prepared = { ...params };
      if (Object.keys(forwarded).length) prepared._meta = forwarded;
      else delete prepared._meta;
      if (typeof nonce === "string" && nonce.length > 0 && nonce.length <= 256) {
        nonces.set(prepared, nonce);
      }
      return prepared;
    },
    async promptDelivered(params) {
      const nonce = nonces.get(params);
      if (nonce) supported = true;
      owner = nonce ? params.sessionId : undefined;
      await write(owner ?? null, nonce ?? null);
    },
    turnEnded(sessionId) {
      if (sessionId !== owner) return;
      owner = undefined;
      void write(null, null);
    },
  };
}

const launched = performance.now();
let trace;
export function startupPhase(name) {
  const line = `[cowboy-claude] phase=${name} totalMs=${Math.round(
    performance.now() - launched,
  )}\n`;
  const path = process.env[STARTUP_TRACE];
  if (!path) return void process.stderr.write(line);
  // Best effort: a lost milestone never affects the session.
  if (!trace) {
    trace = createConnection(path);
    trace.on("error", () => {});
    trace.unref();
  }
  trace.write(line);
}

// In the adapter: a private socket whose milestone lines reach this
// process's stderr. Only exact milestone lines pass, a bounded number per
// connection, so nothing else can be written into the worker log.
export function startupTrace(output = process.stderr) {
  const directory = mkdtempSync(join(tmpdir(), "cowboy-claude-trace-"));
  const path = join(directory, "s");
  const server = createServer((socket) => {
    let pending = "";
    let relayed = 0;
    // A milestone connection never keeps the adapter alive.
    socket.unref();
    socket.setEncoding("utf8");
    socket.on("error", () => {});
    socket.on("data", (chunk) => {
      pending += chunk;
      let newline;
      while ((newline = pending.indexOf("\n")) >= 0) {
        const line = pending.slice(0, newline);
        pending = pending.slice(newline + 1);
        if (/^\[cowboy-claude\] phase=[a-z-]{1,40} totalMs=\d{1,9}$/.test(line) && relayed++ < 32)
          output.write(line + "\n");
      }
      if (pending.length > 256) socket.destroy();
    });
  });
  server.on("error", () => {});
  server.listen(path);
  server.unref();
  process.once("exit", () => rmSync(directory, { recursive: true, force: true }));
  return { path, server };
}
// A runtime killed by its unit (SIGKILL) cannot remove its private socket
// directories, so each launch would leave one behind in /tmp. Remove this
// user's older ones whose socket no longer accepts connections; a live
// runtime's socket always does.
export async function sweepStaleRuntimeDirectories(
  roots = [...new Set(["/tmp", tmpdir()])],
  { olderThanMs = 10 * 60 * 1000, now = Date.now() } = {},
) {
  const uid = process.getuid?.();
  let removed = 0;
  for (const root of roots) {
    let names;
    try {
      names = await readdir(root);
    } catch {
      continue;
    }
    for (const name of names) {
      const socket = /^cowboy-claude-mod-[A-Za-z0-9]{6}$/.test(name)
        ? "bridge.sock"
        : /^cowboy-claude-trace-[A-Za-z0-9]{6}$/.test(name)
          ? "s"
          : undefined;
      if (!socket) continue;
      const directory = join(root, name);
      try {
        const info = await lstat(directory);
        if (!info.isDirectory() || info.uid !== uid || now - info.mtimeMs < olderThanMs) continue;
        if (await accepts(join(directory, socket))) continue;
        await rm(directory, { recursive: true, force: true });
        removed++;
      } catch {
        // Another runtime's directory changed under us; leave it.
      }
    }
  }
  return removed;
}

function accepts(path) {
  return new Promise((resolve) => {
    const connection = createConnection(path);
    const settle = (value) => {
      connection.destroy();
      resolve(value);
    };
    connection.once("connect", () => settle(true));
    // Refused or missing: nothing listens. Any other error keeps the
    // directory, since it may still belong to a live runtime.
    connection.once("error", (error) => settle(!["ECONNREFUSED", "ENOENT"].includes(error.code)));
    connection.setTimeout(2000, () => settle(true));
  });
}

const STAGE_OWNER_DIR = /^cowboy-claude-stage-[A-Za-z0-9]{6}$/;
const STAGE_SOCKET_ROOT = "/tmp";
const MAX_UNIX_SOCKET_BYTES = 100;

// Probe a verified stage owner socket: ONLY `ECONNREFUSED` (the socket inode
// still exists on disk with no listener) proves the owner died without cleanup.
// `ENOENT` or any other error is treated as `"unknown"` so live stages are
// never deleted.
function stageOwnerState(socketPath) {
  return new Promise((resolveState) => {
    const connection = createConnection(socketPath);
    const settle = (state) => {
      connection.destroy();
      resolveState(state);
    };
    connection.once("connect", () => settle("live"));
    connection.once("error", (error) =>
      settle(error?.code === "ECONNREFUSED" ? "dead" : "unknown"),
    );
    connection.setTimeout(2000, () => settle("live"));
  });
}

// Keep a short private Unix socket under one fixed bounded root (`/tmp`,
// matching `mod-bridge.mjs` so neither a deep runtime path nor a changing
// `TMPDIR` can exceed `SUN_LEN` or strand owner lookups), and publish ONLY the
// generated directory name atomically into `owner.json`.
export async function acquireStageOwner(stage, socketRoot = STAGE_SOCKET_ROOT) {
  if (
    !isAbsolute(socketRoot) ||
    Buffer.byteLength(join(socketRoot, "cowboy-claude-stage-XXXXXX", "s")) > MAX_UNIX_SOCKET_BYTES
  ) {
    throw new Error("Invalid stage owner socket root");
  }
  const stageName = basename(stage);
  const ownerDir = await mkdtemp(join(socketRoot, "cowboy-claude-stage-"));
  const dirName = basename(ownerDir);
  const socketPath = join(ownerDir, "s");
  const server = createServer((socket) => {
    socket.on("error", () => {});
    socket.end();
  });
  server.on("error", () => {});
  const ownerTemp = join(stage, `.owner.${process.pid}.${randomUUID().slice(0, 8)}.tmp`);
  try {
    await writeFile(join(ownerDir, "stage.json"), JSON.stringify({ stage: stageName }), {
      mode: 0o600,
      flag: "wx",
    });
    await new Promise((resolveListen, rejectListen) => {
      server.once("error", rejectListen);
      server.listen(socketPath, () => {
        server.off("error", rejectListen);
        resolveListen();
      });
    });
    await chmod(socketPath, 0o600);
    server.unref();
    await writeFile(ownerTemp, JSON.stringify({ dir: dirName, stage: stageName }), {
      mode: 0o600,
      flag: "wx",
    });
    await rename(ownerTemp, join(stage, "owner.json"));
  } catch (error) {
    await rm(ownerTemp, { force: true }).catch(() => {});
    await new Promise((done) => server.close(() => done()));
    await rm(ownerDir, { recursive: true, force: true }).catch(() => {});
    throw error;
  }
  return {
    dirName,
    socketPath,
    ownerDir,
    async close() {
      await new Promise((done) => server.close(() => done()));
      await rm(ownerDir, { recursive: true, force: true }).catch(() => {});
    },
  };
}

// Remove abandoned sibling `native-*` stages under one `.cowboy-claude-*` root
// ONLY when their `owner.json` names a verified Unix socket under `socketRoot`
// that returns `ECONNREFUSED`. Unmarked (pre-upgrade), corrupt, missing-socket,
// or live stages are always retained so no live launcher can lose its files.
export async function sweepStaleNativeStages(
  root,
  { exclude, socketRoot = STAGE_SOCKET_ROOT } = {},
) {
  const uid = process.getuid?.();
  let names;
  try {
    names = await readdir(root);
  } catch {
    return 0;
  }
  let removed = 0;
  for (const name of names) {
    if (name === exclude || !/^native-[A-Za-z0-9_-]{6}$/.test(name)) continue;
    const directory = join(root, name);
    try {
      const info = await lstat(directory);
      if (!info.isDirectory() || info.uid !== uid || info.mode & 0o077) continue;
      const ownerPath = join(directory, "owner.json");
      const ownerStat = await lstat(ownerPath);
      if (!ownerStat.isFile() || ownerStat.uid !== uid || ownerStat.size > 512) continue;
      const parsed = JSON.parse(await readFile(ownerPath, "utf8"));
      const dirName =
        typeof parsed?.dir === "string" &&
        STAGE_OWNER_DIR.test(parsed.dir) &&
        parsed?.stage === name
          ? parsed.dir
          : undefined;
      if (!dirName) continue;
      const ownerDir = join(socketRoot, dirName);
      const dirStat = await lstat(ownerDir);
      if (!dirStat.isDirectory() || dirStat.uid !== uid || dirStat.mode & 0o077) continue;
      const stageMetaPath = join(ownerDir, "stage.json");
      const stageMetaStat = await lstat(stageMetaPath);
      if (!stageMetaStat.isFile() || stageMetaStat.uid !== uid || stageMetaStat.size > 512)
        continue;
      const stageMeta = JSON.parse(await readFile(stageMetaPath, "utf8"));
      if (stageMeta?.stage !== name) continue;
      const socketPath = join(ownerDir, "s");
      const sockStat = await lstat(socketPath);
      if (!sockStat.isSocket() || sockStat.uid !== uid) continue;
      if ((await stageOwnerState(socketPath)) !== "dead") continue;
      await rm(directory, { recursive: true, force: true });
      removed++;
      // Remove the owner socket directory ONLY after its stage is gone.
      await rm(ownerDir, { recursive: true, force: true }).catch(() => {});
    } catch {
      // Missing/unmarked/corrupt owner.json, missing socket, or concurrent change: retain.
    }
  }
  return removed;
}

export const FORBIDDEN_TOOLS = [
  "EnterWorktree",
  "ExitWorktree",
  "CronCreate",
  "CronDelete",
  "CronList",
  "Computer",
  "ToolSearch",
  "EnterPlanMode",
  "ExitPlanMode",
  // Streams a command's output from the runtime's own processes (2.1.312);
  // target commands notify through background Bash instead.
  "Monitor",
];

// Native tools that run where the session runs, as in a local session:
// lifecycle, task list, web and review reporting. context-mod.js restricts
// Agent and SendMessage to background agents of this session; their own
// tools still route to target. WebFetch refuses the target's loopback names.
// Skill expands the target's skills (skills.mjs) and allowed bundled ones.
export const NATIVE_PASSTHROUGH = [
  "AskUserQuestion",
  "Agent",
  "SendMessage",
  "Skill",
  "TaskCreate",
  "TaskGet",
  "TaskList",
  "TaskUpdate",
  "WebFetch",
  "WebSearch",
  "ReportFindings",
];

// Native's default tool set (2.1.287) has no Glob or Grep: searches use Bash.
const ADVERTISED_TOOLS = NATIVE_TOOLS.filter((tool) => !["Glob", "Grep"].includes(tool));

// Client completion frames name the native runtime-home output file. Replace
// only the exact locator registered for that agent with its handle.
export function targetTaskFrame(frame, agents) {
  const agent =
    frame.type === "system" &&
    typeof frame.task_id === "string" &&
    Object.hasOwn(agents, frame.task_id)
      ? agents[frame.task_id]
      : undefined;
  return agent && frame.output_file === agent.outputFile
    ? { ...frame, output_file: "cowboy-agent://" + frame.task_id }
    : frame;
}

// The permission mode the native process starts with: the last forwarded
// value, else native's own default. Cowboy selects one per session.
export function startingPermissionMode(argv) {
  const index = argv.lastIndexOf("--permission-mode");
  return index < 0 ? "default" : argv[index + 1];
}

// The native shape of an approval request (SDKControlPermissionRequest). The
// facade asks only after native rules and mode answered "ask". Suggestions
// stay empty: a persistent rule could not reach native's own rule store.
export function permissionRequest({ id, tool, input, source, reason, owner }) {
  const description =
    tool === "Bash"
      ? input.command
      : (input.file_path ?? input.notebook_path ?? input.path ?? input.pattern);
  return {
    subtype: "can_use_tool",
    tool_name: tool,
    display_name: tool,
    input,
    permission_suggestions: [],
    tool_use_id: id,
    ...(owner === undefined ? {} : { agent_id: owner }),
    ...(reason ? { decision_reason: `[${source}] ${reason}` } : {}),
    ...(typeof description === "string" ? { description } : {}),
  };
}

export function permissionResult(response) {
  const result = response?.subtype === "success" ? response.response : null;
  if (result?.behavior === "allow" || result?.behavior === "deny") {
    return result;
  }
  return {
    behavior: "deny",
    message:
      typeof response?.error === "string"
        ? response.error
        : "Approval failed; the tool did not run",
  };
}

// Native's denial of a call that would prompt in dontAsk mode (2.1.287,
// tools/claude_permissions_native_baseline.json).
export function dontAskDenial(tool) {
  return `Permission to use ${tool} has been denied because Claude Code is running in don't ask mode. IMPORTANT: You *may* attempt to accomplish this action using other tools that might naturally be used to accomplish this goal, e.g. using head instead of cat. But you *should not* attempt to work around this denial in malicious ways, e.g. do not use your ability to run tests to execute non-test actions. You should only try to work around this restriction in reasonable ways that do not attempt to bypass the intent behind this denial. If you believe this capability is essential to complete the user's request, STOP and explain to the user what you were trying to do and why you need this permission. Let the user decide how to proceed.`;
}

// Host approvals for target tools. The host answers on the same stdio channel
// as native's own requests, so responses are matched by private request ids.
export class PermissionBroker {
  constructor(mode) {
    this.mode = mode;
    this.pending = new Map();
  }

  request(call) {
    // dontAsk: native denies whatever would otherwise prompt.
    if (this.mode === "dontAsk" || !this.send) {
      return Promise.resolve({
        behavior: "deny",
        message: dontAskDenial(call.tool),
      });
    }
    const requestId = "cowboy-permission-" + randomUUID();
    return new Promise((resolve) => {
      this.pending.set(requestId, { id: call.id, resolve });
      this.send({
        type: "control_request",
        request_id: requestId,
        request: permissionRequest(call),
      }).catch(() =>
        this.settle(requestId, {
          behavior: "deny",
          message: "Approval could not be requested; the tool did not run",
        }),
      );
    });
  }

  respond(frame) {
    const requestId = frame.response?.request_id;
    if (frame.type !== "control_response" || !this.pending.has(requestId)) {
      return false;
    }
    this.settle(requestId, permissionResult(frame.response));
    return true;
  }

  cancel(id) {
    for (const [requestId, entry] of this.pending) {
      if (entry.id !== id) continue;
      this.send({ type: "control_cancel_request", request_id: requestId }).catch(() => {});
      this.settle(requestId, {
        behavior: "deny",
        message: "Tool call was cancelled",
      });
    }
  }

  settle(requestId, result) {
    const entry = this.pending.get(requestId);
    if (!entry) return;
    this.pending.delete(requestId);
    this.onResult?.(result);
    entry.resolve(result);
  }
}

// Target project hooks for native Claude, as the project wrote them: native
// keeps matching, ordering, timeouts, output parsing and its own messages.
// Their command hooks run on the target through the shell prefix. Tool hooks
// for target tools also reach the Mod adapter, because a tool the facade
// answers never reaches native's own PreToolUse/PostToolUse.
export function shellQuote(value) {
  return "'" + value.replaceAll("'", "'\\''") + "'";
}

// Native's shell prefix. Only a registered project hook command needs the
// Node proxy; every other single-argument command (a stdio MCP server, a
// status line) runs in the shell directly. Routing them all through the
// proxy kept a resident Node parent (about 16 MiB) beside every MCP server
// of every session.
export function hookPrefixScript(node, proxy, commands) {
  const runtime = [node].flat().map(shellQuote).join(" ");
  const registered = [...new Set(commands)];
  const route = registered.length
    ? `  case "$1" in\n    ${registered
        .map(shellQuote)
        .join("|")})\n      exec ${runtime} ${shellQuote(proxy)} "$1"\n      ;;\n  esac\n`
    : "";
  return `#!/bin/sh\nif [ "$#" -eq 1 ]; then\n${route}  exec /bin/sh -c "$1"\nfi\nexec "$@"\n`;
}

export function projectHookSettings(hooks, only = backgroundOff()) {
  const commands = [];
  const dropped = [];
  const tool = {};
  const settings = {};
  for (const [event, groups] of Object.entries(hooks)) {
    settings[event] = groups
      .filter((group) => group && typeof group === "object" && Array.isArray(group.hooks))
      .map((group) => ({
        ...group,
        hooks: group.hooks.flatMap((hook) => {
          // Native never fires these for target tools the facade answers.
          const toolEvent = [
            "PreToolUse",
            "PostToolUse",
            "PostToolUseFailure",
            "PermissionRequest",
          ].includes(event);
          const command = hook?.type === "command" && typeof hook.command === "string";
          // The adapter cannot reproduce these around a target tool; it refuses
          // a matching call instead of skipping the project's review.
          const unsupported = !command
            ? `${String(hook?.type ?? "unknown")} hook`
            : hook.if !== undefined
              ? "hook with an if condition"
              : hook.asyncRewake === true
                ? "asyncRewake hook"
                : undefined;
          const drop = only && hookAsks(hook);
          if (toolEvent && unsupported) {
            (tool[event] ??= []).push({
              matcher: group.matcher,
              unsupported,
              ...(drop ? { dropped: true } : {}),
            });
          }
          if (drop) {
            dropped.push(`${event} (${unsupported ?? "asyncRewake hook"})`);
            return [];
          }
          if (!command) return hook;
          // Exec form bypasses the shell prefix natively; hand native an
          // equivalent shell-form string the prefix routes, run as argv.
          const argv =
            Array.isArray(hook.args) && hook.args.every((value) => typeof value === "string")
              ? [hook.command, ...hook.args]
              : undefined;
          const shellCommand = argv ? argv.map(shellQuote).join(" ") : hook.command;
          // Native enforces each hook's own timeout by ending the proxy; this
          // is the target's backstop (natively, 600 s; async hooks unbounded).
          const timeout =
            Number.isSafeInteger(hook.timeout) && hook.timeout > 0 && hook.timeout <= 3600
              ? hook.timeout
              : hook.async === true
                ? 3600
                : 600;
          const index =
            commands.push({
              command: shellCommand,
              timeout,
              ...(argv ? { argv } : {}),
              ...(hook.async === true ? { async: true } : {}),
            }) - 1;
          if (toolEvent && !unsupported) {
            (tool[event] ??= []).push({ matcher: group.matcher, index });
          }
          if (!argv) return hook;
          const { args: _args, ...shellForm } = hook;
          return { ...shellForm, command: shellCommand };
        }),
      }));
  }
  if (dropped.length) {
    for (const event of Object.keys(settings)) {
      settings[event] = settings[event].filter((group) => group.hooks.length);
      if (!settings[event].length) delete settings[event];
    }
  }
  return { settings: { hooks: settings }, commands, tool, notice: hookNotice(dropped) };
}

export function nativeArguments(
  args,
  plugin,
  memoryConfig,
  hookSettings,
  skillPlugin,
  memoryTools = [],
  only = backgroundOff(),
) {
  const values = new Set([
    "--model",
    "--fallback-model",
    "--effort",
    "--resume",
    "--resume-session-at",
    "--session-id",
    "--max-turns",
    "--max-budget-usd",
    "--max-thinking-tokens",
    "--thinking-display",
    "--betas",
    "--thinking",
    "--task-budget",
    "--json-schema",
    "--permission-mode",
    "--permission-prompts",
    "--permission-prompt-tool",
  ]);
  // The ACP adapter supplies some of these itself. In a bound session Cowboy
  // owns the tool/context surfaces instead of that adapter's local file tools.
  const replaced = new Set([
    "--output-format",
    "--input-format",
    "--tools",
    "--disallowedTools",
    "--allowedTools",
    "--setting-sources",
    "--settings",
    "--mcp-config",
    "--initialize-fields",
    "--append-system-prompt",
    "--system-prompt",
    "--plugin-dir",
    "--agents",
    "--add-dir",
    "--project-config-root",
  ]);
  const flags = new Set([
    "--print",
    "-p",
    "--verbose",
    "--include-partial-messages",
    "--replay-user-messages",
    "--allow-dangerously-skip-permissions",
    "--dangerously-skip-permissions",
    "--strict-mcp-config",
    "--await-initialize",
    "--disable-slash-commands",
    "--no-session-persistence",
    "--include-hook-events",
    "--fork-session",
  ]);
  const forwarded = [];
  const disallowed = new Set(FORBIDDEN_TOOLS);
  if (only) for (const tool of BACKGROUND_TOOLS) disallowed.add(tool);
  // The pinned SDK uses both --name value and --name=value, including an
  // intentionally empty --setting-sources= value.
  args = args.flatMap((argument) => {
    const equals = argument.startsWith("--") ? argument.indexOf("=") : -1;
    return equals < 0 ? [argument] : [argument.slice(0, equals), argument.slice(equals + 1)];
  });
  for (let index = 0; index < args.length; index++) {
    const argument = args[index];
    if (values.has(argument) || replaced.has(argument)) {
      const value = args[++index];
      if (typeof value !== "string" || value.startsWith("--")) {
        throw new Error("Invalid native option");
      }
      if (argument === "--permission-mode" && value === "plan") {
        throw new Error("Native plan files are unavailable in an execution session");
      }
      if (argument === "--permission-prompt-tool" && value !== "stdio") {
        throw new Error("Execution permissions require the native SDK channel");
      }
      if (argument === "--disallowedTools") {
        for (const tool of value.split(",")) {
          disallowed.add(tool);
        }
      }
      if (values.has(argument)) forwarded.push(argument, value);
    } else if (flags.has(argument)) {
      // The pinned ACP adapter encodes replay-user-messages as an empty-valued
      // extraArgs entry; the SDK emits a trailing empty argv element for it.
      if (args[index + 1] === "") index++;
      if (
        [
          "--include-partial-messages",
          "--replay-user-messages",
          "--include-hook-events",
          "--fork-session",
          "--allow-dangerously-skip-permissions",
          "--dangerously-skip-permissions",
        ].includes(argument)
      )
        forwarded.push(argument);
    } else {
      const option = /^--[a-zA-Z0-9-]+$/.test(argument) ? argument : "unsupported argument";
      const error = new Error(`Native option is unavailable in an execution session: ${option}`);
      error.cowboyDiagnostic = error.message;
      throw error;
    }
  }
  return [
    "--print",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--tools",
    [...ADVERTISED_TOOLS, ...NATIVE_PASSTHROUGH].filter((tool) => !disallowed.has(tool)).join(","),
    "--disallowedTools",
    [...disallowed].join(","),
    "--setting-sources",
    "",
    "--strict-mcp-config",
    "--plugin-dir",
    plugin,
    ...(skillPlugin ? ["--plugin-dir", skillPlugin] : []),
    ...(memoryConfig ? ["--mcp-config", memoryConfig] : []),
    ...(memoryConfig && memoryTools.length ? ["--allowedTools", memoryTools.join(",")] : []),
    ...(hookSettings ? ["--settings", hookSettings] : []),
    ...forwarded,
  ];
}

async function* frames(stream) {
  let buffer = "";
  stream.setEncoding("utf8");
  for await (const chunk of stream) {
    buffer += chunk;
    if (Buffer.byteLength(buffer) > 16 * 1024 * 1024) {
      throw new Error("Native frame exceeds limit");
    }
    let newline;
    while ((newline = buffer.indexOf("\n")) >= 0) {
      const line = buffer.slice(0, newline);
      buffer = buffer.slice(newline + 1);
      if (line.trim()) yield JSON.parse(line);
    }
  }
  if (buffer.trim()) throw new Error("Incomplete native frame");
}

async function send(stream, frame) {
  if (!stream.write(JSON.stringify(frame) + "\n")) await once(stream, "drain");
}

// Local commands an execution session runs natively; skills.mjs adds the
// target's skills and commands and the bundled skills that work here.
const LOCAL_COMMANDS = ["compact", "cost", "context", "status", "help"];

// The name a native command is shown and typed by in this session, or
// undefined where the session refuses it.
export function exposedCommand(name, skills) {
  if (name.startsWith(skills.prefix)) {
    const target = name.slice(skills.prefix.length);
    return skills.entries.some((entry) => entry.name === target) ? target : undefined;
  }
  // A target skill shadows the bundled one of its name, even one that
  // cannot run here.
  if ([...skills.entries, ...skills.omitted].some((entry) => entry.name === name)) return undefined;
  if (
    !/^[a-z][a-z0-9-]*$/i.test(name) ||
    LOCAL_COMMANDS.includes(name) ||
    skills.bundled.includes(name)
  )
    return name;
  return undefined;
}

// Native's skills allowlist: the target's and the bundled skills that work.
export function skillAllowlist(skills) {
  return [
    ...skills.entries.map((entry) => skills.prefix + entry.name),
    ...skills.bundled.filter(
      (name) => ![...skills.entries, ...skills.omitted].some((entry) => entry.name === name),
    ),
  ];
}

// A user's slash command, as native names it here; refused if unavailable.
// Other text, a path like /home/u/file included, is an ordinary prompt.
export function nativeCommand(prompt, skills) {
  const typed = /^\/(\S+)/.exec(prompt.trim())?.[1];
  if (typed === undefined) return undefined;
  if (skills.entries.some((entry) => entry.name === typed)) {
    return skills.prefix + typed;
  }
  if (/^cowboy:[a-z][a-z0-9-]*$/.test(typed)) return typed;
  if (/^[a-z][a-z0-9-]*:[a-z][a-z0-9-]*$/i.test(typed)) {
    if (
      (typed.startsWith(skills.prefix) || skills.bundled.includes(typed)) &&
      exposedCommand(typed, skills) !== undefined
    )
      return typed;
  }
  if (!/^[a-z][a-z0-9-]*$/i.test(typed)) return undefined;
  if (exposedCommand(typed, skills) === undefined) {
    throw new Error("This command is unavailable in an execution session");
  }
  return typed;
}

export function initializeRequest(frame, allowlist = []) {
  return {
    ...frame,
    request: {
      subtype: "initialize",
      sdkMcpServers: [],
      toolAliases: {},
      excludeDynamicSections: true,
      skills: allowlist,
      ...(Array.isArray(frame.request.supportedDialogKinds)
        ? { supportedDialogKinds: frame.request.supportedDialogKinds }
        : {}),
    },
  };
}

// Control requests Cowboy answers itself instead of refusing. Cowboy owns
// session titles: the adapter asks the CLI for one at a prompt or turn end,
// and a refusal logged "failed to generate a session title" for every
// session. No title is the adapter's ordinary answer; it then keeps the
// stored summary, as before, without a model request.
export function cowboyControlAnswer(frame) {
  if (frame.request?.subtype !== "generate_session_title") return undefined;
  return {
    type: "control_response",
    response: {
      subtype: "success",
      request_id: frame.request_id,
      response: { title: null },
    },
  };
}

export function allowedControl(request) {
  if (request.subtype === "apply_flag_settings") {
    const settings = request.settings;
    return (
      settings &&
      typeof settings === "object" &&
      !Array.isArray(settings) &&
      Object.entries(settings).every(
        ([name, value]) =>
          (name === "effortLevel" &&
            (value === null || (typeof value === "string" && value.length <= 24))) ||
          (name === "fastMode" && typeof value === "boolean"),
      )
    );
  }
  return new Set([
    "interrupt",
    "set_permission_mode",
    "set_model",
    "set_max_thinking_tokens",
    "rename_session",
    "set_color",
    "mcp_status",
    "get_context_usage",
    "get_session_cost",
    "list_models",
    "get_usage",
    "get_binary_version",
    "get_settings",
    "get_hooks_listing",
    "list_permission_rules",
    "cancel_async_message",
  ]).has(request.subtype);
}

// One native stop flight for a target assignment, whether requested by the
// model, the keeper's Stop control, or a later cancellation reconciliation.
// Target exit proof is committed before the control is sent. A failed stop
// remains pending and retries independently of prompts, in both ACP versions.
export class NativeTaskStops {
  constructor(tools) {
    this.tools = tools;
    this.entries = new Map();
  }

  start(sendStop) {
    this.sendStop = sendStop;
    this.tools.onTaskExitConfirmed = (target) => {
      void this.stop(target).catch(() => {});
    };
    for (const id of Object.keys(this.tools.state.jobs)) {
      void this.tools.notifyTaskCancellation(id).catch(() => {});
    }
  }

  close() {
    this.sendStop = undefined;
    this.tools.onTaskExitConfirmed = undefined;
    for (const entry of this.entries.values()) clearTimeout(entry.timer);
    this.entries.clear();
  }

  state({ id, nativeTaskId }) {
    if (this.tools.readOnly || this.tools.state.jobs[id]?.nativeEnded) return "unconfirmed";
    return this.tools.taskMirrorState(id, nativeTaskId);
  }

  async stop(target) {
    // save() applies mutations before fsync; wait for their durable outcome
    // before inspecting the assignment or submitting a native control.
    await this.tools.saves;
    const { id, nativeTaskId } = target;
    const state = this.state(target);
    let entry = this.entries.get(nativeTaskId);
    if (!this.sendStop || state !== "confirmed_cancelled") {
      if (entry?.id === id && !entry.pending) {
        clearTimeout(entry.timer);
        this.entries.delete(nativeTaskId);
      }
      return state === "acknowledged";
    }
    if (entry && entry.id !== id) return false;
    if (!entry) {
      entry = { id, attempts: 0 };
      this.entries.set(nativeTaskId, entry);
    }
    if (entry.pending) return await entry.pending;
    // During backoff the previous attempt's outcome is still a failure;
    // another caller must not bypass the retry timer.
    if (entry.timer) return false;
    entry.pending = this.attempt(target, entry).finally(() => (entry.pending = undefined));
    return await entry.pending;
  }

  async attempt(target, entry) {
    const { id, nativeTaskId } = target;
    try {
      if (!entry.nativeStopped) {
        await this.sendStop(nativeTaskId);
        entry.nativeStopped = true;
      }
      // If persisting the receipt fails, retry that save, not the native
      // effect that already succeeded.
      await this.tools.acknowledgeTaskMirrorStop(id, nativeTaskId);
      this.entries.delete(nativeTaskId);
      return true;
    } catch {
      await this.tools.saves;
      if (this.sendStop && this.state(target) === "confirmed_cancelled") {
        const delay = Math.min(60000, 2000 * 2 ** Math.min(entry.attempts++, 5));
        entry.timer = setTimeout(() => {
          entry.timer = undefined;
          void this.stop(target).catch(() => {});
        }, delay).unref();
      } else {
        this.entries.delete(nativeTaskId);
      }
      return false;
    }
  }
}

const INTERNAL_CONTROL_PREFIX = "cowboy-internal-";

export async function bridge(
  child,
  tools,
  context,
  memory,
  broker,
  managed,
  moduleReady,
  nativeTaskStops,
  { clientInput = process.stdin, clientOutput = process.stdout } = {},
) {
  let resolveReady, rejectReady;
  const ready = new Promise((resolve, reject) => {
    resolveReady = resolve;
    rejectReady = reject;
  });
  ready.catch(() => {});
  let initial;
  let initialReply;
  let firstNotice = context.hookNotice;
  const pendingInterrupts = new Map();
  // Requests this launcher sends native itself; their replies stay private.
  const internal = new Map();
  const stopNative = (nativeTaskId) =>
    new Promise((resolve, reject) => {
      const id = INTERNAL_CONTROL_PREFIX + randomUUID();
      const settle = (response) => {
        internal.delete(id);
        if (response?.subtype === "success") resolve();
        else reject(new Error("Native task stop did not complete"));
      };
      // Keep the one admitted request until its reply or native transport
      // ends. A slow reply is not a refusal and may contain the only success
      // receipt; do not replay an outstanding native stop on a local timer.
      internal.set(id, settle);
      send(child.stdin, {
        type: "control_request",
        request_id: id,
        request: { subtype: "stop_task", task_id: nativeTaskId },
      }).catch(() => settle());
    });
  const modeRequests = new Map();
  let stage = "initialize";
  let lastAssistant;
  // Native aborts the turn and background agents before it answers an
  // interrupt. Cancelling target processes first lets a held child call
  // return their exit status to a still-running agent, which then continues.
  const interruptCancel = () => {
    let cancelling;
    const cancel = () =>
      (cancelling ??= tools.cancelForeground().then(
        (pending) =>
          pending.length
            ? "Target cancellation is pending; retained task handles: " +
              pending.map((id) => `cowboy-task://${id}`).join(", ")
            : undefined,
        () =>
          "Target cancellation could not be saved; inspect target tasks before retrying commands",
      ));
    // An unresponsive native process must not keep target work alive.
    setTimeout(cancel, 5000).unref();
    return cancel;
  };
  broker.send = (frame) => send(clientOutput, frame);
  broker.onResult = (result) => {
    const mode =
      result.behavior === "allow"
        ? result.updatedPermissions?.find(
            (update) =>
              update.type === "setMode" &&
              update.destination === "session" &&
              update.mode !== "plan",
          )?.mode
        : undefined;
    const request = mode
      ? { subtype: "set_permission_mode", mode }
      : result.behavior === "deny" && result.interrupt === true
        ? { subtype: "interrupt" }
        : undefined;
    if (!request) return;
    const id = INTERNAL_CONTROL_PREFIX + randomUUID();
    if (mode) {
      internal.set(id, (response) => {
        if (response?.subtype === "success") broker.mode = mode;
      });
    } else {
      const cancel = interruptCancel();
      internal.set(id, (response) => {
        if (response?.subtype === "success") cancel();
      });
    }
    send(child.stdin, { type: "control_request", request_id: id, request }).catch(() => {});
  };
  // Readiness crosses the Machine link to the target. A transient overlay
  // stall of 30-60 s is routine on cross-border links; it must delay startup,
  // not fail it. Stay below the Worker's 240 s session/resume deadline.
  const timeout = setTimeout(
    () => rejectReady(new Error("Claude execution module did not initialize")),
    150000,
  );
  // The client sees commands by the names it can type here: the target's
  // skills under their own names, without commands this session refuses.
  const cleanCommands = (frame) => {
    const result = structuredClone(frame);
    const exposed = (name) =>
      typeof name === "string" ? exposedCommand(name, context.skills) : undefined;
    for (const value of [result, result.response?.response]) {
      if (Array.isArray(value?.commands)) {
        value.commands = value.commands.flatMap((command) => {
          const name = exposed(command?.name);
          return name === undefined ? [] : [{ ...command, name }];
        });
      }
    }
    if (result.type === "system" && result.subtype === "init") {
      for (const key of ["slash_commands", "skills"]) {
        if (Array.isArray(result[key])) {
          result[key] = result[key].flatMap((name) => {
            const shown = exposed(name);
            return shown === undefined ? [] : [shown];
          });
        }
      }
    }
    return result;
  };
  const becomeReady = async () => {
    stage = "ready";
    startupPhase("ready");
    clearTimeout(timeout);
    await send(clientOutput, cleanCommands(initialReply));
    if (!managed) nativeTaskStops.start(stopNative);
    resolveReady();
  };
  const input = (async () => {
    for await (const frame of frames(clientInput)) {
      if (frame.type === "control_request" && frame.request.subtype === "initialize") {
        if (initial) throw new Error("Duplicate native initialization");
        initial = initializeRequest(frame, skillAllowlist(context.skills));
        await send(child.stdin, initial);
        continue;
      }
      await ready;
      if (broker.respond(frame)) continue;
      if (frame.type === "control_request") {
        const subtype = frame.request.subtype;
        if (subtype === "set_permission_mode" && frame.request.mode === "plan") {
          await send(clientOutput, {
            type: "control_response",
            response: {
              subtype: "error",
              request_id: frame.request_id,
              error: "Native plan files are not supported in an execution session",
            },
          });
          continue;
        }
        const answered = cowboyControlAnswer(frame);
        if (answered) {
          await send(clientOutput, answered);
          continue;
        }
        if (subtype === "stop_task") await tools.saves;
        const keeperStop =
          !managed &&
          subtype === "stop_task" &&
          tools.nativeKeeperStopTarget(frame.request.task_id);
        if (
          (!keeperStop && !allowedControl(frame.request)) ||
          (managed && managedControlRefused(frame.request))
        ) {
          await send(clientOutput, {
            type: "control_response",
            response: {
              subtype: "error",
              request_id: frame.request_id,
              error: "Execution configuration is owned by Matrix",
            },
          });
          continue;
        }
        if (keeperStop) {
          // Join rather than forwarding a second native request. A success
          // reply to the SDK is also a durable mirror acknowledgement.
          // Keep the client's other controls flowing while this one waits.
          void nativeTaskStops
            .stop(keeperStop)
            .then((stopped) =>
              send(clientOutput, {
                type: "control_response",
                response: {
                  subtype: stopped ? "success" : "error",
                  request_id: frame.request_id,
                  ...(stopped ? {} : { error: "Native task stop did not complete" }),
                },
              }),
            )
            .catch(() => child.kill("SIGTERM"));
          continue;
        }
        if (subtype === "interrupt") {
          pendingInterrupts.set(frame.request_id, interruptCancel());
        }
        if (subtype === "set_permission_mode") {
          modeRequests.set(frame.request_id, frame.request.mode);
        }
      }
      // These local commands can change native tools/settings or launch local
      // helpers. Ordinary text, /compact and harmless local status remain native.
      if (frame.type === "user") {
        const content = frame.message?.content;
        const prompt =
          typeof content === "string"
            ? content
            : Array.isArray(content)
              ? content
                  .filter((item) => item.type === "text")
                  .map((item) => item.text)
                  .join("\n")
              : "";
        if (managed && managedCommandRefused(prompt)) {
          const error = new Error("A managed call instruction cannot be a native command");
          error.cowboyDiagnostic = error.message;
          throw error;
        }
        const command = nativeCommand(prompt, context.skills);
        // A target skill's command reaches native under its plugin name.
        const typed = /^\s*\/(\S+)/.exec(prompt)?.[1];
        if (command !== undefined && command !== typed) {
          const rename = (text) => text.replace(/^(\s*\/)\S+/, (_match, slash) => slash + command);
          const content = frame.message.content;
          if (typeof content === "string") {
            frame.message.content = rename(content);
          } else {
            const first = content.findIndex((item) => item.type === "text");
            content[first] = {
              ...content[first],
              text: rename(content[first].text),
            };
          }
        }
        if (memory && prompt.trim() && !command) {
          const recalled = await memory.begin(claudePrompt(frame));
          if (recalled) {
            const content = frame.message.content;
            frame.message.content = [
              { type: "text", text: recalled },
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
      if (
        stage === "initialize" &&
        frame.type === "control_response" &&
        frame.response.request_id === initial?.request_id
      ) {
        if (frame.response.subtype !== "success") {
          throw new Error("Claude initialization failed");
        }
        initialReply = frame;
        startupPhase("native-initialized");
        // Native runs session.start while it initializes, so the module's
        // receipt normally precedes this reply and is the whole readiness
        // proof. A /cost turn would only wait for every --mcp-config server
        // to connect, which native also does before the first prompt anyway.
        if (moduleReady()) {
          await becomeReady();
          continue;
        }
        // Otherwise /cost (which cannot call a model) makes native run
        // session.start before its result.
        stage = "cost";
        await send(child.stdin, {
          type: "user",
          message: { role: "user", content: "/cost" },
          parent_tool_use_id: null,
          session_id: "",
        });
        continue;
      }
      if (stage === "cost" && frame.type === "result") {
        // A resumed session can first settle an agent notification queued
        // by its previous process. Only one that made no model request may
        // precede readiness; it never reaches the client.
        if (
          frame.origin?.kind === "task-notification" &&
          !frame.is_error &&
          frame.num_turns === 0 &&
          frame.duration_api_ms === 0
        )
          continue;
        if (frame.is_error || frame.local_command !== "cost" || frame.duration_api_ms !== 0)
          throw new Error("Claude readiness command failed");
        // Native awaits session.start before it runs the command, so the
        // module has reported this process's context by now, or never will.
        // Its report is the receipt; asking initialize again adds nothing.
        if (!moduleReady()) {
          const error = new Error("Claude execution module is missing or disabled");
          error.cowboyDiagnostic = error.message;
          throw error;
        }
        await becomeReady();
        continue;
      }
      if (stage === "ready") {
        if (
          frame.type === "assistant" &&
          frame.parent_tool_use_id == null &&
          frame.message?.model !== "<synthetic>"
        )
          lastAssistant = frame;
        // Native validated the round's schema; deliver its result as the
        // turn's final message before the turn ends.
        if (managed?.schema && frame.type === "result") {
          const structured = structuredMessage(frame, lastAssistant);
          if (structured) await send(clientOutput, structured);
        }
        const responseId =
          frame.type === "control_response" ? frame.response.request_id : undefined;
        if (typeof responseId === "string" && responseId.startsWith(INTERNAL_CONTROL_PREFIX)) {
          const settle = internal.get(responseId);
          internal.delete(responseId);
          settle?.(frame.response);
          continue;
        }
        if (modeRequests.has(responseId)) {
          if (frame.response.subtype === "success") {
            broker.mode = modeRequests.get(responseId);
          }
          modeRequests.delete(responseId);
        }
        // Each turn's init reports native's current permission mode.
        if (
          frame.type === "system" &&
          frame.subtype === "init" &&
          typeof frame.permissionMode === "string"
        )
          broker.mode = frame.permissionMode;
        if (frame.type === "control_response" && pendingInterrupts.has(frame.response.request_id)) {
          const cancel = pendingInterrupts.get(frame.response.request_id);
          pendingInterrupts.delete(frame.response.request_id);
          const error = await cancel();
          if (error) {
            await send(clientOutput, {
              type: "control_response",
              response: {
                subtype: "error",
                request_id: frame.response.request_id,
                error,
              },
            });
            continue;
          }
        }
        const observation = claudeObservation(frame);
        if (memory && observation) memory.add(...observation);
        if (memory && frame.type === "result" && !frame.local_command) {
          await memory.finish();
        }
        await send(clientOutput, cleanCommands(targetTaskFrame(frame, tools.state.agents)));
        // Inside the first turn, so it begins none. The adapter shows it to
        // the person. The model does not read it.
        if (firstNotice && frame.type === "system" && frame.subtype === "init") {
          await send(clientOutput, {
            type: "system",
            subtype: "informational",
            level: "warning",
            content: firstNotice,
            uuid: randomUUID(),
            session_id: frame.session_id,
          });
          firstNotice = undefined;
        }
      } else if (frame.type === "control_request") {
        throw new Error("Unexpected native request during execution initialization");
      }
    }
    throw new Error("Native Claude ended");
  })();
  try {
    await Promise.race([input, output, ready.then(() => new Promise(() => {}))]);
  } finally {
    clearTimeout(timeout);
    rejectReady(new Error("Native Claude ended"));
    nativeTaskStops.close();
    for (const settle of internal.values()) settle();
    internal.clear();
  }
}

async function native(args) {
  const { Connection, DiagnosticsClient, readDescriptor } = await import("./connection.mjs");
  const turnNonceFile = process.env[TURN_NONCE_FILE_ENV];
  const executable = process.env[privateCli];
  if (!isAbsolute(executable ?? "")) {
    throw new Error("Claude requires its exact Machine-bound executable");
  }
  if (process.env[EXECUTOR_PROFILE_ENV] === "executor-v1") {
    args = executorNativeArguments(args);
  }
  const descriptorPath = process.env.COWBOY_EXECUTION_DESCRIPTOR;
  const managedProfile = process.env[MANAGED_PROFILE_ENV] === "read-only-v1";
  if (!descriptorPath) {
    // Only a target keeper can enforce the read-only profile.
    if (managedProfile) {
      const error = new Error("A managed Claude call requires a read-only execution environment");
      error.cowboyDiagnostic = error.message;
      throw error;
    }
    return await localMemoryNative(executable, args);
  }
  const descriptor = await readDescriptor(descriptorPath);
  const root = join(
    dirname(descriptorPath),
    ".cowboy-claude-" + bindingKey(descriptor.binding).slice(0, 24),
  );
  await mkdir(root, { mode: 0o700, recursive: true });
  const stat = await lstat(root);
  if (!stat.isDirectory() || stat.mode & 0o077) {
    throw new Error("Invalid private execution directory");
  }
  const stage = await mkdtemp(join(root, "native-"));
  let stageOwner,
    child,
    connection,
    diagnostics,
    modBridge,
    memory,
    tools,
    extensions,
    memoryConfigured;
  try {
    stageOwner = await acquireStageOwner(stage);
    // The endpoint serves one connection; a restarted session can arrive
    // while the previous process's connection is still being torn down.
    // Retry soon at first, within the same ~10 s budget as before.
    for (let attempt = 0, waited = 0; ; attempt++) {
      try {
        connection = await Connection.open(descriptor);
        startupPhase("execution-connected");
        break;
      } catch (error) {
        if (waited >= 10000) throw error;
        startupPhase("execution-retry");
        const delay = Math.min(500, 50 * 2 ** attempt);
        waited += delay;
        await new Promise((resolve) => setTimeout(resolve, delay));
      }
    }
    // Sweep abandoned sibling `native-*` stages whose owner socket proves death.
    sweepStaleNativeStages(root, { exclude: basename(stage) }).catch(() => {});
    tools = new WorkspaceTools(connection, descriptor.binding, join(root, "state.json"));
    tools.useFileBuffers(descriptor.file_buffers);
    await tools.load();
    // The binding, the launch profile and the target's keeper must agree.
    let managed;
    if (managedProfile || connection.managed || descriptor.binding.managed) {
      if (!managedProfile) {
        throw new Error("A managed child must launch in its managed profile");
      }
      const { roundPath } = managedConstraint(descriptor.binding, connection.managed);
      const round = parseRound(await tools.bytes(roundPath));
      managed = { schema: round.output_schema };
    }
    extensions = await sessionExtensions();
    memoryConfigured = managed ? null : await memoryConfiguration("claude", { extensions });
    // A reserved name leaves the session without memory, like any other fault.
    memory = managed ? null : await ZionClient.open(memoryConfigured, descriptor);
    if (memory) {
      const nativeCall = tools.nativeCall.bind(tools);
      tools.nativeCall = async (tool, input, call) => {
        const result = await nativeCall(tool, input, call);
        memory.add(
          "tool",
          JSON.stringify({ tool, input, result }, (key, value) =>
            ["data", "base64"].includes(key) ? undefined : value,
          ),
        );
        return result;
      };
    }
    // Independent target reads, started together: each costs round trips to
    // the executor, and all wait for one startup survey (tools.begin()).
    // Each result is still awaited where it is used.
    // A managed child runs none of the project's hooks, skills or tool
    // servers: each could act outside the reviewed snapshot.
    const contextStarted = tools.context();
    const started = managed
      ? [Promise.resolve({}), Promise.resolve([]), Promise.resolve(undefined)]
      : [tools.projectHooks(), tools.skillFiles(), tools.mcpInputs()];
    for (const result of started) result.catch(() => {});
    const [projectHooksStarted, skillFilesStarted, mcpInputsStarted] = started;
    const context = await contextStarted;
    diagnostics =
      !managed && DiagnosticsClient.isSupported(descriptor)
        ? new DiagnosticsClient(descriptor)
        : undefined;
    // The exact native argv below sets the starting mode before any tool runs.
    const broker = new PermissionBroker("default");
    const nativeTaskStops = new NativeTaskStops(tools);
    modBridge = await startModBridge(tools, {
      permissions: broker,
      onReady: () => startupPhase("module-ready"),
      transcriptRoot: join(process.env.CLAUDE_CONFIG_DIR ?? join(homedir(), ".claude"), "projects"),
      diagnostics,
      readTurnNonce: () => readTurnNonceState(turnNonceFile),
      stopTaskMirror: (target) => nativeTaskStops.stop(target),
    });
    if (process.env.COWBOY_CLAUDE_ACP_V2 === "1" && !managed) {
      const taskBridgeFile = mirrorBridgePath(turnNonceFile);
      if (taskBridgeFile) {
        await writeTurnNonceFile(taskBridgeFile, {
          socketPath: modBridge.socketPath,
          token: modBridge.token,
        });
      }
    }
    context.socketPath = modBridge.socketPath;
    context.diagnostics = Boolean(diagnostics);
    context.turnNonceFile = turnNonceFile ?? null;
    context.bridgeToken = modBridge.token;
    context.descriptions = DESCRIPTIONS;
    context.agents = tools.agentLocators();
    context.hooks = { commands: [], tool: {} };
    const projectHooks = await projectHooksStarted;
    // Native evaluates permission paths against its own working directory.
    context.targetCwd = posix.resolve(descriptor.binding.workspace.cwd);
    context.runtimeCwd = process.cwd();
    context.targetHome = tools.home() ?? null;
    context.memory = memory?.tools ? memoryConfigured.server : undefined;
    const plugin = join(stage, "plugin");
    await mkdir(join(plugin, ".claude-plugin"), { recursive: true });
    await mkdir(join(plugin, "hooks"));
    await writeFile(
      join(plugin, ".claude-plugin", "plugin.json"),
      JSON.stringify({ name: "cowboy-execution", version: "1.0.0" }),
    );
    await writeFile(
      join(plugin, "hooks", "hooks.json"),
      JSON.stringify({ modules: ["./register.js"] }),
    );
    await copyFile(
      new URL("./context-mod.js", import.meta.url),
      join(plugin, "hooks", "register.js"),
    );
    // The target's skills, as a private plugin native loads (skills.mjs).
    const skills = targetSkills(await skillFilesStarted);
    const skillPlugin = skills.entries.length ? join(stage, "target-skills") : undefined;
    context.skills = skillPlugin
      ? await writeSkillPlugin(
          skillPlugin,
          skills,
          "cowboy" + randomUUID().replaceAll("-", ""),
          context.targetCwd,
        )
      : {
          prefix: SKILL_PLUGIN + ":",
          entries: [],
          omitted: skills.omitted,
          bundled: BUNDLED_SKILLS,
          unavailable: UNAVAILABLE_BUNDLED,
        };
    // The target's MCP servers (mcp.mjs): stdio ones run on the target
    // through mcp-proxy.mjs, remote ones are reached from here.
    await tools.stopMcpServers();
    const mcpInputs = managed ? undefined : await mcpInputsStarted;
    const mcp = mcpInputs ? targetMcpServers(mcpInputs) : { entries: [], omitted: [] };
    for (const notice of projectConfigNotices(mcpInputs)) process.stderr.write(notice);
    tools.endStartup();
    startupPhase("target-discovery");
    const mcpEntries = await sessionMcpServers(mcp.entries, {
      extensions,
      managed,
      memory: memory?.tools === true,
      controlPlaneName: "matrix",
      probe: (argv) => {
        tools.connection.assertAgentCli(argv[0]);
        return tools.command(argv, 10000, undefined, { cancelOnError: true });
      },
    });
    tools.mcpServers = new Map(
      mcpEntries
        .filter((entry) => entry.placement === "target")
        .map((entry) => [entry.name, entry]),
    );
    context.mcp = {
      servers: mcpEntries.map((entry) => ({
        name: entry.name,
        prefix: mcpToolPrefix(entry.name),
        placement: entry.placement,
      })),
      omitted: mcp.omitted,
    };
    const memoryConfig = memory || mcpEntries.length ? join(stage, "mcp.json") : undefined;
    let hookSettings;
    let hookPrefix;
    if (Object.keys(projectHooks).length) {
      const proxy = join(stage, "hook-proxy.mjs");
      await copyFile(new URL("./hook-proxy.mjs", import.meta.url), proxy);
      const hooks = projectHookSettings(projectHooks);
      // Native passes each hook command as one argument. The proxy runs
      // registered project commands on the target, anything else locally.
      hookPrefix = join(stage, "hook-prefix.sh");
      await writeFile(
        hookPrefix,
        hookPrefixScript(
          nodeArgv,
          proxy,
          hooks.commands.map((entry) => entry.command),
        ),
        { mode: 0o700, flag: "wx" },
      );
      // SessionStart hooks may persist exports for later Bash commands.
      tools.hookEnvironment = true;
      context.hooks = { commands: hooks.commands, tool: hooks.tool };
      if (hooks.notice) {
        context.hookNotice = hooks.notice;
        process.stderr.write(hooks.notice + "\n");
      }
      hookSettings = join(stage, "project-hooks.json");
      await writeFile(hookSettings, JSON.stringify(hooks.settings), {
        mode: 0o600,
        flag: "wx",
      });
    }
    // Native background tasks that stand for target commands left running
    // run this waiter, so native delivers their completion notifications.
    if (backgroundOff()) context.backgroundOff = true;
    else context.taskWait = await taskWaitCommand(stage);
    const contextPath = join(stage, "context.json");
    await writeFile(contextPath, JSON.stringify(context), {
      mode: 0o600,
      flag: "wx",
    });
    if (memoryConfig) {
      await writeFile(
        memoryConfig,
        JSON.stringify({
          mcpServers: {
            ...nativeMcpServers(mcpEntries, await mcpRelay(stage, contextPath)),
            ...(memory?.tools ? { [memoryConfigured.server]: memory.mcp() } : {}),
          },
        }),
        { mode: 0o600, flag: "wx" },
      );
    }
    const environment = {
      ...process.env,
      COWBOY_CLAUDE_CONTEXT: contextPath,
      ...(hookPrefix ? { CLAUDE_CODE_SHELL_PREFIX: hookPrefix } : {}),
      CLAUDE_CODE_DISABLE_AUTO_MEMORY: "1",
      ...toolStreamingEnvironment(process.env),
      ...nativeRuntimeEnvironment(process.env),
      ...promptCacheEnvironment(process.env),
      // Native tool bodies never run for project operations. Keep local
      // checkpoints disabled; context-mod.js drops the attachments that
      // describe this machine's files and projects target context instead.
      DISABLE_TELEMETRY: "1",
      DISABLE_ERROR_REPORTING: "1",
      DISABLE_AUTOUPDATER: "1",
      CLAUDE_CODE_DISABLE_FILE_CHECKPOINTING: "1",
      DISABLE_FILE_CHECKPOINTING: "1",
    };
    // Mods' HTTP API also applies this flag to Unix sockets. Keep individual
    // telemetry/error-reporting/update switches disabled while allowing the
    // private execution socket. Never change the user's persisted settings.
    delete environment.CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC;
    scrubNativeEnvironment(environment, { keepContext: true, bound: true });
    const ordinaryArgv = nativeArguments(
      args,
      plugin,
      memoryConfig,
      hookSettings,
      skillPlugin,
      memory ? memoryToolNames(memoryConfigured) : [],
    );
    // A managed child cannot call; every ordinary session learns to.
    const nativeArgv = managed
      ? managedNativeArguments(ordinaryArgv, managed.schema)
      : [...ordinaryArgv, "--append-system-prompt", agentCallsPrompt(extensions)];
    broker.mode = startingPermissionMode(nativeArgv);
    startupPhase("native-spawn");
    child = spawn(executable, nativeArgv, {
      env: environment,
      stdio: ["pipe", "pipe", "inherit"],
    });
    for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
      process.on(signal, () => child.kill(signal));
    }
    const exit = new Promise((resolve, reject) => {
      child.once("error", reject);
      child.once("exit", (code) => resolve(code ?? 1));
    });
    bridge(
      child,
      tools,
      context,
      memory,
      broker,
      managed,
      modBridge.moduleReady,
      nativeTaskStops,
    ).catch((error) => {
      process.stderr.write(
        (error.cowboyDiagnostic ??
          "Matrix Claude execution initialization or transport failed; local fallback is disabled") +
          "\n",
      );
      child.kill("SIGTERM");
    });
    process.exitCode = await exit;
    process.stdin.destroy();
  } finally {
    child?.kill("SIGTERM");
    // Target MCP servers end with the session, as natively.
    await tools?.stopMcpServers(true).catch(() => {});
    await tools?.drainHookRemovals?.(2000).catch(() => {});
    diagnostics?.close();
    connection?.close();
    await memory?.close();
    await modBridge?.close();
    await rm(stage, { recursive: true, force: true });
    await stageOwner?.close();
  }
}

export async function main(args) {
  dropPreloadedAllocator(process.env);
  const inspect = args.slice(1);
  if (
    args[0] === "--cowboy-private-cli" &&
    (JSON.stringify(inspect) === '["--version"]' ||
      JSON.stringify(inspect) === '["auth","status","--json"]')
  ) {
    const executable = process.env[privateCli];
    if (!isAbsolute(executable ?? "")) {
      throw new Error("Missing exact Claude executable");
    }
    // The ACP adapter probes account status concurrently with session startup.
    // Native authentication belongs to OVH and must not occupy the one target
    // execution connection (or be mistaken for an Agent tool invocation).
    const environment = scrubNativeEnvironment({ ...process.env }, { bound: true });
    const child = spawn(executable, inspect, {
      env: environment,
      stdio: "inherit",
    });
    process.exitCode = await new Promise((resolve, reject) => {
      child.once("error", reject);
      child.once("exit", (code) => resolve(code ?? 1));
    });
    return;
  }
  if (args[0] === "--cowboy-private-cli") return await native(args.slice(1));
  // The adapter entry: only the signed managed profile selects a managed
  // native session; an inherited variable never does.
  const selected = managedArguments(args);
  const delegated = executorArguments(selected.args);
  if (selected.managed && delegated.executor)
    throw new Error("Managed and executor profiles are mutually exclusive");
  args = delegated.args;
  delete process.env[EXECUTOR_PROFILE_ENV];
  if (delegated.executor) process.env[EXECUTOR_PROFILE_ENV] = "executor-v1";
  delete process.env[MANAGED_PROFILE_ENV];
  if (selected.managed) process.env[MANAGED_PROFILE_ENV] = "read-only-v1";
  const inspection = args.length === 1 && ["--version", "-V", "--help", "-h"].includes(args[0]);
  if (
    !inspection &&
    (delegated.executor ||
      process.env.COWBOY_EXECUTION_DESCRIPTOR ||
      (process.env.MATRIX_CALL_CONTEXT ?? process.env.COWBOY_CALL_CONTEXT) ||
      (await memoryConfiguration("claude")))
  ) {
    if (!isAbsolute(process.env.CLAUDE_CODE_EXECUTABLE ?? "")) {
      throw new Error("Missing exact Claude executable");
    }
    process.env[privateCli] = process.env.CLAUDE_CODE_EXECUTABLE;
    process.env.CLAUDE_CODE_EXECUTABLE = fileURLToPath(
      new URL("../bin/cowboy-configured-cli", import.meta.url),
    );
    // Only a bound session's private CLI reports milestones; a Matrix-only
    // local session runs native Claude itself and gets no trace socket.
    if (process.env.COWBOY_EXECUTION_DESCRIPTOR) {
      try {
        process.env[STARTUP_TRACE] = startupTrace().path;
      } catch {
        // Milestones are diagnostics; startup continues without them.
      }
      try {
        const nonceDir = mkdtempSync(join(tmpdir(), "cowboy-claude-nonce-"));
        process.env[TURN_NONCE_FILE_ENV] = join(nonceDir, "turn-nonce.json");
        process.once("exit", () => rmSync(nonceDir, { recursive: true, force: true }));
      } catch {
        // Diagnostics nonce channel is fail-open; startup continues without it.
      }
      // Off the startup path; a failure leaves the directories in place.
      sweepStaleRuntimeDirectories().catch(() => {});
    }
  }
  const upstream = fileURLToPath(
    new URL("./node_modules/@agentclientprotocol/claude-agent-acp/dist/index.js", import.meta.url),
  );
  process.argv = [process.execPath, upstream, ...args];
  const useV2 = process.env.COWBOY_CLAUDE_ACP_V2 === "1" && !inspection;
  process.env.CLAUDE_AGENT_ACP_PROTOCOL = useV2 ? "auto" : "v1";
  const directory = pathToFileURL(upstream);
  const { ClaudeAcpAgent } = await import(new URL("./v1/acp-agent.js", directory));
  const { IdleCompaction } = await import(new URL("./idle-compaction.js", directory));
  advertiseCurrentTurn(ClaudeAcpAgent);
  installPostEditDiagnostics(ClaudeAcpAgent);
  installConfigurationEquivalence(ClaudeAcpAgent);
  disableIdleCompaction(IdleCompaction);
  if (useV2) {
    const { installCowboyHooks } = await import(new URL("./v2/cowboy.js", directory));
    installCowboyHooks(cowboyV2Hooks({ readOnly: selected.managed }));
  }
  await import(upstream);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main(process.argv.slice(2)).catch((error) => {
    process.stderr.write(
      (error.cowboyDiagnostic ??
        "Matrix Claude execution binding failed; local fallback is disabled" +
          ` (${String(error?.message ?? error).slice(0, 500)})`) + "\n",
    );
    process.exitCode = 1;
    process.stdin.destroy();
  });
}
