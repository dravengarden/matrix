import { isTruthy } from "./truth.ts";
// What a tool call is about, in full. Two providers put a tool of an MCP
// server on a card without its arguments: the request names only the tool, or
// only "Run MCP tool?". Nothing here is shortened or hidden, also no secret: a
// person sees what they allow. Every line says whose text it is, and a sign
// that cannot be seen is written as a mark in ⟦ ⟧. Such a bracket in the text
// itself is written as a mark too, so no text can imitate one.
import { record } from "../crates/service/contract.generated.ts";

type Call = {
  server: string;
  tool: string;
  args: unknown;
  // What else the request says.
  rest: Record<string, unknown>;
};

const NAME = /^[\w.-]{1,64}$/u;
const MATRIX = new Set(["matrix", "cowboy"]);
const SERVER = ["server", "ServerName", "serverName", "server_name"];
const TOOL = ["tool", "ToolName", "toolName", "tool_name"];
const COMMAND = ["command", "cmd", "CommandLine", "commandLine", "command_line"];
const ARGUMENTS = ["arguments", "Arguments"];

const has = (input: Record<string, unknown>, keys: readonly string[]) =>
  keys.filter((key) => Object.hasOwn(input, key));
/** Whether this is the input of an MCP call, clear or not. */
const mcpLike = (input: unknown): input is Record<string, unknown> =>
  record(input) && has(input, SERVER).length > 0 && has(input, TOOL).length > 0;

/** Codex sends {server, tool, arguments}, Antigravity's lazy call
 * {ServerName, ToolName, Arguments}. In doubt there is no summary. */
function mcpCall(input: unknown): Call | undefined {
  if (!mcpLike(input)) return undefined;
  const used = [has(input, SERVER), has(input, TOOL), has(input, ARGUMENTS)];
  if (used.some((keys) => keys.length > 1)) return undefined;
  const [server, tool, args] = used.map((keys) => (keys[0] === undefined ? undefined : input[keys[0]]));
  if (typeof server !== "string" || !NAME.test(server) || typeof tool !== "string" || !NAME.test(tool))
    return undefined;
  const known = new Set(used.flat());
  const rest = Object.fromEntries(Object.entries(input).filter(([key]) => !known.has(key)));
  return { server, tool, args: parsed(args), rest };
}

// Arguments sent as text are read only if nothing gets lost on the way, such
// as the first of two fields with one name. Else the text itself is shown.
function parsed(args: unknown): unknown {
  if (typeof args !== "string") return args;
  try {
    const value: unknown = JSON.parse(args);
    const bare = args.replace(/("(?:[^"\\]|\\.)*")|\s+/gu, "$1");
    return record(value) && JSON.stringify(value) === bare ? value : args;
  } catch {
    return args;
  }
}

// Signs that have no look of their own, or the look of a plain space.
const UNSEEN = /[⟦⟧]|[\p{Cc}\p{Cf}\p{Cs}\p{Co}\p{Cn}\p{Zl}\p{Zp}\p{Default_Ignorable_Code_Point}\u2800]|(?! )\p{Zs}| +/gu;
const readable = (text: string) => text.replace(UNSEEN, (sign: string, at: number) => {
  if (sign === "\n") return sign;
  if (sign.startsWith(" ")) {
    const after = at + sign.length;
    const ends = after === text.length || text[after] === "\n";
    return ends ? `⟦${String(sign.length)} ${sign.length === 1 ? "space" : "spaces"}⟧` : sign;
  }
  return sign === "\t" ? "⟦tab⟧"
    : `⟦U+${(sign.codePointAt(0) ?? 0).toString(16).toUpperCase().padStart(4, "0")}⟧`;
});

// ---- Lines ----
const WIDTH = 100;
// A line that is too long for a card goes on behind its own sign, so that the
// end is not out of sight. The first line of a text has another one.
function folded(line: string, first: string, next: string): string[] {
  const signs = Array.from(line);
  const rows = [];
  for (let at = 0; at === 0 || at < signs.length; at += WIDTH)
    rows.push((at === 0 ? first : next) + signs.slice(at, at + WIDTH).join(""));
  return rows;
}

