import { record } from "../crates/service/contract.generated.ts";
import type { Envelope, Json } from "./wire.ts";

export interface PageRequest {
  session: string;
  source: string;
  root: number | undefined;
  previous: boolean;
  before: number;
  after: number;
  limit: number;
}
export function pageRequest(path: string, query: URLSearchParams): PageRequest | undefined {
  const match = /^\/api\/sessions\/(n-[^/]+)(?:\/lineage\/(n-[^/]+))?\/question-pages(?:\/(\d{1,15}))?$/.exec(path);
  const history = /^\/api\/history\/(n-[^/]+)$/.exec(path);
  const previous = history !== null && query.get("question_page") === "true";
  const session = previous ? history?.[1] : match?.[1];
  if ((session == null || session === "")) return;
  const source = match?.[2] ?? session;
  const root = match?.[3] === undefined ? undefined : Number(match[3]);
  const allowed = previous ? ["question_page", "before_seq", "v"]
    : root === undefined ? ["limit", "before"] : source === session ? ["v"] : ["after_seq"];
  for (const [key, value] of query) {
    if (!allowed.includes(key) || query.getAll(key).length !== 1) return;
    if (key !== "v" && key !== "question_page" && !/^\d{1,15}$/.test(value)) return;
  }
  const limit = Number(query.get("limit") ?? 64);
  if (limit < 1 || limit > 128 || (previous && !query.has("before_seq"))) return;
  return { session, source, previous, root, limit, before: Number(query.get(previous ? "before_seq" : "before") ?? Infinity),
    after: Number(query.get("after_seq") ?? 0) };
}

function title(text: string, ordinal: number): string {
  const chars = Array.from(text.replace(/\s+/g, " ").replace(/^[#>*+.\d` -]+|[#>*+.\d` -]+$/g, ""));
  if (chars.length === 0) return "Page " + String(ordinal);
  return chars.length > 72 ? chars.slice(0, 72).join("").trimEnd() + "…" : chars.join("");
}

interface Window {
  rows: Envelope[];
  from: number;
  reached: boolean;
}

// Scan backwards to the most recent clear, starting strictly inside the
// lineage edge. Never retain a whole conversation to build its directory.
export async function questionPages(
  request: PageRequest,
  end: number | undefined,
  read: (before?: number) => Promise<Window>,
  signal: AbortSignal,
): Promise<Json | undefined> {
  const { root, previous, before, after, limit } = request;
  const summaries: { id: number; text: string }[] = [];
  const chunks: Envelope[][] = [];
  let cursor = end;
  let nextPrompt: string | undefined;
  let included = false;
  let size = 0;
  for (let n = 0; ; n++) {
    signal.throwIfAborted();
    if (n >= 512) throw new Error("Question index exceeds the read limit");
    const page = await read(cursor);
    if (!page.reached && page.from >= (cursor ?? Infinity)) throw new Error("History did not advance");
    const rows: Envelope[] = [];
    for (const row of page.rows.toReversed()) {
      const update = row.kind === "update" ? row.update : undefined;
      const prompt = update?.["sessionUpdate"] === "user_message_chunk" ? row.cmid : undefined;
      if (prompt !== undefined && update != null) {
        const content = update["content"];
        const text = record(content) && typeof content["text"] === "string" ? content["text"] : "";
        if (nextPrompt === prompt && included) summaries.pop();
        included = !/<system-reminder/i.test(text) && !/^\/(compact|compress)$/.test(text.trim());
        if (included)
          summaries.push({ id: row.seq, text: text.slice(0, 512) });
      }
      nextPrompt = prompt;
      if (root !== undefined || previous) {
        if (row.seq >= before || row.seq < (root ?? 0)) continue;
        if (previous && summaries.some((s) => s.id < before && s.id > row.seq)) continue;
        // Only the first turn end after the requested root belongs to
        // this page. Walking backwards, drop every later turn as we go.
        if (row.kind === "turn_end") {
          rows.length = 0;
          chunks.length = 0;
          size = 0;
        }
        if (++size <= 16384) rows.push(row);
      }
    }
    if (rows.length > 0) chunks.push(rows.reverse());
    if (page.reached || (root !== undefined && page.from < root) ||
        (previous && summaries.filter((s) => s.id < before).length >= 2)) break;
    cursor = page.from;
  }
  const earlier = summaries.reverse().filter((s) => s.id < before);
  if (root === undefined && !previous) {
    const start = Math.max(0, earlier.length - limit);
    const pages = earlier.slice(start).map(({ id, text }, i) => ({
      id, title: title(text, start + i + 1), ordinal: start + i + 1,
    }));
    return { total: summaries.length, exact: true, pages, next_before_seq: (start !== 0 && !Number.isNaN(start)) ? pages[0]?.id : null };
  }
  const id = root ?? earlier.at(-1)?.id;
  if (root !== undefined && !earlier.some((s) => s.id === root)) return;
  if (size > 16384) throw new Error("Question exceeds the read limit");
  const next = earlier.find((s) => s.id > (id ?? Infinity))?.id ?? before;
  const events: Envelope[] = [];
  for (const row of chunks.reverse().flat()) {
    if (id === undefined || row.seq < id || row.seq >= next) continue;
    if (row.seq > after) events.push(row);
    if (row.kind === "turn_end") break;
  }
  return previous
    ? { events, reached_start: earlier.length <= 1, next_before_seq: earlier.length > 1 ? id : null }
    : { events, next_after_seq: null };
}
