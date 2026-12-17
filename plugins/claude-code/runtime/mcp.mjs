// The target's MCP servers for a bound session. Native Claude Code 2.1.287
// loads, in a local session (measured, SDK mode):
//
// - user servers: `mcpServers` of ~/.claude.json;
// - project servers: `.mcp.json` of each directory from the root down to the
//   working directory (nearer files override), without an approval prompt,
//   unless listed in the project's `disabledMcpjsonServers`;
// - local servers: `projects[<repository root or working directory>]
//   .mcpServers` of ~/.claude.json.
//
// A local server overrides a project server of the same name, which overrides
// a user server; `disabledMcpServers` turns a server off. `${VAR}` and
// `${VAR:-default}` expand from the environment Claude Code runs in, and a
// stdio server starts in the working directory with that environment.
//
// Natively these run beside the user's project, so here a stdio server runs on
// the target (mcp-proxy.mjs relays its stdio) and a remote server is reached
// from where the session runs, as WebFetch is.
//
// Unlike native, a project `.mcp.json` is repository content and starts
// nothing by default. The operator approves one exact file in their own
// ~/.claude.json, by canonical path and the SHA-256 of its bytes:
//
//   "matrixApprovedMcpConfigs": { "/work/app/.mcp.json": "sha256:<hex>" }
//
// Any edit, another checkout or a symlink needs its own approval. A denied
// file takes part in nothing: it neither shadows another scope's server nor
// has its variables read from the target environment.
import {
  parseMcpConfig as parse,
  prepareMcpBindings,
  probeLocalCli,
  projectConfigApproved,
  projectConfigFile,
  projectConfigNotice,
} from "../../../components/provider-runtime/mcp-bindings.mjs";
import { execFile } from "node:child_process";
import { readFile, realpath, stat } from "node:fs/promises";
import { homedir } from "node:os";
import { posix } from "node:path";
import { promisify } from "node:util";

export { projectConfigApproved, projectConfigFile, projectConfigNotice };

const MAX_SERVERS = 64;
const MAX_CONFIG_BYTES = 4 * 1024 * 1024;

// Reserved session-local server. The keeper injects the live parent context
// when it spawns the command; no credential crosses into the Provider runtime.
export function withCowboyMcp(entries, enabled, command = "cowboy", name = "cowboy") {
  if (!enabled) return entries;
  return [
    ...entries.filter((entry) => entry.name !== "cowboy" && entry.name !== name),
    {
      name,
      scope: "session",
      placement: "target",
      argv: [command, "mcp"],
      env: {},
    },
  ];
}

// Native's expansion of `${VAR}` and `${VAR:-default}`; a variable that is
// unset and has no default stays as written.
export function expandVariables(value, environment) {
  if (typeof value === "string") {
    return value.replace(
      /\$\{([A-Za-z_][A-Za-z0-9_]*)(?::-([^}]*))?\}/g,
      (whole, name, fallback) =>
        Object.hasOwn(environment, name) ? environment[name] : (fallback ?? whole),
    );
  }
  if (Array.isArray(value)) {
    return value.map((item) => expandVariables(item, environment));
  }
  if (value && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value).map(([key, item]) => [key, expandVariables(item, environment)]),
    );
  }
  return value;
}

// The `projects` key native uses for the working directory.
export function projectKey(cwd, repositoryRoot) {
  return repositoryRoot ?? cwd;
}

// The directories whose `.mcp.json` native reads, root first.
export function projectConfigDirectories(cwd) {
  const directories = [];
  for (let directory = cwd; directory !== "/"; directory = posix.dirname(directory)) {
    directories.unshift(directory);
  }
  return directories;
}

function servers(value) {
  return value && typeof value === "object" && !Array.isArray(value)
    ? Object.entries(value).filter(
        ([, server]) => server && typeof server === "object" && !Array.isArray(server),
      )
    : [];
}

