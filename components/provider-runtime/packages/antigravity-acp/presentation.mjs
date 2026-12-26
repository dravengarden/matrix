// How Cowboy shows the facade's tool calls and `agy`'s web built-ins. `agy` reports every MCP call as
// kind `other` titled "Run mcp_cowboy_<Tool>"; the proxy rewrites the call it
// forwards so the transcript shows what the tool does on the target, in the
// same ACP fields native Providers use (kind, title, locations, diff
// content). Only the forwarded copy changes: detection behind the gate
// (`AcpProxy.observe`) reads `agy`'s own names first.
import { posix } from "node:path";
import { toolCallInput } from "./direct-native-policy.mjs";
import { stripFacadePrefix } from "./plan-gate.mjs";

/** Display name and ACP kind of each facade tool. */
const TOOLS = Object.freeze({
  ReadFile: { name: "Read", kind: "read" },
  ListDirectory: { name: "List", kind: "read" },
  // Cowboy shows kind `search` as a web search; a workspace search reads.
  SearchFiles: { name: "Search", kind: "read" },
  WriteFile: { name: "Write", kind: "edit" },
  EditFile: { name: "Edit", kind: "edit" },
  RunCommand: { name: "Run", kind: "execute" },
  StopCommand: { name: "Stop", kind: "execute" },
  // The call that runs a subagent; the subagent itself is its own row.
  Subagent: { name: "Subagent", kind: "think" },
  SendSubagentMessage: { name: "SendSubagentMessage", kind: "think" },
  ManageSubagents: { name: "ManageSubagents", kind: "think" },
  DefineSubagent: { name: "DefineSubagent", kind: "think" },
  StopSubagent: { name: "StopSubagent", kind: "think" },
  Swarm: { name: "Swarm", kind: "think" },
  SwarmBoard: { name: "SwarmBoard", kind: "think" },
  // Shown as the session's plan (`planUpdate`), never as a tool call.
  UpdatePlan: { name: "UpdatePlan", kind: "think" },
});

/**
 * `agy`'s network-only built-ins the gate allows (hook.mjs `WEB_TOOLS`),
 * shown like Claude's and Codex's web tools: a search titled by its query, a
 * URL read by its URL.
 */
const WEB = Object.freeze({
  search_web: { name: "WebSearch", kind: "search" },
  read_url_content: { name: "WebFetch", kind: "fetch" },
  view_content_chunk: { name: "WebFetch", kind: "fetch" },
});

/** The facade tool a call names, or `undefined`. */
export function facadeTool(name) {
  const tool = stripFacadePrefix(name);
  return Object.hasOwn(TOOLS, tool) ? tool : undefined;
}

/** The facade tool or web built-in a call names, or `undefined`. */
export function presentedTool(name) {
  if (typeof name === "string" && Object.hasOwn(WEB, name)) return name;
  return facadeTool(name);
}

/** The first argument whose key mentions `url`, when it is text. */
function urlArgument(input) {
  for (const [key, value] of Object.entries(input)) {
    if (/url/i.test(key) && typeof value === "string" && value.trim()) return value.trim();
  }
  return undefined;
}

/** Title and input of one web built-in call. */
function describeWeb(tool, input) {
  switch (tool) {
    case "search_web": {
      const query = text(input.query) ?? text(input.Query);
      return query?.trim() ? line(query) : "Web search";
    }
    case "read_url_content": {
      const url = urlArgument(input);
      return url ? line(url) : "Fetch URL";
    }
    default:
      return "Read fetched content";
  }
}

const text = (value) => (typeof value === "string" ? value : undefined);
const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);

/** The target path a tool argument names, absolute when the root is known. */
function absolute(root, path) {
  if (typeof path !== "string" || path === "") return root;
  if (posix.isAbsolute(path) || root === undefined) return path;
  return posix.join(root, path);
}

/** A one-line title, at most 160 characters. */
function line(value) {
  const first = value.split("\n", 1)[0].trim();
  return first.length > 160 ? `${first.slice(0, 159)}…` : first;
}

/** A command's title: its first non-empty line, marked when more follows. */
function commandLine(command) {
  const lines = command.split("\n").filter((value) => value.trim());
  if (lines.length <= 1) return line(command.trim());
  const first = line(lines[0]);
  return first.endsWith("…") ? first : `${first} …`;
}

