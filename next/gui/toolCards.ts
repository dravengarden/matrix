// What a tool call was about, in the words of its request. Two providers put
// a tool of an MCP server on a card without its arguments: the request names
// only the tool, or only "Run MCP tool?".
import { array, record } from "../crates/service/contract.generated.ts";

type Call = { server: string; tool: string; args: Record<string, unknown> };

const NAME = /^[A-Za-z0-9_.-]{1,64}$/u;
const MATRIX = new Set(["matrix", "cowboy"]);
const VALUE = 2000;
const CARD = 8000;

const one = (input: Record<string, unknown>, ...keys: string[]): unknown => {
  const given = keys.filter((key) => Object.hasOwn(input, key));
  return given.length === 1 ? input[given[0] ?? ""] : undefined;
};

/** Codex sends {server, tool, arguments}, Antigravity's lazy call
 * {ServerName, ToolName, Arguments}. Any doubt leaves the original title. */
function mcpCall(input: unknown): Call | undefined {
  if (!record(input)) return undefined;
  const server = one(input, "server", "ServerName", "serverName", "server_name");
  const tool = one(input, "tool", "ToolName", "toolName", "tool_name");
  if (typeof server !== "string" || !NAME.test(server) || typeof tool !== "string" || !NAME.test(tool))
    return undefined;
  let args = one(input, "arguments", "Arguments");
  if (typeof args === "string") {
    try {
      args = JSON.parse(args);
    } catch {
      return undefined;
    }
  }
  // Two spellings of one field, or no arguments at all, are not a claim
  // that there are none.
  if (args === undefined || args === null) {
    if ("arguments" in input && "Arguments" in input) return undefined;
    args = {};
  }
  return record(args) ? { server, tool, args } : undefined;
}

const SECRET_NAME = /secret|token|passw|credential|cookie|authorization|api[_-]?key|private[_-]?key|signature/iu;
// No pattern starts with an open repeat: a long text is read once, not once
// per letter, and the page does not stand still.
const SECRETS: readonly (readonly [RegExp, string])[] = [
  [/-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY-----|$)/gu, "[hidden]"],
  [/\b(Bearer|Basic)\s+[\w.~+/=-]{8,}/giu, "$1 [hidden]"],
  [/\b(?:sk|pk|rk)-[\w-]{16,}|\bgh[a-z]_\w{16,}|\bgithub_pat_\w{16,}|\bglpat-[\w-]{16,}|\bxox[a-z]-[\w-]{10,}|\bAIza[\w-]{20,}|\bya29\.[\w.-]{10,}|\bAKIA[A-Z0-9]{12,}|(?<![\w-])eyJ[\w-]{8,}\.[\w-]{8,}\.[\w-]*/gu, "[hidden]"],
  [/((?:secret|token|passw|credential|cookie|authorization|api[_-]?key|private[_-]?key)[\w-]{0,64}["']?\s*[:=]\s*)(?!\[hidden\]|(?:Bearer|Basic) \[hidden\])(?:"[^"\n]*"|'[^'\n]*'|[^\s"',;&]+)/giu, "$1[hidden]"],
  [/(:\/\/)[^\s/@]+@/gu, "$1[hidden]@"],
];

function clean(value: unknown, name = "", depth = 0): unknown {
  if (value !== null && value !== undefined && SECRET_NAME.test(name)) return "[hidden]";
  if (typeof value === "string")
    return SECRETS.reduce((text, [find, put]) => text.replace(find, put), value);
  if (depth > 12) return "[too deep to show]";
  if (array(value)) return value.map((item) => clean(item, name, depth + 1));
  if (record(value))
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, clean(item, key, depth + 1)]));
  return value;
}

// What is cut is said, so that nobody approves an unseen rest unknowingly.
function cut(text: string, limit: number): string {
  const all = Array.from(text);
  return all.length <= limit
    ? text
    : `${all.slice(0, limit).join("")}\n[${String(all.length - limit)} more characters not shown]`;
}

function lines(args: Record<string, unknown>): string[] {
  const safe = clean(args);
  return record(safe)
    ? Object.entries(safe).map(([key, value]) =>
        cut(`${key}: ${typeof value === "string" ? value : JSON.stringify(value)}`, VALUE))
    : [];
}

function reads({ server, tool, args }: Call): boolean {
  if (!MATRIX.has(server)) return false;
  const name = tool.replace(/^(?:matrix|cowboy)_/u, "");
  if (name === tool) return false;
  if (name === "status" || name === "read" || name === "receipt") return true;
  return name === "execute" &&
    ["calls.list", "calls.get", "calls.result", "receipts.get"].includes(String(args["action"]));
}

function text(call: Call): string {
  const { server, tool, args } = call;
  const action = args["action"];
  // The action of matrix_execute belongs beside its name, its own arguments below.
  if (MATRIX.has(server) && /_execute$/u.test(tool) && typeof action === "string") {
    const { action: _named, arguments: inner, ...rest } = args;
    const own = record(inner) ? lines(inner) : lines({ arguments: inner });
    return cut([`${server} · ${tool} · ${action}`, ...own, ...lines(rest)].join("\n"), CARD);
  }
  return cut([`${server} · ${tool}`, ...lines(args)].join("\n"), CARD);
}

/** Only the words of the card. The request, its options and what needs an
 * approval stay as the worker sent them. */
export function describe(tool: unknown, known?: unknown): unknown {
  if (!record(tool)) return tool;
  const call = mcpCall(tool["rawInput"]) ?? mcpCall(known);
  if (call === undefined) return tool;
  const { risk: _declared, ...rest } = tool;
  return { ...rest, title: text(call), risk: reads(call) ? "read" : "write" };
}

/** Whether an update announces a call that `describe` can explain. */
export const explains = (input: unknown): boolean => mcpCall(input) !== undefined;
