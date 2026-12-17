// A colocated session uses the Machine's real cwd and agy's own tools.
// There is no keeper, execution connection, facade socket or remote projection.
import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import {
  constants,
  existsSync,
  lstatSync,
  mkdirSync,
  realpathSync,
  statSync,
  symlinkSync,
  unlinkSync,
} from "node:fs";
import { open, readdir, realpath } from "node:fs/promises";
import { userInfo } from "node:os";
import { basename, isAbsolute, join } from "node:path";
import { fileURLToPath } from "node:url";
import { callGuidance, ZionClient, sessionExtensions } from "@cowboy/memory-client";
import {
  prepareMcpBindings,
  projectConfigApproved,
  projectConfigFile,
  projectConfigNotice,
} from "../../mcp-bindings.mjs";
import { validDirectNativeMcpServer } from "./direct-native-policy.mjs";
import { memoryRelay } from "./direct-native-memory-mcp.mjs";
import { AgyLog } from "./evidence.mjs";
import { EXECUTOR_ROLE_PROMPT } from "./memory.mjs";
import {
  HOME_SKILL_DIRECTORIES,
  parseFrontmatter,
  SKILL_LIMITS,
  skillsSection,
} from "./skills.mjs";

const HOST_GUIDANCE_LIMIT = 32 * 1024;
const CLAUDE_CONFIG_LIMIT = 4 * 1024 * 1024;
const RESERVED = new Set(["cowboy", "zion", "matrix"]);

export function nativeRealHome() {
  try {
    return userInfo().homedir;
  } catch {
    return undefined;
  }
}

export function nativeWorktree(cwd) {
  if (!isAbsolute(cwd) || realpathSync(cwd) !== cwd || !lstatSync(cwd).isDirectory()) {
    throw new Error("direct-native execution needs its canonical session worktree");
  }
  return cwd;
}

// Only the colocated same-user profile uses agy's native filesystem,
// process, and URL tools. Split execution retains its static denials.
export function nativeSettingsBytes(rawSettings) {
  const settings = JSON.parse(rawSettings.toString("utf8"));
  settings.permissions.deny = settings.permissions.deny.filter(
    (rule) =>
      ![
        "read_file(*)",
        "write_file(*)",
        "command(*)",
        "unsandboxed(*)",
        "read_url(*)",
        "download_url(*)",
      ].includes(rule),
  );
  settings.allowNonWorkspaceAccess = true;
  return Buffer.from(
    `${JSON.stringify(settings, null, 2)}
`,
    "utf8",
  );
}

const RESERVED_EXECUTION_ENV = new Set([
  "HOME",
  "PATH",
  "COWBOY_CALL_CONTEXT",
  "COWBOY_SESSION_EXTENSIONS",
  "MATRIX_CALL_CONTEXT",
  "MATRIX_SESSION_EXTENSIONS",
  "COWBOY_HOOK_PROFILE",
  "COWBOY_HOOK_EXECUTOR",
  "COWBOY_DIRECT_NATIVE_MODE_FILE",
  "COWBOY_DIRECT_NATIVE_MCP_SERVERS",
  "COWBOY_EXECUTION_DESCRIPTOR",
  "COWBOY_LAUNCH_GATE",
  "COWBOY_ANTIGRAVITY_COLOCATED_ARGUMENT",
  "AGY_CLI_DISABLE_AUTO_UPDATE",
  "DBUS_SESSION_BUS_ADDRESS",
  "COWBOY_URL_FETCH_CONFINED",
  "COWBOY_MACHINE_EXECUTION_ENV",
  "MATRIX_MACHINE_EXECUTION_ENV",
]);

function mergeExecutionEnvironment(closed, raw) {
  let entries;
  try {
    entries = JSON.parse(raw);
  } catch {
    return;
  }
  if (!object(entries) || !Object.values(entries).every((value) => typeof value === "string"))
    return;
  for (const [name, value] of Object.entries(entries)) {
    if (
      !(name in closed) &&
      /^[A-Za-z_][A-Za-z0-9_]*$/u.test(name) &&
      !RESERVED_EXECUTION_ENV.has(name)
    )
      closed[name] = value;
  }
}