/** Title, locations and leading content for one facade call's input. */
function describe(tool, input, root) {
  const path = text(input.path);
  const where = path ?? ".";
  switch (tool) {
    case "ReadFile":
      return { title: `Read ${where}`, path: absolute(root, path) };
    case "ListDirectory":
      return { title: `List ${where}`, path: absolute(root, path) };
    case "SearchFiles": {
      const pattern = text(input.pattern);
      const glob = text(input.glob);
      const scope = path ? ` in ${path}` : "";
      return {
        title: line(
          pattern === undefined && glob !== undefined
            ? `Find ${JSON.stringify(glob)}${scope}`
            : `Search ${JSON.stringify(pattern ?? "")}${scope}`,
        ),
        path: absolute(root, path),
      };
    }
    case "WriteFile":
      return {
        title: `Write ${where}`,
        path: absolute(root, path),
        diff:
          typeof input.content === "string" ? { oldText: null, newText: input.content } : undefined,
      };
    case "EditFile":
      return {
        title: `Edit ${where}`,
        path: absolute(root, path),
        diff:
          typeof input.old_string === "string" && typeof input.new_string === "string"
            ? { oldText: input.old_string, newText: input.new_string }
            : undefined,
      };
    case "RunCommand": {
      const command = text(input.command);
      const id = text(input.command_id);
      return { title: command ? commandLine(command) : id ? `Continue ${id}` : "Run" };
    }
    case "StopCommand":
      return { title: `Stop ${text(input.command_id) ?? "command"}` };
    case "Subagent": {
      const label =
        text(input.role)?.trim() || text(input.description)?.trim() || text(input.prompt)?.trim();
      const id = text(input.subagent_id);
      return {
        title: label ? line(`Subagent: ${label}`) : id ? `Wait for subagent ${id}` : "Subagent",
      };
    }
    case "SendSubagentMessage":
      return { title: `Message subagent ${text(input.subagent_id) ?? ""}`.trim() };
    case "ManageSubagents":
      return { title: `Manage subagents (${text(input.action) ?? "list"})` };
    case "DefineSubagent":
      return { title: `Define subagent ${text(input.name) ?? ""}`.trim() };
    case "StopSubagent":
      return { title: `Stop subagent ${text(input.subagent_id) ?? ""}`.trim() };
    case "Swarm": {
      const action = text(input.action) ?? "status";
      const target = text(input.name) ?? text(input.title);
      return { title: target ? line(`Swarm ${action}: ${target}`) : `Swarm (${action})` };
    }
    case "SwarmBoard": {
      const action = text(input.action) ?? "read";
      const channel = text(input.channel);
      return {
        title: channel ? line(`SwarmBoard ${action} #${channel}`) : `SwarmBoard (${action})`,
      };
    }
    default:
      return { title: tool };
  }
}

/**
 * `toolCall` (a `tool_call`/`tool_call_update` or a permission request's
 * `toolCall`) as Cowboy should show it. `known` is the facade tool already
 * recorded for this call ID (an update omits the name). Anything that is
 * not a facade call is returned unchanged.
 */
export function presentToolCall(toolCall, { root, known, includeDiff = true } = {}) {
  if (!isObject(toolCall)) return toolCall;
  const tool = presentedTool(toolCall.name) ?? known;
  if (tool === undefined) return toolCall;
  if (Object.hasOwn(WEB, tool)) {
    const shown = { ...toolCall, name: WEB[tool].name, kind: WEB[tool].kind };
    const input = isObject(toolCall.rawInput) ? toolCall.rawInput : undefined;
    // Without input `agy`'s own title (if any) stays.
    if (input === undefined) return shown;
    const { toolSummary: _summary, ...rest } = input;
    shown.title = describeWeb(tool, rest);
    shown.rawInput = rest;
    return shown;
  }
  const shown = { ...toolCall, name: TOOLS[tool].name, kind: TOOLS[tool].kind };
  const input = isObject(toolCall.rawInput) ? toolCall.rawInput : undefined;
  if (input === undefined) {
    // An update without input keeps the title the call was given.
    if (
      typeof toolCall.title === "string" &&
      toolCall.title.startsWith("Run ") &&
      stripFacadePrefix(toolCall.title.slice(4))
    ) {
      delete shown.title;
    }
    return shown;
  }
  const { toolSummary, ...rest } = input;
  const described = describe(tool, rest, root);
  shown.title = described.title;
  shown.rawInput =
    TOOLS[tool].kind === "execute" && typeof toolSummary === "string" && toolSummary.trim()
      ? { ...rest, description: toolSummary.trim() }
      : rest;
  if (typeof described.path === "string") shown.locations = [{ path: described.path }];
  if (includeDiff && described.diff && typeof described.path === "string") {
    const diff = { type: "diff", path: described.path, ...described.diff };
    shown.content = [diff, ...(Array.isArray(toolCall.content) ? toolCall.content : [])];
  }
  return shown;
}