// A host name a local session would resolve to the user's own machine,
// which here is the target, not the machine this session runs on.
export function loopbackUrl(url) {
  let host;
  try {
    host = new URL(String(url)).hostname.toLowerCase().replace(/^\[|\]$/g, "");
  } catch {
    return false;
  }
  // A trailing dot names the same host; an IPv4-mapped address the same IP.
  host = host.replace(/\.$/, "").replace(/^::ffff:/, "");
  return (
    host === "localhost" ||
    host.endsWith(".localhost") ||
    host === "::1" ||
    host === "0.0.0.0" ||
    host === "::" ||
    /^127\.\d+\.\d+\.\d+$/.test(host) ||
    /^7f[0-9a-f]{2}:[0-9a-f]{1,4}$/.test(host)
  );
}

export function projectConfigNotices(inputs) {
  return (inputs?.projectConfigs ?? [])
    .filter(
      (file) =>
        servers(parse(file.text)?.mcpServers).length &&
        !projectConfigApproved(inputs.userConfig, file),
    )
    .map(projectConfigNotice);
}

// The servers native would load, in its precedence, and the project files that
// may not take part. `local` is the working directory's entry in `user`.
function mergeScopes({ user, local, userConfig, projectConfigs, rejected = [] }) {
  const list = (value) => (Array.isArray(value) ? value : []);
  const disabledProject = new Set([...list(local.disabledMcpjsonServers), ...rejected]);
  const merged = new Map();
  for (const [name, server] of servers(user.mcpServers)) {
    merged.set(name, { scope: "user", server });
  }
  const denied = new Map();
  for (const file of projectConfigs) {
    const approved = projectConfigApproved(userConfig, file);
    for (const [name, server] of servers(parse(file.text)?.mcpServers)) {
      if (disabledProject.has(name)) continue;
      if (approved) merged.set(name, { scope: "project", server });
      else denied.set(name, file);
    }
  }
  for (const [name, server] of servers(local.mcpServers)) {
    merged.set(name, { scope: "local", server });
  }
  return { merged, denied, disabled: new Set(list(local.disabledMcpServers)) };
}

async function readConfig(path) {
  try {
    const info = await stat(path);
    if (info.isDirectory()) return undefined;
    if (!info.isFile() || info.size > MAX_CONFIG_BYTES) {
      throw new Error("MCP configuration is not a regular file of at most 4 MiB");
    }
    return await readFile(path);
  } catch (error) {
    if (["ENOENT", "ENOTDIR", "EACCES", "ELOOP"].includes(error.code)) return undefined;
    throw error;
  }
}

async function output(command, args, options) {
  const { stdout } = await promisify(execFile)(command, args, {
    timeout: 10_000,
    maxBuffer: MAX_CONFIG_BYTES,
    ...options,
  });
  return stdout;
}

// The directory whose `projects` entry native uses: the main checkout for a
// linked worktree, else the repository root (measured, 2.1.346).
async function localProjectRoot(cwd, environment) {
  const paths = await output(
    "git",
    ["rev-parse", "--path-format=absolute", "--show-toplevel", "--git-common-dir"],
    { cwd, env: environment },
  ).catch(() => "");
  const [top, common] = paths.split("\n");
  if (!top) return undefined;
  return posix.basename(common) === ".git" ? posix.dirname(common) : top;
}