const keyed = (key: string) => (NAME.test(key) ? readable(key) : readable(JSON.stringify(key)));

function field(key: string, value: unknown, indent: string): string[] {
  const name = indent + keyed(key);
  if (typeof value !== "string") {
    const text = value === undefined ? "none" : readable(JSON.stringify(value));
    return folded(text, `${name}: `, `${indent}┆ `);
  }
  const text = readable(value);
  if (!text.includes("\n") && text.length <= WIDTH) return [`${name}: "${text}"`];
  const lines = text.split("\n");
  return [
    `${name}: ${String(lines.length)} ${lines.length === 1 ? "line" : "lines"}, ${String(value.length)} characters`,
    ...lines.flatMap((line) => folded(line, `${indent}│ `, `${indent}┆ `)),
  ];
}
const fields = (values: Record<string, unknown>, indent: string) =>
  Object.entries(values).flatMap(([key, value]) => field(key, value, indent));

function group(name: string, value: unknown): string[] {
  return record(value) && Object.keys(value).length > 0
    ? [`${name}:`, ...fields(value, "  ")]
    : field(name, value, "");
}

function text({ server, tool, args, rest }: Call): string {
  const head = `${readable(server)} · ${readable(tool)}`;
  const extra = Object.keys(rest).length > 0 ? group("also in the request", rest) : [];
  // The action of matrix_execute belongs beside its name.
  if (MATRIX.has(server) && /_execute$/u.test(tool) && record(args)) {
    const { action, arguments: own, ...others } = args;
    if (typeof action === "string" && NAME.test(action))
      return [
        `${head} · ${readable(action)}`,
        ...fields(others, ""),
        ...group("arguments", own),
        ...extra,
      ].join("\n");
  }
  return [head, ...group("arguments", args), ...extra].join("\n");
}

function reads({ server, tool, args }: Call): boolean {
  if (!MATRIX.has(server)) return false;
  const name = tool.replace(/^(?:matrix|cowboy)_/u, "");
  if (name === tool) return false;
  if (name === "status" || name === "read" || name === "receipt") return true;
  return name === "execute" && record(args) &&
    ["calls.list", "calls.get", "calls.result", "receipts.get"].includes(String(args["action"]));
}

const risks = (tool: Record<string, unknown>): unknown => {
  const of = (value: unknown) => (record(value) ? value["risk"] : undefined);
  return tool["risk"] ?? of(tool["_cowboy"]) ?? of(tool["_meta"]);
};

// The adapter is bundled separately from the page. Match the desktop
// classifier in desktop/attention/approvalRisk.ts on the original command.
type ApprovalRisk = "read" | "write" | "production";

const PRODUCTION =
  /\b(?:prod|production|deploy|migrat\w*|sys-activate)\b|--remote\b|\bterraform\s+apply\b|\bkubectl\s+(?:apply|delete)\b/i;
const READ =
  /^(?:cat|ls|rg|grep|head|tail|wc|find|journalctl|git\s+(?:status|diff|log|show))(?:\s|$)/;
const MUTATING_FLAGS =
  /(?:^|\s)(?:-delete|-exec(?:dir)?|-ok(?:dir)?|-fprint\w*|-fls|-i|--in-place|-o|--output|--pre(?:-glob)?|--ext-diff|--textconv|--vacuum\S*|--rotate|--flush|--sync|--update-catalog|--setup-keys|--relinquish-var|--smart-relinquish-var)(?:\s|=|$)/;

/** Presentation only, not a permission policy. A short allowlist is safe to
 * compact: ambiguous shell syntax, wrappers and unknown tools stay expanded.
 * Never classify a command from an allow-looking substring or truncated prefix. */
