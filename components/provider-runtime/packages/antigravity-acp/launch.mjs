// agy-proxy is the Antigravity ACP entry point. The signed Provider profile
// selects the execution mode, and the worker-private descriptor binds the
// session to its Cowboy execution target. The proxy validates both before
// starting agy. Before answering initialize it also checks the target profile,
// facade tools, hooks and workspace projection.
import { spawn } from "node:child_process";
import { createHmac, randomBytes, randomUUID } from "node:crypto";
import { constants, existsSync, lstatSync, readdirSync, realpathSync } from "node:fs";
import {
  access,
  chmod,
  link,
  lstat,
  mkdir,
  mkdtemp,
  open,
  readdir,
  readFile,
  rename,
  rm,
  rmdir,
  symlink,
  unlink,
  writeFile,
} from "node:fs/promises";
import { createConnection, createServer } from "node:net";
import { homedir } from "node:os";
import { dirname, isAbsolute, join, posix, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { Connection } from "../../execution-connection.mjs";
import {
  DIRECT_NATIVE,
  DIRECT_NATIVE_MCP_SERVERS_ENV,
  DIRECT_NATIVE_PROFILE_ENV,
} from "./direct-native-policy.mjs";
import { DirectNativeModeFile, DIRECT_NATIVE_MODE_FILE_ENV } from "./direct-native-mode-file.mjs";
import {
  nativeDevelopmentEnvironment,
  stageNativeGeminiConfig,
  nativeRealHome,
  nativeRuntime,
  nativeWorktree,
  nativeSettingsBytes,
  prepareNativeExtensions,
} from "./direct-native-runtime.mjs";
import { AgyLog } from "./evidence.mjs";
import { DiagnosticsClient } from "../../diagnostics-client.mjs";
import { Extensions } from "./extensions.mjs";
import { READ_ONLY_SUBAGENT_TOOLS, WRITABLE_SUBAGENT_TOOLS } from "./facade-tools.mjs";
import { Facade, serveMcp } from "./facade.mjs";
import { URL_FETCH_CONFINED_ENV } from "./hook.mjs";
import {
  MANAGED_FACADE_TOOLS,
  hookEnvironment,
  MANAGED_ROUTING,
  launchManagedMode,
  managedArguments,
  managedMode,
} from "./managed.mjs";
import { callGuidance, EXECUTOR_ROLE_PROMPT, openMemory } from "./memory.mjs";
import {
  buildProjection,
  childProjection,
  probeReadiness,
  STARTUP_PROBE_TTL_MS,
  withUnavailableSkills,
} from "./projection.mjs";
import { AcpProxy } from "./proxy.mjs";

/** How long the proxy waits for in-flight execution requests before it
 * closes the connection at exit (design L1c). */
const DRAIN_MS = 10_000;

export const AGY_ARGUMENTS = Object.freeze([
  "acp",
  "--disable-telemetry",
  "--include-default-customizations=false",
]);
const EXPECTED_TOOLS = [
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
];
const MAX_FRAME = 32 * 1024 * 1024;
/** V8 size-optimized heap flag for fallback Node helper invocations. */
export const NODE_FLAGS = Object.freeze(["--optimize-for-size"]);

// Like the execution mode, this role comes only from the signed launch
// arguments, not ambient environment or caller-supplied session settings.
export const DELEGATION_PROFILE_FLAG = "--cowboy-delegation-profile=executor-v1";
export { EXECUTOR_ROLE_PROMPT };

export function delegationProfile(args) {
  const flags = args.filter(
    (arg) =>
      arg === "--cowboy-delegation-profile" || arg.startsWith("--cowboy-delegation-profile="),
  );
  if (flags.length === 0) return undefined;
  if (flags.length !== 1 || flags[0] !== DELEGATION_PROFILE_FLAG) {
    throw new Error("Unsupported or duplicate Matrix delegation profile");
  }
  return "executor-v1";
}

function checkDelegationProfile(profile, managed, descriptor) {
  if (profile !== "executor-v1") return;
  if (managed) {
    throw new Error("An Antigravity executor-v1 delegation cannot combine with a managed profile");
  }
  for (const policy of ["subagent_policy", "swarm_policy", "workflow_agent_policy"]) {
    if (descriptor?.[policy] !== undefined) {
      throw new Error(`An Antigravity executor-v1 delegation cannot carry a ${policy}`);
    }
  }
}

/**
 * Strip the host jemalloc preload the `bin/agy-proxy` wrapper enables for
 * Node only, so vendor `agy` and any child process keep their clean default
 * allocator environment.
 */
export function dropPreloadedAllocator(environment) {
  if (!environment || environment.COWBOY_NODE_ALLOCATOR !== "jemalloc") return;
  delete environment.LD_PRELOAD;
  delete environment.MALLOC_CONF;
  delete environment.COWBOY_NODE_ALLOCATOR;
}

async function isExecutable(path) {
  if (typeof path !== "string" || path.length === 0) return false;
  return await access(path, constants.X_OK).then(
    () => true,
    () => false,
  );
}

/**
 * Paths of the Antigravity runtime components. Detects both the legacy
 * account-sandbox archive layout (`proxy/app` under `<archive>`) and the
 * direct installed Cowboy plugin layout (`provider_adapter-antigravity-proxy/content/app`).
 */
export function runtimePaths(appDirectory) {
  const contentRoot = resolve(appDirectory, "..");
  const nativeRelay = join(contentRoot, "bin", "cowboy-agy-relay");
  const archive = resolve(appDirectory, "..", "..");
  const isArchive =
    existsSync(join(archive, "cowboy-runtime.json")) || existsSync(join(archive, "bin", "agy"));
  if (isArchive) {
    return {
      direct: false,
      archive,
      agy: join(archive, "bin", "agy"),
      hook: join(archive, "bin", "agy-hook"),
      hooks: join(archive, "policy", "hooks.json"),
      settings: join(archive, "policy", "settings.json"),
      relay: join(appDirectory, "facade-relay.mjs"),
      nativeRelay,
    };
  }
  return {
    direct: true,
    archive: contentRoot,
    agy: resolve(contentRoot, "..", "..", "provider_cli-antigravity", "content", "antigravity"),
    hook: join(appDirectory, "hook.mjs"),
    hooks: join(appDirectory, "hooks.json"),
    settings: join(appDirectory, "settings.json"),
    relay: join(appDirectory, "facade-relay.mjs"),
    nativeRelay,
  };
}

function validEndpoint(endpoint, direct) {
  if (typeof endpoint !== "string") return false;
  if (endpoint.startsWith("unix:/")) return true;
  if (direct && /^ws:\/\/127\.0\.0\.1:\d+$/.test(endpoint)) return true;
  return false;
}

/**
 * Read and validate the execution descriptor passed either directly via
 * `COWBOY_EXECUTION_DESCRIPTOR` (loopback TCP or Unix socket, 0600 file) or
 * via `CREDENTIALS_DIRECTORY/descriptor` (legacy account-sandbox credential).
 */
export async function readDescriptor(credentials, descriptorPath) {
  const direct = typeof descriptorPath === "string" && descriptorPath.length > 0;
  let path;
  if (direct) {
    if (!isAbsolute(descriptorPath)) {
      throw new Error("no execution descriptor credential");
    }
    path = descriptorPath;
  } else {
    if (typeof credentials !== "string" || !isAbsolute(credentials)) {
      throw new Error("no execution descriptor credential");
    }
    path = join(credentials, "descriptor");
  }
  const stat = await lstat(path);
  // Direct worker descriptors are strictly 0600; systemd LoadCredential files
  // are root:root 0440 with an ACL for the unit's user.
  const forbiddenMode = direct ? 0o077 : 0o027;
  if (!stat.isFile() || stat.size > 32768 || stat.mode & forbiddenMode) {
    throw new Error("execution descriptor must be a private regular file");
  }
  const descriptor = JSON.parse(await readFile(path, "utf8"));
  if (
    descriptor?.schema !== 1 ||
    descriptor.binding?.schema !== 1 ||
    !validEndpoint(descriptor.endpoint, direct) ||
    !/^[a-f0-9]{64}$/.test(descriptor.bearer_token ?? "") ||
    !/^[a-zA-Z0-9_-]{1,128}$/.test(descriptor.binding.environment?.id ?? "") ||
    !isAbsolute(descriptor.binding.workspace?.cwd ?? "")
  ) {
    throw new Error("unsupported execution descriptor");
  }
  if (descriptor.managed_session_id !== undefined) {
    if (
      typeof descriptor.managed_session_id !== "string" ||
      descriptor.managed_session_id.length === 0 ||
      descriptor.managed_session_id.length > 256 ||
      /[\x00-\x1f\x7f]/.test(descriptor.managed_session_id)
    ) {
      throw new Error("unsupported execution descriptor managed_session_id");
    }
  }
  if (descriptor.subagent_policy !== undefined) {
    const policy = descriptor.subagent_policy;
    if (
      !policy ||
      typeof policy !== "object" ||
      Array.isArray(policy) ||
      typeof policy.parent_session_id !== "string" ||
      policy.parent_session_id.length === 0 ||
      policy.parent_session_id.length > 128 ||
      /[\x00-\x1f\x7f]/.test(policy.parent_session_id) ||
      typeof policy.read_only !== "boolean" ||
      typeof policy.allow_mcp !== "boolean"
    ) {
      throw new Error("unsupported execution descriptor subagent_policy");
    }
  }
  if (descriptor.swarm_policy !== undefined) {
    if (descriptor.subagent_policy !== undefined) {
      throw new Error("execution descriptor cannot carry both subagent_policy and swarm_policy");
    }
    const policy = descriptor.swarm_policy;
    const validId = (v) =>
      typeof v === "string" && v.length > 0 && v.length <= 128 && /^[A-Za-z0-9_-]+$/.test(v);
    const validName = (v) =>
      typeof v === "string" &&
      v.length > 0 &&
      v.length <= 24 &&
      /^[a-z0-9][a-z0-9_-]*$/.test(v) &&
      v !== "all" &&
      v !== "coordinator" &&
      !v.startsWith("coordinator-");
    if (
      !policy ||
      typeof policy !== "object" ||
      Array.isArray(policy) ||
      !validId(policy.swarm_id) ||
      !validId(policy.coordinator_session_id) ||
      !validId(policy.member_id) ||
      !validName(policy.member_name) ||
      (policy.depth !== 1 && policy.depth !== 2) ||
      typeof policy.read_only !== "boolean" ||
      typeof policy.allow_mcp !== "boolean"
    ) {
      throw new Error("unsupported execution descriptor swarm_policy");
    }
  }
  if (descriptor.workflow_agent_policy !== undefined) {
    if (descriptor.subagent_policy !== undefined || descriptor.swarm_policy !== undefined) {
      throw new Error(
        "execution descriptor cannot combine workflow_agent_policy with subagent_policy or swarm_policy",
      );
    }
    const policy = descriptor.workflow_agent_policy;
    const validId = (v) =>
      typeof v === "string" && v.length > 0 && v.length <= 128 && /^[A-Za-z0-9_-]+$/.test(v);
    if (
      !policy ||
      typeof policy !== "object" ||
      Array.isArray(policy) ||
      !validId(policy.workflow_id) ||
      !validId(policy.agent_id) ||
      !validId(policy.parent_session_id) ||
      typeof policy.read_only !== "boolean" ||
      typeof policy.allow_mcp !== "boolean"
    ) {
      throw new Error("unsupported execution descriptor workflow_agent_policy");
    }
  }
  return descriptor;
}

function shellQuote(value) {
  return `'${String(value).replaceAll("'", "'\"'\"'")}'`;
}

/**
 * Build the Layer 2 `settings.json` bytes for direct worker-unit mode (where no
 * kernel `IPAddressDeny=` sandbox exists): preserve every base deny rule and
 * add `read_url(*)` and `download_url(*)` so `agy`'s own permission engine
 * independently refuses URL fetches even if the hook layer fails.
 */
export function directSettingsBytes(rawSettings) {
  const parsed = JSON.parse(
    Buffer.isBuffer(rawSettings) ? rawSettings.toString("utf8") : String(rawSettings),
  );
  const permissions =
    parsed.permissions &&
    typeof parsed.permissions === "object" &&
    !Array.isArray(parsed.permissions)
      ? { ...parsed.permissions }
      : {};
  const deny = Array.isArray(permissions.deny) ? [...permissions.deny] : [];
  for (const rule of ["read_url(*)", "download_url(*)"]) {
    if (!deny.includes(rule)) deny.push(rule);
  }
  permissions.deny = deny;
  return Buffer.from(
    `${JSON.stringify({ ...parsed, permissions }, null, 2)}
`,
    "utf8",
  );
}

async function atomicInstallPolicy(target, bytes) {
  const existing = await lstat(target).catch(() => undefined);
  if (
    existing?.isFile() &&
    !existing.isSymbolicLink() &&
    (existing.mode & 0o777) === 0o600 &&
    (await readFile(target).catch(() => undefined))?.equals(bytes)
  ) {
    return;
  }
  await mkdir(dirname(target), { recursive: true, mode: 0o700 });
  const temp = `${target}.cowboy.${process.pid}.${randomUUID().slice(0, 8)}`;
  await writeFile(temp, bytes, { mode: 0o600 });
  try {
    await chmod(temp, 0o600);
    await rename(temp, target);
  } catch (error) {
    await unlink(temp).catch(() => {});
    throw error;
  }
}

/**
 * Validate Cowboy's hooks and settings policy files. In sandbox mode they are
 * bind-mounted read-only over `$HOME`; in direct worker-unit mode they are
 * atomically installed (0600) into `$HOME`, with `read_url(*)` and
 * `download_url(*)` added to `settings.json` as Layer 2 SSRF defense.
 */
export async function checkPolicy(home, paths, mode) {
  // `agy` silently runs without hooks when hooks.json does not parse, so the
  // gate's exact shape is checked before anything runs.
  const hooksBytes = await readFile(paths.hooks);
  const gate = JSON.parse(hooksBytes.toString("utf8"))?.["cowboy-facade-gate"];
  const hook = gate?.PreToolUse?.[0]?.hooks?.[0];
  if (gate?.PreToolUse?.[0]?.matcher !== "*" || hook?.command !== "agy-hook") {
    throw new Error("the PreToolUse gate is not Matrix's");
  }
  const settingsBytes = await readFile(paths.settings);
  JSON.parse(settingsBytes.toString("utf8"));
  const installed = [
    [join(home, ".gemini", "config", "hooks.json"), paths.hooks],
    [join(home, ".gemini", "antigravity-cli", "settings.json"), paths.settings],
  ];
  if (paths.direct) {
    await atomicInstallPolicy(installed[0][0], hooksBytes);
    const directSettings = directSettingsBytes(settingsBytes);
    await atomicInstallPolicy(
      installed[1][0],
      mode === DIRECT_NATIVE ? nativeSettingsBytes(directSettings) : directSettings,
    );
    await access(paths.hook, constants.R_OK);
    return;
  }
  for (const [path, source] of installed) {
    const stat = await lstat(path).catch(() => undefined);
    if (!stat?.isFile()) throw new Error(`policy file ${path} is missing`);
    if (!(await readFile(path)).equals(await readFile(source))) {
      throw new Error(`policy file ${path} differs from the runtime's`);
    }
    if (
      await access(path, constants.W_OK).then(
        () => true,
        () => false,
      )
    ) {
      throw new Error(`policy file ${path} is writable`);
    }
  }
  await access(paths.hook, constants.X_OK);
}

function isPidAlive(pid) {
  if (!Number.isInteger(pid) || pid <= 0) return true;
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return error?.code !== "ESRCH";
  }
}

