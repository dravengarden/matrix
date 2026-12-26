// Cowboy's `PreToolUse` gate for the official Antigravity CLI in an account
// sandbox (docs/antigravity-real-accounts-design.md, "Two denial layers").
//
// `agy` runs this hook before every tool call with a JSON description on
// stdin and reads one JSON decision from stdout. Only the tools of the
// `cowboy` MCP server (the facade and the session extensions it carries:
// Cowboy MCP, the folder's MCP servers, memory), `ask_question` and `agy`'s
// network-only web built-ins (`search_web`, and `read_url_content` with
// `view_content_chunk` for http(s) URLs) are allowed; every other name,
// including unknown and future tools, is denied. The web built-ins never
// touch the workspace or a process: search runs on Google's backend, and a
// URL read is an HTTP request from the account unit, whose `IPAddressDeny=`
// already refuses loopback, link-local, private and the host's own addresses
// (design "Web search and URL reading").
// `cowboy` is the only MCP server `agy` is given (the proxy replaces
// `mcpServers` and `agy` loads no customizations), so its namespace is ours. Any failure to read or understand the input also
// denies: the hook never answers `allow` unless it parsed an exact name.
// The proxy marks every session's policy in `agy`'s environment
// (HOOK_PROFILE_ENV, from its execution binding). Only the exact ordinary
// marker gets the policy above; a managed child, and a hook that sees no
// or an unknown marker, allows only the facade's read tools and RunCommand
// (`managed.mjs`).
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";
import { resolveMcpCall } from "./mcp-call.mjs";
import {
  HOOK_PROFILE_ENV,
  hookManaged,
  MANAGED_DENIAL_REASON,
  managedAllowedTool,
} from "./managed.mjs";

const require = createRequire(import.meta.url);

export const ALLOWED_TOOLS = Object.freeze([
  "mcp_matrix_ReadFile",
  "mcp_matrix_ListDirectory",
  "mcp_matrix_SearchFiles",
  "mcp_matrix_WriteFile",
  "mcp_matrix_EditFile",
  "mcp_matrix_RunCommand",
  "mcp_matrix_StopCommand",
  "mcp_matrix_UpdatePlan",
  "ask_question",
]);
/** Environment marker set only when the unit enforces kernel-level private-IP confinement (`IPAddressDeny=`). */
export const URL_FETCH_CONFINED_ENV = "COWBOY_URL_FETCH_CONFINED";
/** `agy` URL-fetching built-ins that dial hosts directly from the runtime machine. */
export const URL_FETCH_TOOLS = Object.freeze(["read_url_content", "view_content_chunk"]);
/** `agy` built-ins that only reach the network, never the Machine's files. */
export const WEB_TOOLS = Object.freeze(["search_web", ...URL_FETCH_TOOLS]);
const ALWAYS_ALLOWED = new Set([...ALLOWED_TOOLS, "search_web"]);
const URL_FETCH_SET = new Set(URL_FETCH_TOOLS);
/** A tool of the `matrix` MCP server, as `agy` names it. */
const COWBOY_TOOL = /^mcp_(?:matrix|cowboy)_[A-Za-z0-9_-]{1,64}(?![\s\S])/u;

/**
 * Whether `agy` may run the tool named `name`.
 * `read_url_content` and `view_content_chunk` fail closed unless the runtime
 * unit establishes network-level private-IP confinement (`urlFetchConfined: true`).
 */
export function allowedTool(name, { urlFetchConfined = false } = {}) {
  if (typeof name !== "string") return false;
  if (ALWAYS_ALLOWED.has(name) || COWBOY_TOOL.test(name)) return true;
  return urlFetchConfined === true && URL_FETCH_SET.has(name);
}
const MAX_INPUT = 1024 * 1024;
const READ_TIMEOUT_MS = 5000;

