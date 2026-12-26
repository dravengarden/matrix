import {
  decodeAnswer,
  Refusal,
  type T_Answer,
  type T_Command,
  type T_Entry,
  type T_Listing,
  type T_Search,
} from "./contract.generated.ts";

function problem(error: string): T_Answer | Refusal {
  return decodeAnswer({ tag: "error", error });
}

function bytes(value: string): number {
  return new TextEncoder().encode(value).length;
}

function invalidLimit(n: number, max: number): string | undefined {
  if (n < 0 || n > max) return `invalid_argument: limit must be an integer 0..=${max}`;
  if (n === 0) return `invalid_argument: limit must be 1..=${max}`;
  return undefined;
}

// Rust compares UTF-8 strings in scalar order. JS compares UTF-16 units.
function compare(left: string, right: string): number {
  const rest = right[Symbol.iterator]();
  for (const a of left) {
    const b = rest.next();
    if (b.done === true) return 1;
    if (a !== b.value) return (a.codePointAt(0) ?? 0) - (b.value.codePointAt(0) ?? 0);
  }
  return rest.next().done === true ? 0 : -1;
}

function badId(value: string | null | undefined): boolean {
  return value !== undefined && (value === null || !/^[a-zA-Z0-9._-]{1,128}$/.test(value));
}

function listing({ args, rows }: T_Listing): T_Answer | Refusal {
  const { query, provider, machine, workspace, status, after } = args;
  if (
    query !== undefined &&
    (query === null ||
      /^\p{White_Space}*$/u.test(query) ||
      bytes(query) > 256 ||
      query.includes("\0"))
  )
    return problem("invalid_argument: query must be non-empty text up to 256 bytes");
  for (const key of ["provider", "machine", "workspace"] as const) {
    if (badId(args[key])) return problem(`invalid_argument: ${key} must be an id string`);
  }
  if (status !== undefined && status !== null && bytes(status) > 32)
    return problem("invalid_argument: status must be a string of at most 32 bytes");
  const limit = args.limit ?? 50;
  const error = invalidLimit(limit, 200);
  if (error !== undefined) return problem(error);
  if (badId(after)) return problem("invalid_argument: after must be an id string");
  const term = query?.toLowerCase();
  const sorted = rows
    .filter(({ workspaceId, workspaceName, view: s }) => {
      if (after !== undefined && after !== null && compare(s.id, after) <= 0) return false;
      if (provider !== undefined && provider !== s.provider) return false;
      if (machine !== undefined && machine !== s.machine) return false;
      if (workspace !== undefined && workspace !== workspaceId && workspace !== workspaceName)
        return false;
      if (status !== undefined && status !== null && s.status !== status) return false;
      return (
        term === undefined ||
        [s.id, s.title, s.cwd, s.provider, s.machine, workspaceName, workspaceId].some(
          (field) => field !== null && field.toLowerCase().includes(term),
        )
      );
    })
    .sort((a, b) => compare(a.view.id, b.view.id));
  const sessions = sorted.slice(0, limit).map((row) => row.view);
  return decodeAnswer({
    tag: "list",
    value: { sessions, next: sorted.length > limit ? sessions.at(-1)?.id : null },
  });
}

// For non-ASCII needles Rust lowercases individual scalars, not the whole
// string. An expanding fold still refers to one original source position.
function locate(query: string): (text: string) => number | undefined {
  const exact = /\p{Uppercase}/u.test(query);
  const ascii = bytes(query) === query.length;
  if (exact || ascii) {
    return (text) => {
      const haystack = exact ? text : text.replace(/[A-Z]/g, (c) => c.toLowerCase());
      const at = haystack.indexOf(query);
      return at < 0 ? undefined : Array.from(text.slice(0, at)).length;
    };
  }
  const needle = Array.from(query, (c) => c.toLowerCase()).join("");
  return (text) => {
    const folds = Array.from(text, (c) => c.toLowerCase());
    const at = folds.join("").indexOf(needle);
    if (at < 0) return undefined;
    let end = 0;
    return folds.findIndex((fold) => {
      end += fold.length;
      return end > at;
    });
  };
}

interface Match {
  readonly seq: number;
  readonly revision: string;
  readonly path: string;
  readonly text: string;
  readonly offset: number;
}

function hit(
  event: T_Entry,
  find: (s: string) => number | undefined,
  context: number,
  chars: number,
): Match | undefined {
  for (const leaf of event.strings) {
    const found = find(leaf.text);
    if (found === undefined) continue;
    const offset = Math.max(0, found - context);
    const path = leaf.parts
      .map((p) => "/" + p.replaceAll("~", "~0").replaceAll("/", "~1"))
      .join("");
    return {
      seq: event.seq,
      path,
      text: Array.from(leaf.text)
        .slice(offset, offset + chars)
        .join(""),
      offset,
      revision: event.revision,
    };
  }
  return undefined;
}

function search({ args, events, start, source }: T_Search): T_Answer | Refusal {
  const { query, before } = args;
  if (
    query === undefined ||
    query === null ||
    query === "" ||
    bytes(query) > 256 ||
    query.includes("\0")
  )
    return problem("invalid_argument: query must be non-empty text up to 256 bytes without NUL");
  if ((before ?? 0) < 0)
    return problem("invalid_argument: before must be an integer 0..=9223372036854775807");
  const limit = args.limit ?? 20;
  const error = invalidLimit(limit, 64);
  if (error !== undefined) return problem(error);
  const chars = Math.min(args.chars ?? 200, 1000);
  if (chars < 1) return problem("invalid_argument: chars must be an integer 1..=1000");
  const length = Array.from(query).length;
  if (chars < length)
    return problem(
      "invalid_argument: chars must be at least the query length (Unicode characters; max 1000)",
    );
  const context = Math.min(40, Math.floor((chars - length) / 2));
  const find = locate(query);
  const matches = new Array<Match>();
  let scanned = 0;
  let cursor: number | null = before ?? null;
  for (const event of events) {
    if (cursor !== null && event.seq >= cursor) return new Refusal();
    cursor = event.seq;
    scanned++;
    const result = hit(event, find, context, chars);
    if (result !== undefined) matches.push(result);
    if (matches.length === limit) break;
  }
  const more = scanned < events.length || (events.length > 0 && !start);
  return decodeAnswer({
    tag: "search",
    value: {
      matches,
      scanned,
      next_before: more ? cursor : null,
      reached_start: start && !more,
      source,
    },
  });
}

export function view(command: T_Command): T_Answer | Refusal {
  const [input] = command.facts;
  if (input === undefined) return new Refusal();
  switch (input.tag) {
    case "list":
      return listing(input);
    case "search":
      return search(input);
  }
}