/**
 * Best-effort retention sweep for old `acp-server-*-<pid>.log` files (>14 days)
 * in direct mode's persistent `$HOME/.gemini/antigravity-cli/log`. Skips any
 * log whose PID still exists (or matches `excludePid`), symlinks, and files
 * without a recognizable PID suffix so a long-lived `agy` never loses its log.
 */
export async function sweepOldLogs(
  home,
  { maxAgeMs = 7 * 24 * 60 * 60 * 1000, excludePid, pidAlive = isPidAlive } = {},
) {
  const dir = join(home, ".gemini", "antigravity-cli", "log");
  const names = await readdir(dir).catch(() => []);
  const cutoff = Date.now() - maxAgeMs;
  for (const name of names) {
    const match = /^acp-server-.*-(\d+)\.log$/.exec(name);
    if (!match) continue;
    const pid = Number(match[1]);
    if (pid === excludePid || pidAlive(pid)) continue;
    const full = join(dir, name);
    const info = await lstat(full).catch(() => undefined);
    if (info?.isFile() && info.mtimeMs < cutoff) {
      await unlink(full).catch(() => {});
    }
  }
}

const RUNTIME_DIR_RE = /^cowboy-agy-[A-Za-z0-9]{6}$/;
const DARWIN_RUNTIME_DIR_RE = /^cb-agy-[A-Za-z0-9]{6}$/;
const LEGACY_BIN_DIR_RE = /^cowboy-agy-bin-[A-Za-z0-9]{6}$/;
const LEGACY_FACADE_DIR_RE = /^cowboy-facade-[A-Za-z0-9]{6}$/;
const OWNER_SOCKET_NAME = "owner.sock";