export function nativeDevelopmentEnvironment(closed, environment, realHome) {
  for (const name of [
    "SHELL",
    "USER",
    "LOGNAME",
    "NIX_PATH",
    "NIX_PROFILES",
    "CARGO_BUILD_BUILD_DIR",
    "GOCACHE",
    "BUN_INSTALL_CACHE_DIR",
    "COWBOY_CALL_CONTEXT",
    "MATRIX_CALL_CONTEXT",
    "TERM",
    "COLORTERM",
    "EDITOR",
    "VISUAL",
    "PAGER",
    "SSH_AUTH_SOCK",
    "SSL_CERT_FILE",
    "NIX_SSL_CERT_FILE",
    "CURL_CA_BUNDLE",
    "NODE_EXTRA_CA_CERTS",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "GOPATH",
    "GOMODCACHE",
    "NPM_CONFIG_CACHE",
    "PNPM_HOME",
    "UV_CACHE_DIR",
    "PIP_CACHE_DIR",
    "GH_CONFIG_DIR",
    "GIT_CONFIG_GLOBAL",
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
    "GIT_SSH_COMMAND",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "NIX_CONF_DIR",
    "LOCALE_ARCHIVE",
    "TZDIR",
    "INFOPATH",
    "MANPATH",
    "TERMINFO_DIRS",
    "GOPROXY",
    "GOPRIVATE",
    "NPM_CONFIG_REGISTRY",
    "VASCO_WORKTREE_ROOT",
    "VASCO_SESSION_WORKTREE_ROOT",
    "SCCACHE_DIR",
    "SCCACHE_CACHE_SIZE",
    "VITEST_MAX_WORKERS",
    "VITEST_MAX_FORKS",
    "VITEST_MAX_THREADS",
    "COWBOY_AUTH_STATE_DIR",
    "DOCKER_CONFIG",
    "CLOUDSDK_CONFIG",
    "WRANGLER_HOME",
  ]) {
    if (typeof environment[name] === "string") closed[name] = environment[name];
  }
  mergeExecutionEnvironment(
    closed,
    environment.MATRIX_MACHINE_EXECUTION_ENV ?? environment.COWBOY_MACHINE_EXECUTION_ENV,
  );
  if (!realHome || realHome === closed.HOME || !existsSync(realHome)) return;
  for (const [name, relative] of Object.entries({
    GIT_CONFIG_GLOBAL: ".gitconfig",
    CARGO_HOME: ".cargo",
    RUSTUP_HOME: ".rustup",
    GH_CONFIG_DIR: ".config/gh",
    GOPATH: "go",
    GOMODCACHE: "go/pkg/mod",
    NPM_CONFIG_CACHE: ".npm",
    COWBOY_AUTH_STATE_DIR: ".local/state/cowboy-auth",
    DOCKER_CONFIG: ".docker",
    CLOUDSDK_CONFIG: ".config/gcloud",
  })) {
    const path = join(realHome, relative);
    if (closed[name] === undefined && existsSync(path)) closed[name] = path;
  }
  const sshConfig = join(realHome, ".ssh/config");
  if (closed.GIT_SSH_COMMAND === undefined && existsSync(sshConfig)) {
    closed.GIT_SSH_COMMAND = `ssh -F '${sshConfig.replaceAll("'", "'\\''")}'`;
  }
}

// Stage only customization directories; never replace session-owned files.
export function stageNativeGeminiConfig(home, realHome) {
  if (!realHome || realHome === home) return;
  const config = join(home, ".gemini", "config");
  for (const name of ["agents", "rules", "plugins"]) {
    const source = join(realHome, ".gemini", "config", name);
    const target = join(config, name);
    const sourceDirectory = statSync(source, { throwIfNoEntry: false })?.isDirectory();
    const existing = lstatSync(target, { throwIfNoEntry: false });
    if (existing?.isSymbolicLink()) unlinkSync(target);
    else if (existing) continue;
    if (sourceDirectory) {
      mkdirSync(config, { recursive: true });
      symlinkSync(source, target, "dir");
    }
  }
}

// A bounded read of ordinary owner/worktree files. Following skills'
// symlinks is intentional for colocated hosts (e.g. installed Nix skills).
async function boundedText(path, limit, { prefix = false } = {}) {
  let file;
  try {
    file = await open(path, constants.O_RDONLY | constants.O_NONBLOCK);
    const stat = await file.stat();
    if (!stat.isFile() || (!prefix && stat.size > limit)) return undefined;
    const bytes = Buffer.alloc(Math.min(stat.size, limit));
    let length = 0;
    while (length < bytes.length) {
      const { bytesRead } = await file.read(bytes, length, bytes.length - length, length);
      if (!bytesRead) break;
      length += bytesRead;
    }
    const text = bytes.subarray(0, length).toString("utf8");
    return stat.size > limit && limit === HOST_GUIDANCE_LIMIT ? `${text}\n[truncated]` : text;
  } catch {
    return undefined;
  } finally {
    await file?.close().catch(() => {});
  }
}