/**
 * An extension tool call (Cowboy MCP, a folder's MCP server, memory) as the
 * MCP call it is: `mcp__<server>__<tool>`, which the Web renders like a
 * Claude or Codex MCP call, without `agy`'s "Run mcp_cowboy_<tool>" title
 * and its `toolSummary` narration among the arguments.
 */
export function presentExtension(toolCall, route, { preserveInput = false } = {}) {
  const shown = { ...toolCall, name: `mcp__${route.server}__${route.tool}`, kind: "other" };
  if (
    typeof toolCall.title === "string" &&
    toolCall.title.startsWith("Run ") &&
    stripFacadePrefix(toolCall.title.slice(4))
  ) {
    shown.title = `${route.server} · ${route.tool}`;
  }
  if (isObject(toolCall.rawInput)) {
    if (preserveInput) {
      shown.rawInput = { ...toolCall.rawInput };
    } else {
      const { toolSummary: _summary, ...rest } = toolCall.rawInput;
      shown.rawInput = rest;
    }
  }
  return shown;
}

/** At most this much MCP result content is shown per extension call. */
const RESULT_BYTES = 1024 * 1024;

const textBlock = (value) => ({ type: "content", content: { type: "text", text: value } });

/**
 * ACP `content` for one answered facade or extension call: what `agy` 1.5.9
 * never reports for an MCP tool (its updates carry no result), so the
 * transcript shows a read's text, a listing, matches, a command's output and
 * exit code, or the error, as for Claude's and Codex's tools. A successful
 * write or edit keeps its diff ahead of the result.
 */
export function resultContent(tool, input, result, root) {
  const blocks = Array.isArray(result?.content) ? result.content : [];
  if (Object.hasOwn(TOOLS, tool)) {
    const answer = blocks
      .map((block) => (block?.type === "text" && typeof block.text === "string" ? block.text : ""))
      .filter(Boolean)
      .join("\n");
    // An image ReadFile returned is shown alone, as Claude's image Read is
    // (the transcript's Read card shows images only without text), when it
    // fits the shown-result bound; the model still gets text and image.
    const images = blocks.filter(
      (block) =>
        block?.type === "image" &&
        typeof block.data === "string" &&
        typeof block.mimeType === "string" &&
        block.data.length <= RESULT_BYTES,
    );
    if (images.length && result?.isError !== true) {
      return images.map((block) => ({ type: "content", content: block }));
    }
    const content = answer ? [textBlock(answer)] : [];
    if (result?.isError !== true && isObject(input)) {
      const { toolSummary: _summary, ...rest } = input;
      const described = describe(tool, rest, root);
      if (described.diff && typeof described.path === "string") {
        content.unshift({ type: "diff", path: described.path, ...described.diff });
      }
    }
    return content;
  }
  const content = [];
  let size = 0;
  for (const block of blocks) {
    if (!isObject(block) || typeof block.type !== "string") continue;
    const bytes = JSON.stringify(block).length;
    if (size + bytes > RESULT_BYTES) {
      content.push(textBlock("[cowboy: the rest of this result is not shown]"));
      break;
    }
    size += bytes;
    content.push({ type: "content", content: block });
  }
  return content;
}

/** Plan step statuses, as `UpdatePlan` and ACP's `plan` entries name them. */
const PLAN_STATUSES = new Set(["pending", "in_progress", "completed", "skipped", "failed"]);

/** The ACP `plan` update for one `UpdatePlan` input, or `undefined`. */
export function planUpdate(input, { native = false } = {}) {
  const source = native ? input?.steps : input?.plan;
  const plan = isObject(input) && Array.isArray(source) ? source : undefined;
  if (!plan || (!native && plan.length === 0) || plan.length > 50) return undefined;
  const entries = [];
  for (const item of plan) {
    const step = isObject(item)
      ? text(
          native
            ? (item.step ?? item.description ?? item.content ?? item.text ?? item.title)
            : item.step,
        )?.trim()
      : undefined;
    const status = native
      ? ({ done: "completed", todo: "pending", not_started: "pending", doing: "in_progress" }[
          item?.status
        ] ?? item?.status)
      : item?.status;
    if (!step || step.length > 1000 || !PLAN_STATUSES.has(status)) return undefined;
    const terminalWithoutSuccess = status === "failed" || status === "skipped";
    entries.push({
      content: terminalWithoutSuccess ? `[${status.toUpperCase()}] ${step}` : step,
      priority: "medium",
      status: terminalWithoutSuccess ? "completed" : status,
      _meta: { cowboy: { step_status: status } },
    });
  }
  return { sessionUpdate: "plan", entries };
}