export function unixSocketPathFits(path, platform = process.platform) {
  const capacity = platform === "darwin" ? 104 : 108;
  return Buffer.byteLength(path) + 1 <= capacity;
}

export async function createRuntimeDirectory(tmpRoot, platform = process.platform) {
  // Keep both sockets and their crash-cleanup evidence under the same short
  // private directory on Darwin, even when the vendor's TMPDIR is long.
  const prefix = platform === "darwin" ? "/tmp/cb-agy-" : join(tmpRoot, "cowboy-agy-");
  const directory = await mkdtemp(prefix);
  try {
    await chmod(directory, 0o700);
    const info = await lstat(directory);
    if (!info.isDirectory() || info.uid !== process.getuid?.() || (info.mode & 0o777) !== 0o700) {
      throw new Error("Antigravity runtime directory must be private and owned by the proxy");
    }
    return directory;
  } catch (error) {
    await rmdir(directory).catch(() => {});
    throw error;
  }
}

/**
 * Bind an unref'd per-instance owner socket inside `temporary`. While this
 * proxy process lives, any probe gets a live connection; after a SIGKILL or
 * crash the stale socket inode returns `ECONNREFUSED`, giving future launches
 * kernel-level proof that the directory's owner is dead.
 */
export async function openOwnerSocket(temporary) {
  const socketPath = join(temporary, OWNER_SOCKET_NAME);
  if (!unixSocketPathFits(socketPath)) throw new Error("owner socket path is too long");
  const server = createServer((socket) => {
    socket.on("error", () => {});
    socket.end();
  });
  server.on("error", () => {});
  await new Promise((resolveListen, rejectListen) => {
    server.once("error", rejectListen);
    server.listen(socketPath, () => {
      server.off("error", rejectListen);
      resolveListen();
    });
  });
  await chmod(socketPath, 0o600);
  server.unref();
  return {
    socketPath,
    close: () => new Promise((done) => server.close(() => done())),
  };
}

function probeSocketState(socketPath, platform) {
  if (!unixSocketPathFits(socketPath, platform)) return Promise.resolve("unknown");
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
    connection.setTimeout(1500, () => settle("unknown"));
  });
}

async function runtimeDirSockets(directory) {
  const ownerSocket = join(directory, OWNER_SOCKET_NAME);
  const ownerInfo = await lstat(ownerSocket).catch(() => undefined);
  if (ownerInfo?.isSocket()) return [ownerSocket];
  const entries = await readdir(directory).catch(() => []);
  const sockets = [];
  for (const entry of entries) {
    if (!LEGACY_FACADE_DIR_RE.test(entry)) continue;
    const candidate = join(directory, entry, "facade.sock");
    const info = await lstat(candidate).catch(() => undefined);
    if (info?.isSocket()) sockets.push(candidate);
  }
  return sockets;
}

/**
 * Best-effort cleanup of orphaned temporary runtime directories
 * owned by this UID. Removes a runtime directory ONLY when at least one owner
 * or legacy facade socket inside it proves `ECONNREFUSED` (dead owner) and none
 * is live or unknown. Also reaps legacy `cowboy-agy-bin-*` shim-only dirs from
 * pre-0.2.50 generations after a conservative grace period.
 */
export async function sweepStaleRuntimeDirs(
  tmpRoot,
  {
    currentDir,
    olderThanMs = 10 * 60 * 1000,
    legacyBinOlderThanMs = 24 * 60 * 60 * 1000,
    now = Date.now(),
    uid = process.getuid?.(),
    platform = process.platform,
  } = {},
) {
  const names = await readdir(tmpRoot).catch(() => []);
  const isDarwin = platform === "darwin";
  const runtimeDirPattern = isDarwin ? DARWIN_RUNTIME_DIR_RE : RUNTIME_DIR_RE;
  let removed = 0;
  for (const name of names) {
    const isRuntime = runtimeDirPattern.test(name);
    const isLegacyBin = !isDarwin && !isRuntime && LEGACY_BIN_DIR_RE.test(name);
    if (!isRuntime && !isLegacyBin) continue;
    const directory = join(tmpRoot, name);
    if (currentDir && directory === currentDir) continue;
    try {
      const info = await lstat(directory);
      if (!info.isDirectory() || (uid !== undefined && info.uid !== uid)) continue;
      if (isDarwin && (info.mode & 0o777) !== 0o700) continue;
      if (isRuntime) {
        if (now - info.mtimeMs < olderThanMs) continue;
        const sockets = await runtimeDirSockets(directory);
        if (sockets.length === 0) continue;
        const states = await Promise.all(
          sockets.map((socket) => probeSocketState(socket, platform)),
        );
        if (!states.every((state) => state === "dead")) continue;
      } else {
        if (now - info.mtimeMs < legacyBinOlderThanMs) continue;
        const children = await readdir(directory).catch(() => undefined);
        if (!children || children.length > 1 || !children.every((c) => c === "agy-hook")) continue;
      }
      await rm(directory, { recursive: true, force: true });
      removed += 1;
    } catch {
      // Directory raced with another process; leave it untouched.
    }
  }
  return removed;
}

/**
 * What the system prompt says about the session's extensions: they are tools
 * of the `matrix` server, with each server's own instructions and the
 * installed call guidance.
 */
export function extensionGuidance(extensions, { executor = false } = {}) {
  const notes = extensions?.instructions() ?? "";
  const calls = executor ? EXECUTOR_ROLE_PROMPT : callGuidance(extensions?.guidance);
  if (!notes && !calls && !extensions?.tools().length) return "";
  return [
    "<matrix_extensions>",
    "Matrix control-plane MCP, the folder's MCP servers and memory are tools of the `matrix` MCP server here (mcp_matrix_<tool>).",
    calls,
    notes,
    "</matrix_extensions>",
  ]
    .filter(Boolean)
    .join("\n");
}

/** The unit-private target-path directory `agy` sees must hold nothing. */
export function checkMirror(cwd) {
  if (!isAbsolute(cwd)) throw new Error("session cwd must be absolute");
  let entries;
  try {
    entries = readdirSync(cwd);
  } catch (error) {
    if (error.code === "ENOENT") return;
    throw new Error("the runtime directory at the session path is unusable");
  }
  if (entries.length) throw new Error("the runtime directory at the session path is not empty");
}