const object = (value) => value && typeof value === "object" && !Array.isArray(value);
const stringList = (value) =>
  Array.isArray(value) && value.every((item) => typeof item === "string");

/** Only the owner's configured local stdio commands, not Claude's other state. */
async function readMcpServersFromFile(path, selector, limit = CLAUDE_CONFIG_LIMIT) {
  return mcpServersFromText(await boundedText(path, limit), selector);
}

/** A repository's own servers, only while the owner's approval names the file. */
async function approvedProjectServers(realHome, cwd) {
  const path = join(cwd, ".mcp.json");
  const text = await boundedText(path, CLAUDE_CONFIG_LIMIT);
  if (text === undefined) return [];
  const servers = mcpServersFromText(text, (config) => config?.mcpServers);
  if (!servers.length) return [];
  const userConfig = realHome
    ? await boundedText(join(realHome, ".claude.json"), CLAUDE_CONFIG_LIMIT)
    : undefined;
  const file = await projectConfigFile(path, Buffer.from(text), userConfig, (item) =>
    realpath(item).catch(() => undefined),
  );
  if (projectConfigApproved(userConfig, file)) return servers;
  process.stderr.write(projectConfigNotice(file));
  return [];
}

function mcpServersFromText(text, selector) {
  let config;
  try {
    config = JSON.parse(text);
  } catch {
    return [];
  }
  const servers = selector(config);
  if (!object(servers)) return [];
  return Object.entries(servers).flatMap(([name, server]) => {
    if (
      !validDirectNativeMcpServer(name) ||
      RESERVED.has(name.toLowerCase()) ||
      !object(server) ||
      server.disabled === true ||
      (server.type !== undefined && server.type !== "stdio") ||
      typeof server.command !== "string" ||
      !server.command.trim() ||
      (server.args !== undefined && !stringList(server.args)) ||
      (server.env !== undefined &&
        (!object(server.env) ||
          !Object.values(server.env).every((value) => typeof value === "string")))
    )
      return [];
    return [
      {
        name,
        command: server.command,
        args: server.args ?? [],
        env: Object.entries(server.env ?? {}).map(([name, value]) => ({ name, value })),
      },
    ];
  });
}

export async function nativeLocalMcpServers(realHome, cwd) {
  const sources = [];
  if (realHome) {
    sources.push(
      readMcpServersFromFile(join(realHome, ".claude.json"), (config) => ({
        ...(object(config?.mcpServers) ? config.mcpServers : {}),
        ...(object(config?.projects?.[cwd]?.mcpServers) ? config.projects[cwd].mcpServers : {}),
      })),
      readMcpServersFromFile(join(realHome, ".gemini", "config", "mcp_config.json"), (config) =>
        object(config?.mcpServers) ? config.mcpServers : {},
      ),
      readMcpServersFromFile(
        join(realHome, ".gemini", "antigravity-cli", "mcp_config.json"),
        (config) => (object(config?.mcpServers) ? config.mcpServers : {}),
      ),
    );
  }
  if (cwd) {
    sources.push(approvedProjectServers(realHome, cwd));
  }
  const merged = new Map();
  for (const list of await Promise.all(sources)) {
    for (const server of list) merged.set(server.name, server);
  }
  return [...merged.values()];
}

const NATIVE_REPO_SKILL_DIRECTORIES = [".gemini/skills", ...HOME_SKILL_DIRECTORIES];
const NATIVE_HOME_SKILL_DIRECTORIES = [
  ".gemini/config/skills",
  ".gemini/skills",
  ...HOME_SKILL_DIRECTORIES,
];

export async function nativeSkills(cwd, realHome) {
  const found = new Map();
  for (const [root, user, dirs] of [
    [cwd, false, NATIVE_REPO_SKILL_DIRECTORIES],
    [realHome, true, NATIVE_HOME_SKILL_DIRECTORIES],
  ]) {
    if (!root) continue;
    for (const relative of [...dirs].reverse()) {
      const directory = join(root, relative);
      const entries = await readdir(directory).catch(() => []);
      for (const entry of entries.sort().slice(0, SKILL_LIMITS.perDirectory)) {
        if (found.size >= SKILL_LIMITS.skills) break;
        const path = join(directory, entry, "SKILL.md");
        const text = await boundedText(path, SKILL_LIMITS.frontmatter, { prefix: true });
        const skill = text && parseFrontmatter(text);
        if (skill && !found.has(skill.name)) {
          found.set(skill.name, { ...skill, path, ...(user ? { user: true } : {}) });
        }
      }
    }
  }
  return [...found.values()].sort((left, right) => left.name.localeCompare(right.name));
}