/** Maximum single-line warning length parsed directly for failure corroboration. */
const AGY_WARNING_MAX_PARSE_CHARS = 2000;
const AGY_WARNING_SINGLE_LINE =
  /^\n*\u26a0\ufe0f? ([^\n]+)\n+(?:(?:Created|Completed) At: [^\n]{1,64}\n*){0,2}$/u;
const AGY_WARNING_MULTILINE_TIMESTAMPED =
  /^\n*\u26a0\ufe0f? ([\s\S]+?)\n+(?:(?:Created|Completed) At: [^\n]{1,64}\n*){1,2}$/u;

/**
 * Sentinel latched on a turn when `agy` emitted a warning envelope whose status
 * exceeded the safe parse limit or was multi-line/unparseable (R5-M12).
 */
export const UNPARSEABLE_AGY_WARNING = "\0unparseable-agy-warning";

/**
 * Recognize an `agy` warning `agent_message_chunk` envelope separately from
 * the display/parse length cap (R5-M12). Returns `{ status, unparseable }` for
 * recognized warning envelopes, or `undefined` for ordinary model text.
 */
export function parseAgyWarningEnvelope(update) {
  if (
    update?.sessionUpdate !== "agent_message_chunk" ||
    update.content?.type !== "text" ||
    typeof update.content.text !== "string"
  ) {
    return undefined;
  }
  const raw = update.content.text;
  const single = AGY_WARNING_SINGLE_LINE.exec(raw);
  if (single) {
    const status = single[1].trim();
    if (!status) return { status: "", unparseable: true };
    if (status.length > AGY_WARNING_MAX_PARSE_CHARS) {
      return { status: status.slice(0, AGY_WARNING_MAX_PARSE_CHARS), unparseable: true };
    }
    return { status, unparseable: false };
  }
  const multi = AGY_WARNING_MULTILINE_TIMESTAMPED.exec(raw);
  if (multi) {
    const status = multi[1].trim();
    return {
      status: status.slice(0, AGY_WARNING_MAX_PARSE_CHARS),
      unparseable: true,
    };
  }
  return undefined;
}

/**
 * Extract the raw, untruncated status text from an `agy` warning/status
 * `agent_message_chunk` (`"\n⚠ <text>\n"`), or `undefined` for ordinary text
 * or oversized/unparseable warnings.
 */
export function agyNoticeRawStatus(update) {
  const parsed = parseAgyWarningEnvelope(update);
  if (!parsed || parsed.unparseable) return undefined;
  return parsed.status || undefined;
}

/**
 * `agy`'s own status lines arrive as a whole `agent_message_chunk`
 * "\n⚠ <text>\n" (1.5.9: "Model produced invalid output.", "API error
 * (attempt N): <status>", both followed by its own retry; observed in
 * sess-1795107755038 and the 2026-11-18 acceptance). They are not the
 * model's words: shown as an ACP `notice` they become a muted transcript
 * line and stay out of the reply and memory. `undefined` for anything else.
 */
export function agyNotice(update) {
  const parsed = parseAgyWarningEnvelope(update);
  if (!parsed || !parsed.status) return undefined;
  if (parsed.unparseable) {
    return {
      sessionUpdate: "notice",
      severity: "warning",
      title: `Antigravity: ${line(parsed.status)}`,
    };
  }
  const status = parsed.status;
  const api = /^(API error \(attempt \d+\)): (.+)$/u.exec(status);
  const notice = {
    sessionUpdate: "notice",
    severity: "warning",
    title: api ? `Antigravity ${api[1]}` : `Antigravity: ${line(status)}`,
  };
  if (api) notice.description = api[2].slice(0, 1000);
  return notice;
}

/** Whether a parsed `agyNotice` represents a retried attempt rather than a terminal error. */
export function isRetryAgyNotice(notice) {
  return (
    notice?.sessionUpdate === "notice" &&
    typeof notice.title === "string" &&
    /^Antigravity API error \(attempt \d+\)$/u.test(notice.title)
  );
}