function normalizeAbsolute(pathValue) {
  const normalized = posix.normalize(pathValue);
  return normalized.length > 1 && normalized.endsWith("/") ? normalized.slice(0, -1) : normalized;
}

function isWithinRoot(pathValue, root) {
  return pathValue === root || pathValue.startsWith(`${root}/`);
}

/**
 * Choose the `cwd` forwarded to `agy` in direct worker-unit mode.
 *
 * When `targetCwd` does not exist on the runtime Machine (the normal split
 * Hawk/Falcon -> OVH case) or is an empty real directory outside runtime-host
 * home/temp roots, keep `targetCwd` so `agy`'s `<user_information>` matches
 * the target workspace path while seeing zero local files. When `targetCwd`
 * collides with a non-empty, non-directory, symlinked, unreadable, or
 * runtime-home path on the runtime Machine (such as `/tmp` or a co-located
 * target), substitute the proxy's private empty `emptyDir` instead of
 * refusing the session or letting `agy` discover local files.
 */
export function resolveDirectAgentCwd(cwd, { emptyDir, avoidRoots = [] } = {}) {
  if (!isAbsolute(cwd)) throw new Error("session cwd must be absolute");
  if (!emptyDir || !isAbsolute(emptyDir)) throw new Error("empty workspace dir must be absolute");
  const normalized = normalizeAbsolute(cwd);
  const blocked = new Set();
  for (const root of avoidRoots) {
    if (typeof root !== "string" || !isAbsolute(root)) continue;
    const normRoot = normalizeAbsolute(root);
    if (normRoot !== "/") blocked.add(normRoot);
    try {
      const realRoot = normalizeAbsolute(realpathSync(root));
      if (realRoot !== "/") blocked.add(realRoot);
    } catch {}
  }
  for (const root of blocked) {
    if (isWithinRoot(normalized, root)) return emptyDir;
  }
  let stat;
  try {
    stat = lstatSync(normalized);
  } catch (error) {
    if (error?.code === "ENOENT") return cwd;
    return emptyDir;
  }
  if (!stat.isDirectory() || stat.isSymbolicLink()) return emptyDir;
  try {
    return readdirSync(normalized).length === 0 ? cwd : emptyDir;
  } catch {
    return emptyDir;
  }
}

/** The per-account secret that keys session fences, beside `agy`'s own state. */
export const FENCE_KEY_NAME = ".cowboy-fence-key";
const FENCE_KEY_BYTES = 32;
/** The stable empty directory `agy` runs in when it has no worktree. */
export const EMPTY_WORKSPACE_NAME = "empty-workspace";

function antigravityStateDir(home) {
  return typeof home === "string" && isAbsolute(home)
    ? join(home, ".gemini", "antigravity-cli")
    : undefined;
}

/**
 * Verify that `home`, `<home>/.gemini`, and `<home>/.gemini/antigravity-cli`
 * are real non-symlink directories owned by this user (creating missing
 * components step-by-step without traversing symlinks). Returns `undefined`
 * when any component is a symlink, wrong owner, or unusable.
 */
async function ensureVerifiedStateDir(home, { create = false } = {}) {
  const target = antigravityStateDir(home);
  if (!target) return undefined;
  const uid = process.getuid?.();
  const homeStat = await lstat(home).catch(() => undefined);
  if (!homeStat?.isDirectory() || homeStat.isSymbolicLink()) return undefined;
  if (uid !== undefined && homeStat.uid !== uid) return undefined;
  let current = home;
  for (const segment of [".gemini", "antigravity-cli"]) {
    current = join(current, segment);
    let stat = await lstat(current).catch((error) => {
      if (error?.code === "ENOENT") return null;
      throw error;
    });
    if (stat === null) {
      if (!create) return undefined;
      await mkdir(current, { mode: 0o700 }).catch((error) => {
        if (error?.code !== "EEXIST") throw error;
      });
      stat = await lstat(current);
    }
    if (!stat.isDirectory() || stat.isSymbolicLink()) return undefined;
    if (uid !== undefined && stat.uid !== uid) return undefined;
  }
  return current;
}

/**
 * Read an existing fence key without following a symlink or blocking on a FIFO:
 * a 32-byte regular `0600` file owned by this user. `undefined` when absent.
 */
async function readFenceKey(path) {
  let handle;
  try {
    handle = await open(
      path,
      constants.O_RDONLY | constants.O_NOFOLLOW | (constants.O_NONBLOCK ?? 0),
    );
  } catch (error) {
    if (error?.code === "ENOENT") return undefined;
    throw error;
  }
  try {
    const stat = await handle.stat();
    const uid = process.getuid?.();
    if (
      !stat.isFile() ||
      stat.size !== FENCE_KEY_BYTES ||
      (stat.mode & 0o777) !== 0o600 ||
      (uid !== undefined && stat.uid !== uid)
    ) {
      throw new Error(`fence key ${path} is not a private ${FENCE_KEY_BYTES}-byte file`);
    }
    const key = Buffer.alloc(FENCE_KEY_BYTES);
    const { bytesRead } = await handle.read(key, 0, FENCE_KEY_BYTES, 0);
    if (bytesRead !== FENCE_KEY_BYTES) throw new Error(`fence key ${path} is short`);
    return key;
  } finally {
    await handle.close();
  }
}

/**
 * The account's fence key: loaded, or created once atomically (a private
 * temporary file linked into place, so a concurrent launch's key is never
 * replaced). Repository content cannot read the account home, so it cannot
 * predict a fence. Without a usable home the key lives only in memory, and
 * the fence then changes with every launch, as it did before.
 */
export async function loadFenceKey(home) {
  try {
    const directory = await ensureVerifiedStateDir(home, { create: true });
    if (!directory) return randomBytes(FENCE_KEY_BYTES);
    const path = join(directory, FENCE_KEY_NAME);
    const existing = await readFenceKey(path);
    if (existing) return existing;
    const secret = randomBytes(FENCE_KEY_BYTES);
    const temporary = join(directory, `${FENCE_KEY_NAME}.${randomUUID()}.tmp`);
    let linkFailedNonExist = false;
    try {
      await writeFile(temporary, secret, { mode: 0o600, flag: "wx" });
      await chmod(temporary, 0o600);
      await link(temporary, path).catch((error) => {
        if (error?.code !== "EEXIST") {
          linkFailedNonExist = true;
        }
      });
    } finally {
      await unlink(temporary).catch(() => {});
    }
    if (linkFailedNonExist) {
      // Filesystem without hard links: never overwrite an existing key via rename.
      // Create exclusively (O_CREAT|O_EXCL|O_NOFOLLOW) or read the winner's key.
      let exclusive;
      try {
        exclusive = await open(
          path,
          constants.O_CREAT | constants.O_EXCL | constants.O_WRONLY | constants.O_NOFOLLOW,
          0o600,
        );
        await exclusive.writeFile(secret);
        await exclusive.chmod(0o600);
      } catch (error) {
        if (error?.code !== "EEXIST") return randomBytes(FENCE_KEY_BYTES);
      } finally {
        await exclusive?.close().catch(() => {});
      }
    }
    const key = await readFenceKey(path);
    if (!key) throw new Error(`fence key ${path} was not created`);
    return key;
  } catch {
    return randomBytes(FENCE_KEY_BYTES);
  }
}

/**
 * The untrusted-content fence of one Cowboy session: stable for the same
 * worker directory and session directory under the same account key, so
 * `session/new`, `session/load` and `session/resume` emit the same prompt
 * prefix.
 */
export function sessionFence(key, runtimeCwd, cwd) {
  const digest = createHmac("sha256", key)
    .update(`${runtimeCwd ?? ""}\0${cwd}`)
    .digest("hex")
    .slice(0, 32);
  return `COWBOY_UNTRUSTED_${digest}`;
}

/**
 * The stable empty `0700` directory `agy` runs in, so the workspace it
 * records in its prompt is the same on every launch. `undefined` when it
 * cannot be created or is not a private, empty, real directory; the caller
 * then uses a fresh one in its runtime directory.
 */