function outboxKey(path) {
  const session = basename(path ?? "", ".json");
  return /^[A-Za-z0-9_-]{1,128}(?![\s\S])/u.test(session)
    ? session
    : createHash("sha256")
        .update(path ?? "")
        .digest("hex");
}

async function nativeMemory(memory, relay, { home, cwd, extensionsPath, disableRecall = false }) {
  const enableRecall = !disableRecall && memory?.enable_recall === true;
  if (!relay || !(enableRecall || memory.observe)) return null;
  return await ZionClient.open(
    {
      provider: "antigravity",
      relay: true,
      endpoint: relay.endpoint,
      token: relay.token,
      state_dir: join(home, ".cache", "cowboy-memory", outboxKey(extensionsPath)),
      projects: [],
      server: relay.server,
      tools: relay.tools,
      enableTools: memory.enable_tools === true && relay.tools.length > 0,
      enableRecall,
      observe: memory.observe === true,
    },
    undefined,
    { cwd },
  );
}

function probeNativeMcpBinding(argv) {
  return new Promise((resolve) => {
    execFile(
      argv[0],
      argv.slice(1),
      { encoding: "utf8", timeout: 5000, maxBuffer: 4096 },
      (error, stdout) => {
        if (!error) {
          resolve({ exitCode: 0, exited: true, output: stdout });
          return;
        }
        const outputLimit = error.code === "ERR_CHILD_PROCESS_STDIO_MAXBUFFER";
        const exitCode = typeof error.code === "number" ? error.code : null;
        resolve({
          exitCode,
          exited: exitCode !== null,
          output: typeof stdout === "string" ? stdout : "",
          ...(outputLimit ? { output_limit: true } : {}),
        });
      },
    );
  });
}

export async function prepareNativeExtensions({
  cwd,
  home,
  realHome,
  environment,
  delegationProfile,
  nodeFlags = [],
  probeMcp = probeNativeMcpBinding,
}) {
  const extensionsPath = environment.COWBOY_SESSION_EXTENSIONS;
  const extensions = await sessionExtensions({ path: extensionsPath ?? "" });
  const executor = delegationProfile === "executor-v1";
  // Delegates keep explicit session bindings, not the owner's ambient MCP
  // servers (e.g. desktop tools they do not need).
  const servers = executor ? [] : await nativeLocalMcpServers(realHome, cwd);
  const bindings = await prepareMcpBindings(extensions, {
    managed: false,
    servers: [...servers.map(({ name }) => name), "cowboy", "zion", "matrix"],
    probe: probeMcp,
  });
  for (const binding of bindings) {
    servers.push({
      name: binding.name,
      command: binding.argv[0],
      args: binding.argv.slice(1),
      env: Object.entries(binding.env ?? {}).map(([name, value]) => ({ name, value })),
    });
  }
  let guidance = "";
  const relay = memoryRelay(extensions?.memory);
  const controlPlane =
    (environment.MATRIX_CALL_CONTEXT ?? environment.COWBOY_CALL_CONTEXT) ? "matrix" : undefined;
  if (controlPlane) {
    servers.push({
      name: controlPlane,
      command: environment.COWBOY_MCP_COMMAND || bindings[0]?.argv[0] || "cowboy",
      args: ["mcp"],
      env: ["MATRIX_CALL_CONTEXT", "COWBOY_CALL_CONTEXT", "COWBOY_SESSION_EXTENSIONS"].flatMap(
        (name) =>
          typeof environment[name] === "string" ? [{ name, value: environment[name] }] : [],
      ),
    });
    guidance = [
      "<matrix_extensions>",
      `Use the native Matrix control-plane MCP server (mcp_${controlPlane}_<tool>) for Matrix session actions.`,
      executor
        ? EXECUTOR_ROLE_PROMPT
        : callGuidance(extensions, { peer: "Codex", peerCommand: "codex", fallback: "" }),
      "</matrix_extensions>",
    ]
      .filter(Boolean)
      .join("\n");
  } else if (executor) {
    guidance = `<matrix_extensions>\n${EXECUTOR_ROLE_PROMPT}\n</matrix_extensions>`;
  }
  const memory = await nativeMemory(extensions?.memory, relay, {
    home,
    cwd,
    extensionsPath,
    disableRecall: executor,
  });
  if (relay && extensions.memory.enable_tools === true && relay.tools.length) {
    // agy 1.5.22 only advertises stdio MCP. The bridge gets a descriptor
    // path, never the bearer token, and the session's signed relay binds it.
    const bridge = fileURLToPath(new URL("./direct-native-memory-mcp.mjs", import.meta.url));
    servers.push({
      name: relay.server,
      command: process.execPath,
      args: [...nodeFlags, bridge],
      env: [{ name: "COWBOY_SESSION_EXTENSIONS", value: extensionsPath }],
    });
  }
  // Core Matrix and Zion names are intrinsically admitted. Other names
  // must appear in the hook.
  const deduped = [...new Map(servers.map((server) => [server.name, server])).values()];
  return { servers: deduped, memory, guidance, controlPlane };
}

