import { Refusal, type T_Options } from "./contract.generated.ts";

// Keep spans of the compact serde_json source. Re-encoding parsed JS values
// would round large integers and reorder integer-like object keys.
interface Node {
  readonly start: number;
  readonly end: number;
  readonly children?: ReadonlyMap<string, Node>;
  readonly text?: string;
  readonly kind: "object" | "array" | "number" | "boolean" | "null" | "string";
}

const bytes = (s: string): number => new TextEncoder().encode(s).length;

function tree(source: string): Node | undefined {
  try {
    // Validate the grammar once. The walk below only indexes the original bytes.
    JSON.parse(source);
    const tokens = /"(?:[^"\\]|\\.)*"|[{}[\],:]|[^"{}[\],:\s]+/guy;
    function token(): string | undefined {
      return tokens.exec(source)?.[0];
    }
    function walk(depth: number): Node | undefined {
      if (depth > 128) return undefined;
      const start = tokens.lastIndex;
      const first = token();
      if (first === undefined) return undefined;
      if (first.startsWith('"')) {
        const text: unknown = JSON.parse(first);
        return typeof text === "string" && text.isWellFormed()
          ? { kind: "string", text, start, end: tokens.lastIndex }
          : undefined;
      }
      if (first !== "{" && first !== "[") {
        const kind =
          first === "null" ? "null" : first === "true" || first === "false" ? "boolean" : "number";
        return { kind, start, end: tokens.lastIndex };
      }
      const object = first === "{";
      const children = new Map<string, Node>();
      const close = object ? "}" : "]";
      while (source[tokens.lastIndex] !== close) {
        if (children.size > 0 && token() !== ",") return undefined;
        let key = String(children.size);
        if (object) {
          const literal = token();
          if (literal === undefined || token() !== ":") return undefined;
          const name: unknown = JSON.parse(literal);
          if (typeof name !== "string" || !name.isWellFormed() || children.has(name))
            return undefined;
          key = name;
        }
        const item = walk(depth + 1);
        if (item === undefined) return undefined;
        children.set(key, item);
      }
      if (token() !== close) return undefined;
      return { kind: object ? "object" : "array", start, end: tokens.lastIndex, children };
    }
    const root = walk(0);
    return tokens.lastIndex === source.length ? root : undefined;
  } catch {
    return undefined;
  }
}

function compare(a: string, b: string): number {
  const right = b[Symbol.iterator]();
  for (const c of a) {
    const d = right.next();
    if (d.done === true) return 1;
    if (c !== d.value) return (c.codePointAt(0) ?? 0) - (d.value.codePointAt(0) ?? 0);
  }
  return right.next().done === true ? 0 : -1;
}

function quoted(value: string, limit: number): string {
  let text = "";
  for (const c of value) {
    if (c === "\0") text += "\\0";
    else if (c === "\n") text += "\\n";
    else if (c === "\r") text += "\\r";
    else if (c === "\t") text += "\\t";
    else if (c === '"' || c === "'" || c === "\\") text += "\\" + c;
    else if (
      (c !== " " && /[\p{C}\p{Z}]/u.test(c)) ||
      (text === "" && /\p{Grapheme_Extend}/u.test(c))
    )
      text += "\\u{" + (c.codePointAt(0) ?? 0).toString(16) + "}";
    else text += c;
    if (text.length > limit * 2) break;
  }
  const chars = Array.from(text);
  return '"' + (chars.length > limit ? chars.slice(0, limit - 3).join("") + "..." : text) + '"';
}

function hint(value: Node): string {
  if (value.children === undefined) return "";
  if (value.kind === "array") return "; array length: " + value.children.size;
  const keys = [...value.children.keys()]
    .sort(compare)
    .slice(0, 8)
    .map((key) => quoted(key, 40));
  return "; keys (up to 8): [" + keys.join(", ") + "]";
}

function lookup(root: Node, path: string): Node | string {
  let node = root;
  let ancestor = "";
  if (path === "") return node;
  for (const part of path.slice(1).split("/")) {
    const child = node.children?.get(part.replaceAll("~1", "/").replaceAll("~0", "~"));
    if (child === undefined)
      return `not_found: JSON pointer ${quoted(path, 160)} does not exist; nearest existing ancestor ${quoted(ancestor, 160)}; pass {describe:true} at that path to discover its shape${hint(node)}`;
    ancestor += "/" + part;
    node = child;
  }
  return node;
}