// Servers of the plugins the user enabled for themselves, named and expanded
// as native does. A plugin the project brings or enables is left out, like its
// `.mcp.json`; so is a server that needs native's own plugin options.
async function userPluginServers(cwd, { environment, executable }) {
  const servers = {};
  const notices = [];
  let plugins;
  try {
    plugins = JSON.parse(
      await output(executable, ["plugin", "list", "--json"], { cwd, env: environment }),
    );
    if (!Array.isArray(plugins)) throw new Error("unexpected plugin list");
  } catch (error) {
    notices.push(`Matrix: plugin MCP servers are unavailable (${error.code ?? error.name})\n`);
    return { servers, notices };
  }
  for (const plugin of plugins) {
    const root = plugin.readFromFolder ?? plugin.installPath;
    if (plugin.scope !== "user" || !plugin.enabled || !plugin.mcpServers || !root) continue;
    for (const [name, server] of Object.entries(plugin.mcpServers)) {
      const key = `plugin:${plugin.mcpServerNamespace}:${name}`;
      const variables = { CLAUDE_PLUGIN_ROOT: root };
      const expanded = expandVariables(server, variables);
      if (/\$\{(user_config\.|CLAUDE_PLUGIN_DATA)/.test(JSON.stringify(expanded))) {
        notices.push(`Matrix: MCP server ${key} needs plugin options and was not started\n`);
        continue;
      }
      const stdio = typeof expanded.command === "string";
      servers[key] = stdio ? { ...expanded, env: { ...variables, ...expanded.env } } : expanded;
    }
  }
  return { servers, notices };
}

// An unbound session runs native itself, with --strict-mcp-config: native
// then reads no MCP configuration but what it is given. Returns the servers it
// would have loaded, unexpanded, taken from the bytes checked here. A
// `.mcp.json` that appears or changes afterwards is never looked at.
// `scopes` are native's --setting-sources; absent means all of them.
export async function localNativeServers(
  cwd,
  { environment = process.env, scopes = ["user", "project", "local"], executable } = {},
) {
  const home = environment.HOME || homedir();
  const directory = environment.CLAUDE_CONFIG_DIR || posix.join(home, ".claude");
  const text = async (path) => new TextDecoder().decode(await readConfig(path));
  const userConfig = await text(posix.join(environment.CLAUDE_CONFIG_DIR || home, ".claude.json"));
  const all = parse(userConfig) ?? {};
  const project = all.projects?.[projectKey(cwd, await localProjectRoot(cwd, environment))] ?? {};
  const projectConfigs = [];
  for (const parent of scopes.includes("project") ? projectConfigDirectories(cwd) : []) {
    const path = posix.join(parent, ".mcp.json");
    const bytes = await readConfig(path);
    if (!bytes) continue;
    projectConfigs.push(
      await projectConfigFile(path, bytes, userConfig, (file) =>
        realpath(file).catch(() => undefined),
      ),
    );
  }
  // Servers of an approved file can still be turned off in native's settings.
  const settings = [];
  for (const path of [
    posix.join(directory, "settings.json"),
    posix.join(cwd, ".claude/settings.json"),
    posix.join(cwd, ".claude/settings.local.json"),
  ]) {
    settings.push(parse(await text(path)) ?? {});
  }
  const { merged, denied, disabled } = mergeScopes({
    user: scopes.includes("user") ? all : {},
    local: scopes.includes("local") ? project : { ...project, mcpServers: undefined },
    userConfig,
    projectConfigs,
    rejected: settings.flatMap(({ disabledMcpjsonServers: names }) =>
      Array.isArray(names) ? names : [],
    ),
  });
  const plugins =
    executable &&
    scopes.includes("user") &&
    Object.values(settings[0].enabledPlugins ?? {}).includes(true)
      ? await userPluginServers(cwd, { environment, executable })
      : { servers: {}, notices: [] };
  return {
    servers: Object.fromEntries(
      [
        ...Object.entries(plugins.servers),
        ...[...merged].map(([name, { server }]) => [name, server]),
      ].filter(([name]) => !disabled.has(name)),
    ),
    denied: [...new Set(denied.values())],
    notices: plugins.notices,
  };
}

// The servers native would load, in its precedence, with where each runs.
// `userConfig` is ~/.claude.json's text, `projectConfigs` the `.mcp.json`
// files (projectConfigFile) root first. Returns entries ready for native's --mcp-config and the
// servers this session cannot offer, with why.
export function targetMcpServers({ userConfig, projectConfigs, cwd, repositoryRoot, environment }) {
  const user = parse(userConfig ?? "") ?? {};
  const local = user.projects?.[projectKey(cwd, repositoryRoot)] ?? {};
  const { merged, denied, disabled } = mergeScopes({ user, local, userConfig, projectConfigs });
  const entries = [];
  const omitted = [...denied]
    .filter(([name]) => !merged.has(name) && !disabled.has(name))
    .slice(0, MAX_SERVERS)
    .map(([name, { path, digest }]) => ({
      name,
      scope: "project",
      reason: `${path} is not approved by the operator (${digest})`,
    }));
  for (const [name, { scope, server }] of merged) {
    if (disabled.has(name)) continue;
    const omit = (reason) => omitted.push({ name, scope, reason });
    if (!/^[A-Za-z0-9_-]{1,64}$/.test(name)) {
      omit("its name is not one this session can relay");
      continue;
    }
    if (entries.length >= MAX_SERVERS) {
      omit("the session's MCP server limit was reached");
      continue;
    }
    const expanded = expandVariables(server, environment);
    const type = expanded.type ?? (expanded.url ? "http" : "stdio");
    if (type === "stdio") {
      if (
        typeof expanded.command !== "string" ||
        !expanded.command ||
        !(
          expanded.args === undefined ||
          (Array.isArray(expanded.args) && expanded.args.every((item) => typeof item === "string"))
        ) ||
        !(
          expanded.env === undefined ||
          (expanded.env &&
            typeof expanded.env === "object" &&
            Object.values(expanded.env).every((item) => typeof item === "string"))
        )
      ) {
        omit("its stdio configuration is invalid");
        continue;
      }
      entries.push({
        name,
        scope,
        placement: "target",
        argv: [expanded.command, ...(expanded.args ?? [])],
        env: expanded.env ?? {},
      });
      continue;
    }
    if (!["http", "sse"].includes(type) || typeof expanded.url !== "string") {
      omit(`its ${type} transport cannot be relayed here`);
      continue;
    }
    if (loopbackUrl(expanded.url)) {
      omit(
        "its URL names the target machine itself, which the machine running this session cannot reach",
      );
      continue;
    }
    // Native would expand what the target left unresolved from the
    // runtime's own environment (its credentials, its localhost).
    if (JSON.stringify([expanded.url, expanded.headers ?? null]).includes("${")) {
      omit("it names environment variables the target does not set");
      continue;
    }
    if (expanded.headersHelper !== undefined) {
      omit("its headers helper would run on the machine running this session");
      continue;
    }
    entries.push({
      name,
      scope,
      placement: "runtime",
      config: {
        type,
        url: expanded.url,
        ...(expanded.headers && typeof expanded.headers === "object"
          ? { headers: expanded.headers }
          : {}),
        ...(expanded.oauth && typeof expanded.oauth === "object" ? { oauth: expanded.oauth } : {}),
      },
    });
  }
  return { entries, omitted };
}

// Native's --mcp-config servers: target stdio servers through the relay.
export function nativeMcpServers(entries, relay) {
  return Object.fromEntries(
    entries.map((entry) => [
      entry.name,
      entry.placement === "target"
        ? {
            type: "stdio",
            command: relay.command,
            args: [...relay.args, entry.name],
          }
        : entry.config,
    ]),
  );
}

// The tool-name prefix native gives a server's tools.
export function mcpToolPrefix(name) {
  return "mcp__" + name.replace(/[^a-zA-Z0-9_-]/g, "_") + "__";
}

// The session's MCP bindings as an unbound launch mounts them: native starts
// the bridge itself, and it inherits the call context from native.
export async function localMcpBindings(extensions, probe = probeLocalCli) {
  const bindings = await prepareMcpBindings(extensions, {
    servers: ["matrix", "zion"],
    probe,
  });
  return Object.fromEntries(
    bindings.map(({ name, argv: [command, ...args] }) => [name, { command, args }]),
  );
}

export async function sessionMcpServers(
  entries,
  { extensions, managed, memory, probe, controlPlaneName = "cowboy" },
) {
  if (managed) return [];
  const reserved = memory ? ["zion"] : [];
  const name = controlPlaneName;
  const bindings = await prepareMcpBindings(extensions, {
    managed: Boolean(managed),
    servers: [...entries.map((entry) => entry.name), "cowboy", name, ...reserved],
    probe,
  });
  return withCowboyMcp(
    [...entries, ...bindings].filter((entry) => !reserved.includes(entry.name)),
    true,
    bindings[0]?.argv[0],
    name,
  );
}