export const DENIAL_REASON =
  "Matrix runs this session's workspace on another machine, so built-in file, command, " +
  "subagent, schedule and workflow tools are disabled. Use only the tools of the `matrix` " +
  "MCP server (ReadFile, ListDirectory, SearchFiles, WriteFile, EditFile, RunCommand, " +
  "StopCommand, and the session's Matrix, memory and folder tools); search_web remains " +
  "available for web search.";
/**
 * Why a denied built-in has a Matrix alternative, said only when the model
 * tries it (the routing projection already names the rule): native
 * subagents, swarms and workflows run in the background past the turn,
 * where the workspace tools are closed and Matrix cannot show their work;
 * timers and background tasks end with this process, which Matrix stops
 * when the session idles (design "Feature inventory and Matrix adaptation").
 * The proxy's own `Subagent` tool runs the same delegation inside the turn
 * (design "Subagents").
 */
const DELEGATION_REASON =
  "Antigravity subagents, swarms and workflows are disabled in Matrix: they run in the " +
  "background after your turn, where the workspace tools are closed and the owner cannot " +
  "see them. To delegate a self-contained task, use mcp_matrix_Subagent: it works in the " +
  "same workspace and returns its report. In-turn subagents stop when your turn ends. " +
  "Use mcp_matrix_StopSubagent to stop a child turn. " +
  "A subagent cannot start another subagent. To delegate " +
  "read-only work (review, analysis) to another session, use Matrix managed calls " +
  "(mcp_matrix_matrix_execute, or its listed cowboy_execute alias, with action calls.start or review.start); to delegate work " +
  "that edits files, queue it into another Matrix session (control.apply queue.submit). " +
  "Either way pass notify:true and end your turn; Matrix starts your next turn when it " +
  "finishes. Otherwise do the work yourself with the matrix tools.";
const SCHEDULE_REASON =
  "Timers and background tasks are disabled in Matrix: they end when this Antigravity " +
  "process stops, which Matrix does when the session idles. Use RunCommand with " +
  "wait_seconds for a long command, or background:true when RunCommand advertises it. " +
  "Use notify:true on a Matrix call or session prompt to be " +
  "woken when it finishes, and a scheduled Matrix message for later work.";
const BROWSER_REASON =
  "No browser or desktop is available in a Matrix session. Use search_web, " +
  "mcp_matrix_RunCommand (e.g. curl) on the target machine, or a browser tool of the matrix MCP server when one is listed.";
const REASONS = new Map([
  ...[
    "invoke_subagent",
    "define_subagent",
    "manage_subagents",
    "send_message",
    "swarm",
    "post_message",
    "read_board",
    "swarm_wait",
    "claim_next",
    "run_workflow",
  ].map((name) => [name, DELEGATION_REASON]),
  ...["schedule", "manage_task"].map((name) => [name, SCHEDULE_REASON]),
  ...["execute_url", "browser_subagent", "open_browser_url", "capture_browser_screenshot"].map(
    (name) => [name, BROWSER_REASON],
  ),
]);

export const URL_DENIAL_REASON =
  "read_url_content reads only public http:// and https:// URLs in a Matrix session.";
export const DIRECT_URL_DENIAL_REASON =
  "read_url_content and view_content_chunk are disabled because this session has no " +
  "network-level private-IP confinement. Use search_web for web search, or fetch URLs " +
  "explicitly on the target machine with mcp_matrix_RunCommand.";

const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);

/**
 * Whether a `read_url_content` call's arguments name only http(s) URLs: at
 * least one argument whose key mentions `url`, each a string that parses as
 * an `http:` or `https:` URL. A `file:` or any other scheme is refused here;
 * which hosts are reachable is the unit's network policy.
 */
export function webUrlArguments(args, publicHost = undefined) {
  if (!isObject(args)) return false;
  const urls = Object.entries(args).filter(([key]) => /url/i.test(key));
  if (urls.length === 0) return false;
  return urls.every(([, value]) => {
    if (typeof value !== "string" || value.length > 8192) return false;
    try {
      const { protocol, hostname } = new URL(value);
      return (
        (protocol === "http:" || protocol === "https:") && (!publicHost || publicHost(hostname))
      );
    } catch {
      return false;
    }
  });
}