function classifyApprovalRisk(subject: string): ApprovalRisk {
  if (PRODUCTION.test(subject)) return "production";
  const command = subject.trim();
  if (command === "" || /[<>`$\\\r]/.test(command)) return "write";
  if (/^delegate\s.+--tools read-only(?:\s|$)/.test(command) && !/[;&|\n]/.test(command))
    return "read";
  const segments = command.split(/&&|\|\||[;&|\n]/);
  return segments.every((part) => READ.test(part.trim()) && !MUTATING_FLAGS.test(part))
    ? "read"
    : "write";
}

/** Only the words of the card. The request, its options and what needs an
 * approval stay as the worker sent them, and so does a risk it declares. */
export function describe(tool: unknown, known?: unknown, reviewer?: string): unknown {
  if (!record(tool)) return tool;
  const own = tool["rawInput"];
  const missing = own === undefined;
  const label = typeof tool["title"] === "string" ? tool["title"] : "";
  const shell = /^run command[?]?$/iu.test(label.trim());
  const mcp = /\bMCP tool\b/iu.test(label);
  const fallback = mcpLike(known) ? mcp : shell;
  const input = missing && fallback ? known : own;
  const source = missing ? ["⟦Input from the tool announcement.⟧"] : [];
  const declared = risks(tool);
  if (!mcpLike(input)) {
    const keys = record(input) ? has(input, COMMAND) : [];
    const value = record(input) && keys.length === 1 && keys[0] !== undefined ? input[keys[0]] : undefined;
    const line = typeof value === "string" ? value : Array.isArray(value) && value.length > 0 &&
      value.every(v=>typeof v === "string") ? JSON.stringify(value) : undefined;
    if (record(input) && isTruthy(line?.trim())) {
      const { command, cmd: _cmd, ...rest } = input;
      if (!missing && typeof command === "string" && tool["title"] === command &&
          command.length <= WIDTH && readable(command) === command && Object.keys(input).length === 1) return tool;
      // The phone uses the title. The desktop prefers command/cmd, even
      // when this would omit the working directory or the rest of argv.
      const title = [readable(tool["title"] == null ? "Run command?" : label), ...source, ...fields(input, "")].join("\n");
      const inferred = classifyApprovalRisk(line);
      const risk = inferred === "production" ? inferred : declared ?? inferred;
      return { ...tool, title, risk, ...(missing ? {} : { rawInput: rest }) };
    }
    if (shell || keys.length > 0) {
      const {command:_command,cmd:_cmd,...rest} = record(own) ? own : {};
      const title = [readable(label), "⟦The command is not known here.⟧",
        ...(record(own) ? fields(own,"") : [])].join("\n");
      return {...tool,title,...(record(own) ? {rawInput:rest} : {})};
    }
    // Without its arguments nobody can tell this call from another one.
    return missing && typeof tool["title"] === "string" && /\bMCP tool\b/iu.test(tool["title"])
      ? { ...tool, title: `${tool["title"]}\n⟦The arguments of call ${readable(JSON.stringify(tool["toolCallId"] ?? ""))} are not known here.⟧` }
      : tool;
  }
  const call = mcpCall(input);
  if (call != null && MATRIX.has(call.server) && /_execute$/u.test(call.tool) &&
      record(call.args) && call.args["action"] === "review.start")
    source.push((reviewer != null && reviewer !== "") ? "⟦Reviewer under current settings · " + readable(reviewer) + "⟧" :
      "⟦Reviewer model unknown.⟧");
  let title: string;
  try {
    title = call === undefined ? group("MCP call", input).join("\n") : text(call);
  } catch {
    title = "MCP call\n⟦Its arguments are nested too deeply to be shown. Deny it.⟧";
  }
  // The page shows a command beside the call instead of the title. The title
  // names it already, with everything else.
  const { command, cmd, ...others } = input;
  const alone = missing || (command === undefined && cmd === undefined) ? {} : { rawInput: others };
  return { ...tool, ...alone, title: [...source,title].join("\n"), risk: declared ?? (call !== undefined && reads(call) ? "read" : "write") };
}

/** Whether an update announces a call that `describe` can explain. */
export const explains = (input: unknown): boolean => mcpLike(input) || (record(input) && has(input, COMMAND).length > 0);