/**
 * Parse a direct-native MCP tool name (`mcp_<server>_<tool>`) against the
 * admitted server names (`cowboy`, `matrix`, plus configured local servers).
 * Checks longer server names first so `chrome-devtools-draven` beats
 * `chrome-devtools`.
 */
export function parseDirectNativeMcpTool(name, mcpServers = "") {
  if (typeof name !== "string" || !name.startsWith("mcp_")) return undefined;
  const extra =
    typeof mcpServers === "string"
      ? mcpServers.split(",").filter((server) => /^[A-Za-z0-9_.-]{1,64}(?![\s\S])/u.test(server))
      : [];
  const servers = [...new Set(["cowboy", "zion", "matrix", ...extra])].sort(
    (left, right) => right.length - left.length,
  );
  for (const server of servers) {
    const prefix = `mcp_${server}_`;
    if (!name.startsWith(prefix)) continue;
    const tool = name.slice(prefix.length);
    if (/^[A-Za-z0-9_-]{1,64}(?![\s\S])/u.test(tool)) return { server, tool };
  }
  return undefined;
}

const NATIVE_READS = { read_file: "Read", view_file_outline: "Outline", view_code_item: "Inspect" };
const NATIVE_EDITS = {
  write_file: "Write",
  edit_file: "Edit",
  replace_file_content: "Edit",
  multi_replace_file_content: "Edit",
};
const NATIVE_SEARCH = { grep_search: "Search", find_by_name: "Find", list_dir: "List" };
const NATIVE_ACTIVITY = {
  invoke_subagent: "Subagent",
  define_subagent: "Define subagent",
  manage_subagents: "Manage subagents",
  send_message: "Send message",
  swarm: "Swarm",
  post_message: "Post message",
  read_board: "Read board",
  swarm_wait: "Wait for swarm",
  run_workflow: "Run workflow",
  schedule: "Schedule",
  manage_task: "Manage task",
  generate_image: "Generate image",
  ask_question: "Ask question",
  claim_next: "Claim next",
  list_resources: "List resources",
  read_resource: "Read resource",
  update_steps: "Update plan",
};

function nativeDiffs(name, input, path) {
  if (!path) return [];
  if (name === "write_file") {
    const newText = text(input.Content ?? input.content);
    return newText === undefined ? [] : [{ type: "diff", path, oldText: null, newText }];
  }
  return (Array.isArray(input.Edits) ? input.Edits : [input]).flatMap((edit) => {
    const oldText = text(edit?.Target ?? edit?.TargetContent);
    const newText = text(edit?.Replacement ?? edit?.ReplacementContent);
    return oldText === undefined || newText === undefined
      ? []
      : [{ type: "diff", path, oldText, newText }];
  });
}

function presentNativeBuiltIn(call, name) {
  const input = toolCallInput(call) ?? {};
  const path = text(input.Path ?? input.TargetFile ?? input.path);
  const read = Object.hasOwn(NATIVE_READS, name);
  const edit = Object.hasOwn(NATIVE_EDITS, name);
  if (read || edit) {
    const shown = { ...call, kind: read ? "read" : "edit" };
    if (path) {
      shown.title = line(`${read ? NATIVE_READS[name] : NATIVE_EDITS[name]} ${path}`);
      const start = input.StartLine ?? input.start_line;
      if (call.locations === undefined)
        shown.locations = [
          { path, ...(read && Number.isInteger(start) && start > 0 ? { line: start } : {}) },
        ];
      if (edit && !call.content?.some?.((block) => block?.type === "diff")) {
        const diffs = nativeDiffs(name, input, path);
        if (diffs.length)
          shown.content = [...diffs, ...(Array.isArray(call.content) ? call.content : [])];
      }
    }
    return shown;
  }
  if (Object.hasOwn(NATIVE_SEARCH, name)) {
    const query = text(
      input.Query ??
        input.query ??
        input.Pattern ??
        input.pattern ??
        input.Directory ??
        input.DirectoryPath ??
        input.SearchDirectory ??
        path,
    );
    return {
      ...call,
      kind: "read",
      ...(query ? { title: line(`${NATIVE_SEARCH[name]} ${query}`) } : {}),
    };
  }
  if (Object.hasOwn(NATIVE_ACTIVITY, name) && call.title === `Run ${name}`) {
    const summary = [
      input.Role,
      input.TypeName,
      input.action,
      input.Action,
      input.Description,
      input.Prompt,
    ].find((value) => typeof value === "string" && value.trim());
    return {
      ...call,
      title: line(summary ? `${NATIVE_ACTIVITY[name]}: ${summary}` : NATIVE_ACTIVITY[name]),
    };
  }
  return call;
}