/**
 * The decision for one hook input (a string as read from stdin); `managed`
 * applies a managed child's read-only allow-list instead, and `urlFetchConfined`
 * defaults false (fail-closed) unless kernel-level `IPAddressDeny=` is active.
 */
export function decide(
  input,
  { managed = false, executor = false, urlFetchConfined = false, mode, modeFile, mcpServers } = {},
) {
  let name;
  let args;
  try {
    if (
      typeof input !== "string" ||
      (mode === "direct-native" ? Buffer.byteLength(input) : input.length) > MAX_INPUT
    )
      throw new Error("input");
    const parsed = JSON.parse(input);
    name = parsed?.toolCall?.name;
    args = parsed?.toolCall?.args;
  } catch {
    name = undefined;
  }
  // A lazy `call_mcp_tool` is judged as the tool it invokes (mcp-call.mjs).
  ({ name, args } = resolveMcpCall(name, args));
  if (executor && (!managed || mode === "direct-native") && name === "ask_question") {
    return {
      decision: "deny",
      reason: "Stop and report STATUS: needs_context with the question for your planner.",
    };
  }
  if (mode === "direct-native") {
    // Keep the standalone remote hook loadable without the direct-native runtime.
    const { directNativeDecision, directNativePublicHost } = require("./direct-native-policy.mjs");
    const { readDirectNativeMode } = require("./direct-native-mode-file.mjs");
    const writable = readDirectNativeMode(modeFile);
    return directNativeDecision(name, {
      writable,
      args,
      mcpServers,
      urlArgumentsValid:
        name !== "read_url_content" ||
        webUrlArguments(args, writable ? undefined : directNativePublicHost),
      urlDenial: URL_DENIAL_REASON,
    });
  }
  if (managed) {
    return managedAllowedTool(name)
      ? { decision: "allow" }
      : { decision: "deny", reason: MANAGED_DENIAL_REASON };
  }
  if (URL_FETCH_SET.has(name)) {
    if (urlFetchConfined !== true) {
      return { decision: "deny", reason: DIRECT_URL_DENIAL_REASON };
    }
    if (name === "read_url_content" && !webUrlArguments(args)) {
      return { decision: "deny", reason: URL_DENIAL_REASON };
    }
  }
  if (allowedTool(name, { urlFetchConfined })) {
    return { decision: "allow" };
  }
  return { decision: "deny", reason: REASONS.get(name) ?? DENIAL_REASON };
}

async function readInput(stream, directNative) {
  const chunks = [];
  let size = 0;
  const timer = setTimeout(() => stream.destroy(new Error("timeout")), READ_TIMEOUT_MS);
  try {
    for await (const chunk of stream) {
      size += chunk.length;
      if (size > MAX_INPUT) return undefined;
      chunks.push(chunk);
    }
    const bytes = Buffer.concat(chunks);
    return directNative
      ? new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes)
      : bytes.toString("utf8");
  } catch {
    return undefined;
  } finally {
    clearTimeout(timer);
  }
}

async function main() {
  let decision = { decision: "deny", reason: DENIAL_REASON };
  try {
    const mode = process.env[HOOK_PROFILE_ENV];
    decision = decide(await readInput(process.stdin, mode === "direct-native"), {
      mode,
      executor: process.env.COWBOY_HOOK_EXECUTOR === "executor-v1",
      modeFile: process.env.COWBOY_DIRECT_NATIVE_MODE_FILE,
      mcpServers: process.env.COWBOY_DIRECT_NATIVE_MCP_SERVERS,
      managed: hookManaged(process.env),
      urlFetchConfined: process.env[URL_FETCH_CONFINED_ENV] === "1",
    });
  } catch {
    // Already a denial.
  }
  process.stdout.write(`${JSON.stringify(decision)}\n`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  await main();
}