function dataOf(node: Node, source: string, describe: boolean): string {
  if (!describe) return source.slice(node.start, node.end);
  if (node.children !== undefined)
    return JSON.stringify({ type: node.kind, length: node.children.size });
  if (node.text !== undefined) return JSON.stringify({ type: "string", bytes: bytes(node.text) });
  return JSON.stringify({ type: node.kind });
}

interface Selection {
  readonly path: string;
  readonly kind: "string" | "array" | "object" | "value";
  readonly describe?: boolean;
  readonly data: string;
  readonly range: { readonly offset: number; readonly next: number | null; readonly total: number };
}

function range(offset: number, limit: number, total: number): Selection["range"] {
  const end = offset + limit;
  return { offset, next: end < total ? end : null, total };
}

export function limitError(limit: number, max: number): string | undefined {
  if (limit < 0 || limit > max) return `invalid_argument: limit must be an integer 0..=${max}`;
  if (limit === 0) return `invalid_argument: limit must be 1..=${max}`;
  return undefined;
}

export function select(
  source: string,
  args: T_Options,
  auto: boolean,
): Selection | string | Refusal {
  const input = args.path ?? "";
  const path = input === "" || input.startsWith("/") ? input : "/" + input;
  if (bytes(path) > 512 || /~(?![01])/u.test(path))
    return "invalid_argument: path must be a JSON pointer of at most 512 bytes; escape ~ as ~0 and / as ~1";
  const root = tree(source);
  if (root === undefined) return new Refusal();
  const value = lookup(root, path);
  if (auto && typeof value === "string") return value;
  const limit = args.limit ?? 50;
  const offset = args.offset ?? 0;
  const describe = args.describe ?? (auto && path === "");
  const invalidOffset = "invalid_argument: offset must be an integer 0..=18446744073709551615";
  const invalidDescribe = "invalid_argument: describe must be a boolean";
  if (auto && args.describe === null) return invalidDescribe;
  if (auto && typeof value !== "string" && value.text !== undefined && !describe) {
    if (offset < 0) return invalidOffset;
    const count = Math.min(args.chars ?? 1000, 4000);
    if (count < 1) return "invalid_argument: chars must be an integer 1..=4000";
    const chars = Array.from(value.text);
    const from = Math.min(offset, chars.length);
    return {
      path,
      kind: "string",
      data: JSON.stringify(chars.slice(from, from + count).join("")),
      range: range(from, count, chars.length),
    };
  }
  const error = limitError(limit, 200);
  if (error !== undefined) return error;
  if (offset < 0) return invalidOffset;
  if (args.describe === null) return invalidDescribe;
  if (typeof value === "string") return value;
  const kind = value.kind === "object" || value.kind === "array" ? value.kind : "value";
  const total = value.children?.size ?? 1;
  if (offset > total || (kind === "value" && offset !== 0)) {
    const advice =
      args.chars === undefined || args.chars === null
        ? ""
        : "; chars only windows string paths; omit offset/chars or pass {describe:true} first, then pass a string JSON pointer in path";
    return `invalid_cursor: offset ${offset} is outside ${kind} selection (total ${total}, path ${quoted(path, 160)}, describe:${describe}); restart at offset:0 or use range.next${advice}${hint(value)}`;
  }
  let data: string;
  if (value.children === undefined) data = dataOf(value, source, describe);
  else {
    const items = [...value.children];
    if (kind === "object") items.sort(([a], [b]) => compare(a, b));
    const body = items
      .slice(offset, offset + limit)
      .map(([key, node]) => {
        const content = dataOf(node, source, describe);
        return kind === "object" ? JSON.stringify(key) + ":" + content : content;
      })
      .join(",");
    data = kind === "object" ? "{" + body + "}" : "[" + body + "]";
  }
  if (bytes(data) > 32768) return "selection_too_large";
  return { path, kind, describe, data, range: range(offset, limit, total) };
}