export async function stableEmptyWorkspace(home) {
  try {
    const parent = await ensureVerifiedStateDir(home, { create: true });
    if (!parent) return undefined;
    const directory = join(parent, EMPTY_WORKSPACE_NAME);
    const created = await mkdir(directory, { mode: 0o700 }).then(
      () => true,
      (error) => {
        if (error?.code === "EEXIST") return false;
        throw error;
      },
    );
    if (created) await chmod(directory, 0o700);
    const stat = await lstat(directory);
    const uid = process.getuid?.();
    if (!stat.isDirectory() || stat.isSymbolicLink()) return undefined;
    if (uid !== undefined && stat.uid !== uid) return undefined;
    if ((stat.mode & 0o777) !== 0o700) return undefined;
    if ((await readdir(directory)).length !== 0) return undefined;
    return directory;
  } catch {
    return undefined;
  }
}

/** Serve the facade to relays over a socket in the private runtime directory. */
async function listen(facade, temporary) {
  const directory = await mkdtemp(join(temporary, "cowboy-facade-"));
  const socketPath = join(directory, "facade.sock");
  if (!unixSocketPathFits(socketPath)) throw new Error("facade socket path is too long");
  const channels = new Map();
  const channelSockets = new Map();
  const server = createServer((socket) => {
    let buffered = Buffer.alloc(0);
    const first = (chunk) => {
      buffered = Buffer.concat([buffered, chunk]);
      const newline = buffered.indexOf(10);
      if (newline < 0) {
        if (buffered.length > 256) socket.destroy();
        return;
      }
      socket.off("data", first);
      socket.pause();
      let channel;
      try {
        channel = JSON.parse(buffered.subarray(0, newline).toString()).cowboy_channel;
      } catch {
        return socket.destroy();
      }
      if (!channels.has(channel)) return socket.destroy();
      let sockets = channelSockets.get(channel);
      if (!sockets) {
        sockets = new Set();
        channelSockets.set(channel, sockets);
      }
      sockets.add(socket);
      socket.once("close", () => {
        sockets.delete(socket);
        if (sockets.size === 0 && channelSockets.get(channel) === sockets) {
          channelSockets.delete(channel);
        }
      });
      socket.unshift(buffered.subarray(newline + 1));
      serveMcp(
        socket,
        facade,
        () => channels.get(channel)?.sessionId,
        () => channels.get(channel)?.policy,
      );
      socket.resume();
    };
    socket.on("data", first);
    socket.on("error", () => {});
  });
  await new Promise((done, fail) => {
    server.once("error", fail);
    server.listen(socketPath, done);
  });
  return { server, socketPath, channels, channelSockets };
}

/**
 * Prepare everything `initialize` waits for. `connect` opens the execution
 * connection (tests inject one). `hookManaged` is whether `agy` was started
 * with the managed hook policy, `launchManaged` whether this process was
 * launched with the managed profile flag; both must match the binding and
 * its target.
 */
export async function prepareRuntime({
  paths,
  home,
  temporary,
  workspaceDir = temporary,
  credentials,
  descriptorPath,
  connect,
  agyPid,
  node,
  hookManaged = false,
  launchManaged = false,
  delegationProfile,
  descriptor: validated,
  canaryTraceFile = undefined,
  canaryNonce = undefined,
}) {
  await checkPolicy(home, paths);
  // `runProxy` validates the descriptor before it starts `agy`; the same
  // bytes then decide the hook policy and this runtime.
  const descriptor = validated ?? (await readDescriptor(credentials, descriptorPath));
  const connection = await connect(descriptor);
  // A refused runtime never keeps its execution connection open.
  try {
    return await connectedRuntime({
      paths,
      home,
      temporary,
      workspaceDir,
      agyPid,
      node,
      hookManaged,
      launchManaged,
      delegationProfile,
      descriptor,
      connection,
      canaryTraceFile,
      canaryNonce,
    });
  } catch (error) {
    connection.close();
    throw error;
  }
}

