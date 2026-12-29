// What a tool call is about, in full. Two providers put a tool of an MCP
// server on a card without its arguments: the request names only the tool, or
// only "Run MCP tool?". Nothing here is shortened, and two different calls
// never read the same: every line says whose text it is, and what a person
// could not see or tell apart is written as a mark in ⟦ ⟧. Such a bracket in
// the text itself is written as a mark too, so no text can imitate one.
import { array, record } from "../crates/service/contract.generated.ts";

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

// ---- Secrets ----
// Only a value that can be nothing but data is masked: one word without a
// path, a variable or a shell sign, and not a plain word or number that could
// be an order. Anything else stays readable, even beside the name of a secret.
const WORD = "[A-Za-z0-9_+=~-]";
const END = String.raw`(?![\w+=~./$@%\x60(\\:-])`;
const NAMES = "password|passwd|passphrase|secret|token|credentials?|cookie|api[_-]?key|access[_-]?key|private[_-]?key|authorization";
const DATA = new RegExp(`^${WORD}+$`, "u");
const NAMED = new RegExp(`(?:${NAMES})$`, "iu");
const opaque = (value: string) =>
  !/^(?:[a-z-]+|\d+|[A-Z][a-z]+|TRUE|FALSE|NULL|NONE)$/u.test(value);

// Each pattern is what stands before the secret, then the secret. None starts
// with an open repeat and none looks far: a long text is read once, not once
// per letter.
const SECRETS: readonly RegExp[] = [
  /()(\b(?:sk|pk|rk)-[\w-]{16,}|\bgh[a-z]_\w{16,}|\bgithub_pat_\w{16,}|\bglpat-[\w-]{16,}|\bxox[a-z]-[\w-]{10,}|\bAIza[\w-]{20,}|\bya29\.[\w.-]{10,}|\bAKIA[A-Z0-9]{12,}|(?<![\w-])eyJ[\w-]{8,}\.[\w-]{8,}\.[\w-]*)/gu,
  new RegExp(String.raw`(\b(?:Bearer|Basic)[ \t]{1,4})(${WORD}{8,512})${END}`, "giu"),
  new RegExp(String.raw`((?:${NAMES})["']?[ \t]{0,4}[:=][ \t]{0,4}["']?)(${WORD}{1,512})${END}`, "giu"),
  new RegExp(String.raw`(--(?:[a-z]{1,16}-){0,3}(?:${NAMES})[ \t]{1,4}["']?)(${WORD}{1,512})${END}`, "giu"),
  new RegExp(String.raw`(:\/\/[^\s/:@]{0,256}:)(${WORD}{1,256})(?=@)`, "gu"),
  /(-----BEGIN [A-Z ]{0,40}PRIVATE KEY-----)((?:(?:\s|\\n){1,4}[A-Za-z0-9+/=]{48,})+(?:(?:\s|\\n){1,4}[A-Za-z0-9+/=]{1,64}(?=(?:\s|\\n){1,4}-----END ))?)/gu,
];

// The same number is the same value, so two calls that differ only in a
// secret still read differently. It says nothing about the value.
const numbers = new Map<string, number>();
function masked(secret: string): string {
  const number = numbers.get(secret) ?? numbers.size + 1;
  numbers.set(secret, number);
  return `⟦secret ${String(number)}, ${String(secret.length)} characters hidden⟧`;
}

// Signs that have no look of their own, or the look of a plain space.
const UNSEEN = /[⟦⟧]|[\p{Cc}\p{Cf}\p{Cs}\p{Co}\p{Cn}\p{Zl}\p{Zp}\p{Default_Ignorable_Code_Point}\u2800]|(?! )\p{Zs}| +/gu;
const unseen = (text: string, last: boolean) => text.replace(UNSEEN, (sign: string, at: number) => {
  if (sign === "\n") return sign;
  if (sign.startsWith(" ")) {
    const after = at + sign.length;
    const ends = after === text.length ? last : text[after] === "\n";
    return ends ? `⟦${String(sign.length)} ${sign.length === 1 ? "space" : "spaces"}⟧` : sign;
  }
  return sign === "\t" ? "⟦tab⟧"
    : `⟦U+${(sign.codePointAt(0) ?? 0).toString(16).toUpperCase().padStart(4, "0")}⟧`;
});

function readable(text: string, name = ""): string {
  if (NAMED.test(name) && DATA.test(text) && opaque(text)) return masked(text);
  const found: (readonly [number, number])[] = [];
  for (const pattern of SECRETS)
    for (const match of text.matchAll(pattern)) {
      const secret = match[2] ?? "";
      const start = match.index + (match[1] ?? "").length;
      if (opaque(secret)) found.push([start, start + secret.length]);
    }
  let done = 0;
  let out = "";
  for (const [start, end] of found.toSorted((a, b) => a[0] - b[0] || b[1] - a[1])) {
    if (start < done) continue;
    out += unseen(text.slice(done, start), false) + masked(text.slice(start, end));
    done = end;
  }
  return out + unseen(text.slice(done), true);
}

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

function inner(value: unknown, name: string, depth: number): unknown {
  if (typeof value === "string") return readable(value, name);
  if (depth > 32) throw new RangeError("too deep");
  if (array(value)) return value.map((item) => inner(item, name, depth + 1));
  if (record(value))
    return Object.fromEntries(Object.entries(value).map(([key, item]) =>
      [readable(key), inner(item, key, depth + 1)]));
  return value;
}

function field(key: string, value: unknown, indent: string): string[] {
  const name = indent + keyed(key);
  if (typeof value !== "string") {
    const text = value === undefined ? "none" : JSON.stringify(inner(value, key, 0));
    return folded(text, `${name}: `, `${indent}┆ `);
  }
  const text = readable(value, key);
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

/** Only the words of the card. The request, its options and what needs an
 * approval stay as the worker sent them, and so does a risk it declares. */
export function describe(tool: unknown, known?: unknown): unknown {
  if (!record(tool)) return tool;
  const own = tool["rawInput"];
  const missing = own === undefined || own === null || (record(own) && Object.keys(own).length === 0);
  const input = missing ? known : own;
  const declared = risks(tool);
  if (!mcpLike(input)) {
    // Without its arguments nobody can tell this call from another one.
    return missing && typeof tool["title"] === "string" && /\bMCP tool\b/iu.test(tool["title"])
      ? { ...tool, title: `${tool["title"]}\n⟦The arguments of call ${readable(JSON.stringify(tool["toolCallId"] ?? ""))} are not known here.⟧` }
      : tool;
  }
  const call = mcpCall(input);
  let title: string;
  try {
    title = call === undefined ? group("MCP call", input).join("\n") : text(call);
  } catch {
    title = `MCP call\n⟦It is too deep to be shown. ${String(JSON.stringify(input).length)} characters.⟧`;
  }
  return { ...tool, title, risk: declared ?? (call !== undefined && reads(call) ? "read" : "write") };
}

/** Whether an update announces a call that `describe` can explain. */
export const explains = (input: unknown): boolean => mcpLike(input);