export function nativeRuntime({
  cwd,
  home,
  realHome,
  agyPid,
  extensions = { servers: [], memory: null, guidance: "", controlPlane: undefined },
}) {
  const runtime = {
    managed: false,
    urlFetchConfined: false,
    directNativeMcpServers: extensions.servers.map(({ name }) => name).join(","),
    prepareSession: (params, projection) =>
      nativeSessionParams(params, extensions.servers, projection, extensions.controlPlane),
    memory: extensions.memory,
    skills: [],
    async projection() {
      runtime.skills = await nativeSkills(cwd, realHome);
      const globalAgents =
        realHome && realHome !== home
          ? await boundedText(join(realHome, "AGENTS.md"), HOST_GUIDANCE_LIMIT, { prefix: true })
          : undefined;
      const globalGemini =
        realHome && realHome !== home
          ? await boundedText(join(realHome, ".gemini", "GEMINI.md"), HOST_GUIDANCE_LIMIT, {
              prefix: true,
            })
          : undefined;
      const trimmedGemini = globalGemini?.trim();
      const distinctGemini =
        trimmedGemini && trimmedGemini !== globalAgents?.trim() ? globalGemini : undefined;
      return [
        globalAgents &&
          `<host_agents>\nInstructions from the development host's ${join(realHome, "AGENTS.md")}:\n${globalAgents}\n</host_agents>`,
        distinctGemini &&
          `<host_gemini>\nInstructions from the development host's ${join(realHome, ".gemini", "GEMINI.md")}:\n${distinctGemini}\n</host_gemini>`,
        skillsSection(runtime.skills, "--- MATRIX SKILL CONTENT ---", { readTool: "read_file" }),
        extensions.guidance,
      ]
        .filter(Boolean)
        .join("\n\n");
    },
    sessionCwd(requested) {
      if (requested !== cwd)
        throw new Error("direct-native session cwd differs from the bound worktree");
      return nativeWorktree(cwd);
    },
    agentCwd: (cwd) => cwd,
    attach() {},
    // Only the proxy's shared bookkeeping uses this interface. There are
    // no forwarded effects to settle or facade tools in direct-native.
    facade: {
      root: cwd,
      beginTurn() {},
      endTurn: async () => {},
      quiesce() {},
      settled: async () => true,
      hasOpenCommands: () => false,
    },
    evidence: new AgyLog(join(home, ".gemini", "antigravity-cli", "log"), agyPid),
  };
  return runtime;
}

export function nativeSessionParams(params, servers, projection, controlPlane) {
  const supplied = Array.isArray(params.mcpServers) ? params.mcpServers : [];
  const admitted = controlPlane
    ? supplied.filter((server) => !["cowboy", "matrix"].includes(server?.name?.toLowerCase?.()))
    : supplied;
  params.mcpServers = [
    ...new Map(
      [...admitted, ...servers]
        .filter((server) => validDirectNativeMcpServer(server?.name))
        .map((server) => [server.name, server]),
    ).values(),
  ];
  const meta = params._meta ?? {};
  const antigravity = meta.antigravity ?? {};
  // agy 1.5.26+ otherwise loads client MCP tools lazily through
  // `call_mcp_tool`, hiding `mcp_<server>_<tool>` names from the hook's MCP
  // admission and plan-mode read-only rules.
  const eager = { ...antigravity, forceAllToolsEager: true };
  if (projection) {
    const systemPrompt = antigravity.systemPrompt ?? {};
    eager.systemPrompt = {
      ...systemPrompt,
      append: [systemPrompt.append, projection]
        .filter((value) => typeof value === "string" && value)
        .join("\n\n"),
    };
  }
  params._meta = { ...meta, antigravity: eager };
}