/** The rest of `prepareRuntime`, once its execution connection is open. */
async function connectedRuntime({
  paths,
  home,
  temporary,
  workspaceDir = temporary,
  agyPid,
  node,
  hookManaged,
  launchManaged,
  delegationProfile,
  descriptor,
  connection,
  canaryTraceFile = undefined,
  canaryNonce = undefined,
}) {
  // The binding, the target's keeper and `agy`'s hook policy must agree.
  const managed = managedMode(descriptor.binding, connection.managed);
  checkDelegationProfile(delegationProfile, managed || launchManaged, descriptor);
  const executor = delegationProfile === "executor-v1";
  if (launchManaged && !managed) {
    throw new Error("A managed Antigravity profile requires a managed execution binding");
  }
  if (managed !== hookManaged) {
    throw new Error("Antigravity's tool gate differs from its managed execution binding");
  }
  if (!managed && descriptor.managed_session_id !== undefined) {
    throw new Error("An ordinary Antigravity session cannot carry a managed_session_id");
  }
  const subagentPolicy = descriptor.subagent_policy ?? undefined;
  const swarmPolicy = descriptor.swarm_policy ?? undefined;
  const workflowAgentPolicy = descriptor.workflow_agent_policy ?? undefined;
  if (managed && subagentPolicy !== undefined) {
    throw new Error("A managed Antigravity session cannot carry a subagent_policy");
  }
  if (managed && swarmPolicy !== undefined) {
    throw new Error("A managed Antigravity session cannot carry a swarm_policy");
  }
  if (managed && workflowAgentPolicy !== undefined) {
    throw new Error("A managed Antigravity session cannot carry a workflow_agent_policy");
  }
  const childPolicyCount =
    (subagentPolicy !== undefined ? 1 : 0) +
    (swarmPolicy !== undefined ? 1 : 0) +
    (workflowAgentPolicy !== undefined ? 1 : 0);
  if (childPolicyCount > 1) {
    throw new Error(
      "An Antigravity session cannot combine subagent_policy, swarm_policy, and workflow_agent_policy",
    );
  }
  const managedResumeSessionId = managed ? (descriptor.managed_session_id ?? undefined) : undefined;
  const diagnostics =
    !managed && DiagnosticsClient.isSupported(descriptor)
      ? new DiagnosticsClient(descriptor)
      : undefined;
  let proxy;
  const facade = await Facade.create(connection, {
    onUncertain: (sessionId, method) => proxy?.uncertain(sessionId, method),
    onLost: (sessionId, method) => proxy?.lost(sessionId, method),
    onResult: (call, result) => proxy?.toolResult(call, result),
    onProgress: (call, text) => proxy?.toolProgress(call, text),
    fileBuffersPath: descriptor.file_buffers,
    onAdmit: (call) => proxy?.admitFacadeCall(call),
    authorize: (call, meta) =>
      proxy
        ? proxy.authorizeFacadeCall(call, meta)
        : { allowed: false, reason: "Antigravity proxy is not ready." },
    managed,
    subagentPolicy,
    swarmPolicy,
    workflowAgentPolicy,
    diagnostics,
    postEditInlineWaitMs: 0,
    canaryTrace: Boolean(canaryTraceFile),
  });
  const expectedTools = managed
    ? MANAGED_FACADE_TOOLS
    : workflowAgentPolicy
      ? [
          ...(workflowAgentPolicy.read_only ? READ_ONLY_SUBAGENT_TOOLS : WRITABLE_SUBAGENT_TOOLS),
          "Finish",
        ]
      : swarmPolicy
        ? [
            ...(swarmPolicy.read_only ? READ_ONLY_SUBAGENT_TOOLS : WRITABLE_SUBAGENT_TOOLS),
            ...(swarmPolicy.depth === 1 ? ["Swarm"] : []),
            "SwarmBoard",
          ]
        : subagentPolicy
          ? subagentPolicy.read_only
            ? READ_ONLY_SUBAGENT_TOOLS
            : WRITABLE_SUBAGENT_TOOLS
          : EXPECTED_TOOLS;
  const listed = facade.tools().map((tool) => tool.name);
  if (JSON.stringify(listed) !== JSON.stringify(expectedTools)) {
    throw new Error("facade tool set differs");
  }
  // Memory's client is local; the worker's extension servers start on
  // their own and the first session waits for them, not `initialize`. A
  // managed child or a Tier B subagent with allow_mcp=false has neither;
  // Swarm and Stage 4 workflow child agents always keep Extensions open for
  // Cowboy MCP while gating local Zion memory on `allow_mcp`.
  const disableExtensions = managed || subagentPolicy?.allow_mcp === false;
  const disableMemory =
    disableExtensions ||
    swarmPolicy?.allow_mcp === false ||
    workflowAgentPolicy?.allow_mcp === false;
  const memory = disableMemory
    ? null
    : await openMemory(connection, descriptor.extensions, {
        home,
        cwd: facade.root,
        disableRecall: executor,
      });
  const extensions = disableExtensions
    ? Promise.resolve(undefined)
    : Extensions.open(connection, {
        memoryServer:
          descriptor.extensions?.memory?.tools &&
          descriptor.extensions.memory.server_name === "zion"
            ? "zion"
            : undefined,
      }).then((ready) => {
        facade.extensions = ready;
        facade.tools();
        return ready;
      });
  extensions.catch(() => {});
  // Only legacy sandboxed units enforce kernel-level `IPAddressDeny=`.
  const urlFetchConfined = !paths.direct && !managed;
  // A managed call gets its own routing, no skills and no home guidance (it
  // runs no slash command and reads only what its request names).
  const projecting = managed
    ? { routing: withUnavailableSkills(MANAGED_ROUTING), skills: false, home: false }
    : { urlFetchConfined, executor };
  // Readiness only (OS, workspace, Git probe): the session projection is
  // built at session open, so initialize reads no repo guidance, skills, or
  // home; the first matching session open reuses this probe once.
  let startupProbe = {
    cwd: facade.root,
    probe: await probeReadiness(facade, facade.root),
    at: Date.now(),
  };
  const useNativeRelay = await isExecutable(paths.nativeRelay);
  const fenceKey = await loadFenceKey(home);
  const { server, socketPath, channels, channelSockets } = await listen(facade, temporary);
  const runtime = {
    facade,
    connection,
    managed,
    subagentPolicy,
    swarmPolicy,
    workflowAgentPolicy,
    urlFetchConfined,
    managedResumeSessionId,
    server,
    attach(value) {
      proxy = value;
    },
    checkMirror,
    agentCwd: paths.direct
      ? (cwd) =>
          resolveDirectAgentCwd(cwd, {
            emptyDir: workspaceDir,
            avoidRoots: [home, temporary, homedir()],
          })
      : (cwd) => {
          checkMirror(cwd);
          return cwd;
        },
    // The worker opens every session at its runtime directory on this
    // Machine, as for any Provider with an execution binding; `agy` works
    // in the target's workspace instead, so that one path is rewritten to
    // the binding's canonical workspace root and every other path is kept
    // for the projection to confine.
    sessionCwd: (cwd) => (cwd === descriptor.binding.runtime?.cwd ? facade.root : cwd),
    // A session starts with its extensions, or not at all.
    projection: async (cwd) => {
      let probe;
      if (
        startupProbe &&
        startupProbe.cwd === cwd &&
        Date.now() - startupProbe.at <= STARTUP_PROBE_TTL_MS
      ) {
        probe = startupProbe.probe;
      }
      startupProbe = undefined;
      const readyExtensions = await extensions;
      const workflowsEnabled =
        !executor &&
        !managed &&
        !subagentPolicy &&
        !swarmPolicy &&
        !workflowAgentPolicy &&
        readyExtensions?.supportsWorkflows?.() === true;
      const built = await buildProjection(facade, cwd, {
        ...projecting,
        workflowsEnabled,
        probe,
        fence: sessionFence(fenceKey, descriptor.binding.runtime?.cwd, cwd),
        onSkills: (skills) => {
          runtime.skills = skills;
        },
      });
      return [
        subagentPolicy || swarmPolicy || workflowAgentPolicy ? childProjection(built) : built,
        extensionGuidance(readyExtensions, { executor }),
      ]
        .filter(Boolean)
        .join("\n\n");
    },
    /** The repository skills the latest projection listed. */
    skills: [],
    memory,
    newChannel: (policy = undefined) => {
      const channel = randomUUID();
      channels.set(channel, { sessionId: undefined, policy });
      return channel;
    },
    bindChannel: (channel, sessionId) => {
      const entry = channels.get(channel);
      if (entry) entry.sessionId = sessionId;
      else channels.set(channel, { sessionId, policy: undefined });
    },
    // A settled or failed session's channel: refuse future relays and close any open socket.
    unbindChannel: (channel) => {
      channels.delete(channel);
      const sockets = channelSockets.get(channel);
      if (sockets) {
        channelSockets.delete(channel);
        for (const socket of sockets) socket.destroy();
      }
    },
    mcpServer: (channel) => {
      const canaryArgs = canaryTraceFile
        ? [
            "--canary-trace-file",
            canaryTraceFile,
            ...(canaryNonce ? ["--canary-nonce", canaryNonce] : []),
          ]
        : [];
      return useNativeRelay
        ? {
            name: "matrix",
            command: paths.nativeRelay,
            args: ["relay", socketPath, channel, ...canaryArgs],
            env: [],
          }
        : {
            name: "matrix",
            command: node,
            args: [...NODE_FLAGS, paths.relay, socketPath, channel, ...canaryArgs],
            env: [],
          };
    },
    evidence: new AgyLog(join(home, ".gemini", "antigravity-cli", "log"), agyPid),
  };
  return runtime;
}

function frames(stream, onMessage, onEnd) {
  let buffered = "";
  stream.setEncoding("utf8");
  stream.on("data", (chunk) => {
    buffered += chunk;
    if (buffered.length > MAX_FRAME) throw new Error("ACP frame exceeds limit");
    let newline;
    while ((newline = buffered.indexOf("\n")) >= 0) {
      const line = buffered.slice(0, newline);
      buffered = buffered.slice(newline + 1);
      if (!line.trim()) continue;
      let message;
      try {
        message = JSON.parse(line);
      } catch {
        continue;
      }
      onMessage(message);
    }
  });
  stream.on("end", onEnd);
}

/**
 * The closed environment `agy` runs with: nothing else is inherited. A
 * managed child's carries the marker its `PreToolUse` hook reads.
 */
export function agyEnvironment(
  environment,
  archive,
  {
    managed = false,
    executor = false,
    pathPrefix,
    direct = false,
    native = false,
    realHome = native ? nativeRealHome() : undefined,
  } = {},
) {
  const closed = {
    HOME: environment.HOME,
    PATH: `${pathPrefix ?? join(archive, "bin")}:${native ? (environment.PATH ?? "/usr/bin:/bin") : "/usr/bin:/bin"}`,
    LANG: environment.LANG ?? "C.UTF-8",
    TZ: environment.TZ ?? "UTC",
    TMPDIR: environment.TMPDIR ?? "/tmp",
    AGY_CLI_DISABLE_AUTO_UPDATE: "true",
    DBUS_SESSION_BUS_ADDRESS: "unix:path=/nonexistent",
  };
  if (!closed.HOME || !isAbsolute(closed.HOME)) throw new Error("HOME is required");
  if (native) {
    // Native tools use the development Machine's normal command environment.
    // Do not forward the worker's execution descriptor or authentication env.
    nativeDevelopmentEnvironment(closed, environment, realHome);
  }
  // Only the split worker's loopback CONNECT forwarder is trusted.
  const proxy = environment.HTTP_PROXY;
  if (
    !native &&
    /^http:\/\/127\.0\.0\.1:[1-9]\d{0,4}$/.test(proxy) &&
    Number(proxy.split(":").at(-1)) <= 65535 &&
    environment.HTTPS_PROXY === proxy &&
    environment.NO_PROXY === "127.0.0.1,localhost" &&
    environment.NODE_USE_ENV_PROXY === "1"
  ) {
    Object.assign(closed, {
      HTTP_PROXY: proxy,
      HTTPS_PROXY: proxy,
      NO_PROXY: environment.NO_PROXY,
      NODE_USE_ENV_PROXY: "1",
    });
  }
  Object.assign(closed, hookEnvironment(managed));
  if (executor && !managed) closed.COWBOY_HOOK_EXECUTOR = "executor-v1";
  if (!direct && !managed) {
    closed[URL_FETCH_CONFINED_ENV] = "1";
  }
  return closed;
}