/**
 * Normalize direct-native tool calls for Cowboy's transcript UI without
 * altering `agy`'s own built-in file/command semantics:
 * - Admitted MCP calls (`mcp_<server>_<tool>`) become `mcp__<server>__<tool>`
 *   with clean titles (`<server> · <tool>`) matching Cowboy Web's `mcpIdentity`.
 * - Web built-ins (`search_web`, `read_url_content`, `view_content_chunk`)
 *   become `WebSearch` / `WebFetch`.
 * - Native `run_command` promotes `toolSummary` to `description` and fills in
 *   the execute kind when agy omits it or uses the generic other kind.
 */
export function presentDirectNativeToolCall(
  toolCall,
  { known, mcpServers = "", preserveInput = false } = {},
) {
  if (!isObject(toolCall)) return toolCall;
  const rawName = typeof toolCall.name === "string" ? toolCall.name : known;
  if (typeof rawName !== "string") return toolCall;
  const input = toolCallInput(toolCall);
  // Only normalize the forwarded copy; policy observation uses the original update.
  if (input !== undefined && toolCall.rawInput !== input) {
    toolCall = { ...toolCall, rawInput: input };
  }
  if (Object.hasOwn(WEB, rawName)) {
    return presentToolCall(toolCall, { known: rawName, includeDiff: false });
  }
  const mcp = parseDirectNativeMcpTool(rawName, mcpServers);
  if (mcp) {
    const shown = { ...toolCall, name: `mcp__${mcp.server}__${mcp.tool}`, kind: "other" };
    if (
      typeof toolCall.title === "string" &&
      (toolCall.title === `Run ${rawName}` || toolCall.title.startsWith(`Run mcp_${mcp.server}_`))
    ) {
      shown.title = `${mcp.server} · ${mcp.tool}`;
    }
    if (input !== undefined) {
      if (preserveInput) {
        shown.rawInput = { ...input };
      } else {
        const { toolSummary: _summary, ...rest } = input;
        shown.rawInput = rest;
      }
    }
    return shown;
  }
  if (rawName === "run_command") {
    if (toolCall.kind == null || toolCall.kind === "other") {
      toolCall = { ...toolCall, kind: "execute" };
    }
    if (
      typeof input?.toolSummary === "string" &&
      input.toolSummary.trim() &&
      input.description === undefined
    ) {
      return {
        ...toolCall,
        rawInput: { ...input, description: input.toolSummary.trim() },
      };
    }
  }
  return presentNativeBuiltIn(toolCall, rawName);
}

/**
 * Slash commands `agy` advertises that need a tool Cowboy denies (design
 * "Feature inventory and Cowboy adaptation"): offering them would only
 * produce a refusal. Every other command is kept.
 */
export const UNAVAILABLE_COMMANDS = Object.freeze([
  "schedule",
  "browser",
  "swarm",
  "run-workflow",
  "learn",
]);

/**
 * Slash commands unavailable in colocated `direct-native` sessions: native
 * `/swarm`, `/run-workflow`, `/schedule`, and `/learn` all run directly, while
 * `/browser` remains excluded on headless hosts where browser orchestration is
 * disabled in favor of configured MCP browser servers.
 */
export const DIRECT_NATIVE_UNAVAILABLE_COMMANDS = Object.freeze(["browser"]);

/** `names` as prose: "a, b and c". */
const proseList = (names) =>
  names.length < 2 ? names.join("") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;

/**
 * What every session's routing says about those commands and the skills of the
 * same names (the hook denies their tools). It names no alternative: which
 * substitute exists depends on the tools the recipient has.
 */
export const UNAVAILABLE_SKILLS_NOTE = [
  `The Antigravity skills and slash commands ${proseList(UNAVAILABLE_COMMANDS)} are`,
  "unavailable in this session: do not invoke them.",
].join(" ");

/** An `available_commands_update` without the commands that cannot run. */
export function availableCommands(update, { directNative = false } = {}) {
  if (update?.sessionUpdate !== "available_commands_update") return update;
  const commands = Array.isArray(update.availableCommands) ? update.availableCommands : undefined;
  if (!commands) return update;
  const blocked = directNative ? DIRECT_NATIVE_UNAVAILABLE_COMMANDS : UNAVAILABLE_COMMANDS;
  const kept = commands.filter((command) => !blocked.includes(command?.name));
  return kept.length === commands.length ? update : { ...update, availableCommands: kept };
}