// The signed ACP launch profile supplies this flag. A descriptor or an
// ambient setting alone cannot opt a session into a different execution mode.
function executionMode(args) {
  const flags = args.filter((arg) => arg.startsWith("--cowboy-execution-mode"));
  if (flags.length !== 1) {
    throw new Error("Antigravity ACP requires exactly one --cowboy-execution-mode flag");
  }
  switch (flags[0]) {
    case "--cowboy-execution-mode=split-execution":
      return "split-execution";
    case "--cowboy-execution-mode=managed-read-only":
      return "managed-read-only";
    case "--cowboy-execution-mode=direct-native":
      return DIRECT_NATIVE;
    default:
      throw new Error("Unsupported Antigravity execution mode");
  }
}

/** Report a startup refusal over ACP without starting agy. */
async function refuseAll({ input, output, error, status = 1 }) {
  process.stderr.write(`cowboy: Antigravity unavailable: ${error.message}\n`);
  const runtime = Promise.reject(error);
  runtime.catch(() => {});
  const proxy = new AcpProxy({
    agent: () => {},
    client: (message) => output.write(`${JSON.stringify(message)}\n`),
    runtime,
    log: (line) => process.stderr.write(`cowboy: ${line}\n`),
  });
  await new Promise((done) => frames(input, (message) => proxy.fromClient(message), done));
  await proxy.queue;
  return status;
}

/** Run the proxy on this process's stdio. */
export async function runProxy({
  paths = runtimePaths(dirname(fileURLToPath(import.meta.url))),
  environment = process.env,
  input = process.stdin,
  output = process.stdout,
  connect = (descriptor) => Connection.open(descriptor, { clientName: "cowboy-antigravity" }),
  args = [],
  cwd = process.cwd(),
  realHome,
} = {}) {
  // `agy` starts before the runtime is ready, so its hook policy comes from
  // the validated binding; `prepareRuntime` refuses if the binding and its
  // target then disagree. Everything checkable before that is checked
  // first, and any failure starts no `agy` at all: the worker's requests
  // are refused with its error.
  let descriptor;
  let mode;
  let launchManaged;
  let delegation;
  let hookManaged;
  let worktree;
  try {
    mode = executionMode(args);
    launchManaged = managedArguments(args).managed;
    delegation = delegationProfile(args);
    checkDelegationProfile(delegation, mode === "managed-read-only" || launchManaged);
    if (mode === DIRECT_NATIVE) {
      const legacyDescriptor =
        environment.CREDENTIALS_DIRECTORY &&
        existsSync(join(environment.CREDENTIALS_DIRECTORY, "descriptor"));
      if (
        !paths.direct ||
        launchManaged ||
        legacyDescriptor ||
        environment.COWBOY_EXECUTION_DESCRIPTOR
      ) {
        throw new Error(
          "direct-native execution cannot carry a remote execution descriptor or managed profile",
        );
      }
      worktree = nativeWorktree(cwd);
      hookManaged = false;
    } else {
      if (paths.direct && !environment.COWBOY_EXECUTION_DESCRIPTOR) {
        throw new Error("Antigravity ACP requires COWBOY_EXECUTION_DESCRIPTOR");
      }
      descriptor = await readDescriptor(
        environment.CREDENTIALS_DIRECTORY,
        environment.COWBOY_EXECUTION_DESCRIPTOR,
      );
      hookManaged = launchManagedMode(descriptor.binding, launchManaged);
      checkDelegationProfile(delegation, hookManaged, descriptor);
      if ((mode === "managed-read-only") !== hookManaged || launchManaged !== hookManaged) {
        throw new Error("Antigravity execution mode disagrees with its managed profile or binding");
      }
    }
  } catch (error) {
    return await refuseAll({ input, output, error, status: 64 });
  }
  if (paths.direct) {
    try {
      if (!environment.HOME || !isAbsolute(environment.HOME)) {
        throw new Error("HOME is required");
      }
      await checkPolicy(environment.HOME, paths, mode);
    } catch (error) {
      if (mode === DIRECT_NATIVE) {
        return await refuseAll({
          input,
          output,
          error: new Error(`hook_configuration_invalid: ${error.message}`, { cause: error }),
          status: 64,
        });
      }
      return await refuseAll({ input, output, error });
    }
  }
  let temporary;
  let owner;
  try {
    temporary = await createRuntimeDirectory(environment.TMPDIR ?? "/tmp");
    owner = await openOwnerSocket(temporary);
    let hookBin;
    if (paths.direct) {
      hookBin = join(temporary, "bin");
      await mkdir(hookBin, { mode: 0o700 });
      await chmod(hookBin, 0o700);
      const shim = join(hookBin, "agy-hook");
      if (await isExecutable(paths.nativeRelay)) {
        await symlink(paths.nativeRelay, shim);
      } else {
        await writeFile(
          shim,
          `#!/bin/sh\nexec ${shellQuote(process.execPath)} --optimize-for-size ${shellQuote(paths.hook)}\n`,
          { mode: 0o700 },
        );
      }
    }
    if (mode === DIRECT_NATIVE) realHome ??= nativeRealHome();
    const env = agyEnvironment(environment, paths.archive, {
      managed: hookManaged,
      executor: delegation === "executor-v1",
      pathPrefix: hookBin,
      direct: paths.direct,
      native: mode === DIRECT_NATIVE,
      realHome,
    });
    let directNativeModeFile;
    let directNativeExtensions;
    if (mode === DIRECT_NATIVE) {
      try {
        stageNativeGeminiConfig(env.HOME, realHome);
        directNativeExtensions = await prepareNativeExtensions({
          cwd: worktree,
          home: env.HOME,
          realHome,
          environment,
          delegationProfile: delegation,
          nodeFlags: NODE_FLAGS,
        });
        env[DIRECT_NATIVE_MCP_SERVERS_ENV] = directNativeExtensions.servers
          .map(({ name }) => name)
          .join(",");
        directNativeModeFile = new DirectNativeModeFile(temporary);
        env[DIRECT_NATIVE_PROFILE_ENV] = DIRECT_NATIVE;
        env[DIRECT_NATIVE_MODE_FILE_ENV] = directNativeModeFile.path;
        directNativeModeFile.validate(
          join(env.HOME, ".gemini", "config", "hooks.json"),
          join(hookBin ?? join(paths.archive, "bin"), "agy-hook"),
          env,
        );
      } catch (error) {
        await directNativeExtensions?.memory?.close();
        return await refuseAll({ input, output, error, status: 64 });
      }
    }
    // A stable empty directory keeps `agy`'s recorded workspace (and so its
    // prompt prefix) the same across restarts; a private fresh one otherwise.
    let workspaceDir = worktree ?? (await stableEmptyWorkspace(env.HOME));
    if (!workspaceDir) {
      workspaceDir = join(temporary, "workspace");
      await mkdir(workspaceDir, { mode: 0o700 });
      await chmod(workspaceDir, 0o700);
    }
    const agy = spawn(paths.agy, AGY_ARGUMENTS, {
      cwd: workspaceDir,
      env,
      stdio: ["pipe", "pipe", "inherit"],
    });
    if (paths.direct) {
      sweepOldLogs(environment.HOME, { excludePid: agy.pid }).catch(() => {});
      sweepStaleRuntimeDirs(dirname(temporary), { currentDir: temporary }).catch(() => {});
    }
    let canaryTraceFile;
    let rawCanaryNonce;
    if (Array.isArray(args)) {
      for (let i = 0; i < args.length; i += 1) {
        if (
          args[i] === "--canary-trace-file" &&
          typeof args[i + 1] === "string" &&
          !args[i + 1].startsWith("-") &&
          isAbsolute(args[i + 1])
        ) {
          canaryTraceFile = args[i + 1];
          i += 1;
        } else if (
          args[i] === "--canary-nonce" &&
          typeof args[i + 1] === "string" &&
          args[i + 1].length > 0 &&
          !args[i + 1].startsWith("-")
        ) {
          rawCanaryNonce = args[i + 1];
          i += 1;
        }
      }
    }
    const canaryNonce = canaryTraceFile ? rawCanaryNonce : undefined;
    const runtime = worktree
      ? Promise.resolve(
          nativeRuntime({
            cwd: worktree,
            home: env.HOME,
            realHome,
            agyPid: agy.pid,
            extensions: directNativeExtensions,
          }),
        )
      : prepareRuntime({
          paths,
          home: env.HOME,
          temporary,
          workspaceDir,
          credentials: environment.CREDENTIALS_DIRECTORY,
          descriptorPath: environment.COWBOY_EXECUTION_DESCRIPTOR,
          connect,
          agyPid: agy.pid,
          node: process.execPath,
          hookManaged,
          launchManaged,
          delegationProfile: delegation,
          descriptor,
          canaryTraceFile,
          canaryNonce,
        });
    runtime.catch((error) =>
      process.stderr.write(`cowboy: Antigravity unavailable: ${error.message}\n`),
    );
    // The worker may close the ACP output first at exit; a late update must not
    // end this process while its execution replies still drain.
    output.on?.("error", () => {});
    const write = (stream) => (message) => {
      if (!stream.destroyed && stream.writable !== false) {
        stream.write(`${JSON.stringify(message)}\n`);
      }
    };
    const proxy = new AcpProxy({
      agent: write(agy.stdin),
      mode,
      directNativeModeFile,
      agentDelivery: (message) =>
        new Promise((resolve) => {
          if (agy.stdin.destroyed || agy.stdin.writableEnded || !agy.stdin.writable) {
            resolve("not_delivered");
            return;
          }
          // The worker needs a transport receipt. agy's cancel is a notification,
          // and its eventual prompt result is the evidence of turn settlement.
          agy.stdin.write(`${JSON.stringify(message)}\n`, (error) =>
            resolve(error ? "unknown" : "delivered"),
          );
        }),
      client: write(output),
      runtime,
      recoveryStateDir:
        typeof env.HOME === "string" && env.HOME.length > 0
          ? join(env.HOME, ".cowboy-step-recovery")
          : undefined,
      log: (line) => process.stderr.write(`cowboy: ${line}\n`),
      // Nothing can show that a subagent `agy` did not stop has stopped: end it.
      terminate: () => agy.kill("SIGKILL"),
      // Cleanly recycle `agy` at an idle turn boundary when a child hit a local
      // model-catalog cache miss so the next prompt starts a fresh process.
      recycle: () => {
        try {
          agy.stdin.end();
        } catch {
          // stdin may already be closed.
        }
        const timer = setTimeout(() => {
          try {
            agy.kill("SIGTERM");
          } catch {
            // Child already exited.
          }
        }, 250);
        timer.unref?.();
      },
    });
    let readyRuntime;
    runtime.then(
      (ready) => {
        readyRuntime = ready;
        ready.attach(proxy);
        if (proxy.closing) {
          ready.server?.close();
          ready.facade.quiesce();
        }
      },
      () => {},
    );
    // Fence accepted MCP relays and proxy shutdown synchronously on child exit,
    // without waiting for stdout EOF (`close`).
    agy.once("exit", () => {
      proxy.beginShutdown();
      readyRuntime?.evidence?.markExited?.();
      readyRuntime?.server?.close();
      readyRuntime?.facade.quiesce();
    });
    frames(
      agy.stdout,
      (message) => {
        proxy.trackAgentMessage(message);
      },
      () => {},
    );
    frames(
      input,
      (message) => proxy.fromClient(message),
      () => {
        proxy.closeInput();
        agy.stdin.end();
      },
    );
    agy.stdin.on("error", () => {});
    // `close`: after agy's last output was read, so nothing it said is lost.
    // Also handle `error` (e.g. ENOENT/EACCES on spawn) so cleanup always runs.
    const [code, signal] = await new Promise((done) => {
      let settled = false;
      const finish = (result) => {
        if (settled) return;
        settled = true;
        done(result);
      };
      agy.once("error", (error) => {
        process.stderr.write(`cowboy: Antigravity spawn failed: ${error.message}
`);
        finish([null, null]);
      });
      agy.once("close", (...result) => finish(result));
    });
    proxy.beginShutdown();
    const ready = await runtime.catch(() => undefined);
    ready?.server?.close();
    // Drain in-flight facade work and execution replies BEFORE publishing exit
    // replies so any uncertainty from `attemptCleanup` settles ahead of TurnEnd.
    ready?.evidence?.markExited?.();
    ready?.facade.quiesce();
    const settledOk = await ready?.facade.settled(DRAIN_MS);
    if (ready && !settledOk) {
      await ready.facade.reportUnsettledOnTimeout(2000);
    }
    if (ready?.connection) {
      const flushBudgetMs = settledOk
        ? Math.max(DRAIN_MS, ready.facade.remainingRootStopMs())
        : Math.min(DRAIN_MS, 3000);
      const flushDeadline = Date.now() + flushBudgetMs;
      if (await ready.connection.idle(Math.max(1, flushDeadline - Date.now()))) {
        await ready.connection.drained(Math.max(1, flushDeadline - Date.now()));
      }
    }
    // Join any buffered terminal `fromAgent` replies through `endPrompt` before fallback exit.
    const handlersSettled = await proxy.settleAgentHandlers(DRAIN_MS);
    // Always finalize any remaining open/settling prompt before exit so the worker
    // never sees bare EOF instead of a terminal reply.
    proxy.settleExit({ force: !handlersSettled || proxy.hasOpenPrompts() });
    if (
      !output.destroyed &&
      output.writable !== false &&
      (output.writableNeedDrain || output.writableLength > 0)
    ) {
      await new Promise((resolve) => {
        const done = () => {
          clearTimeout(timer);
          output.off?.("drain", done);
          output.off?.("close", done);
          output.off?.("error", done);
          resolve();
        };
        const timer = setTimeout(done, 1000);
        output.once?.("drain", done);
        output.once?.("close", done);
        output.once?.("error", done);
      });
    }
    ready?.connection?.close();
    if (mode === DIRECT_NATIVE) await ready?.memory?.close();
    if (proxy.recycleRequested && !proxy.hasOpenPrompts()) return 0;
    return signal ? 1 : (code ?? 1);
  } finally {
    if (owner) await owner.close().catch(() => {});
    if (temporary) await rm(temporary, { recursive: true, force: true }).catch(() => {});
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  // The release probe: every module and the bundled `ws` resolved.
  if (process.argv[2] === "--cowboy-probe") process.exit(0);
  // The named-native `usage` unit: a quota report, no ACP.
  if (process.argv[2] === "--cowboy-usage") {
    const { runUsage } = await import("./usage.mjs");
    const appDirectory = dirname(fileURLToPath(import.meta.url));
    process.exit(await runUsage({ agy: runtimePaths(appDirectory).agy }));
  }
  try {
    process.exit(await runProxy({ args: process.argv.slice(2) }));
  } catch (error) {
    process.stderr.write(`cowboy: Antigravity unavailable: ${error.message}\n`);
    process.exit(2);
  }
}
