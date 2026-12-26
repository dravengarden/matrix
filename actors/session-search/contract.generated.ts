// Generated from contract.tsp. Do not edit.
export class Refusal {
  readonly refused: true = true;
}
const refusal = new Refusal();
function record(raw: unknown): raw is Readonly<Record<string, unknown>> {
  return typeof raw === "object" && raw !== null && !Array.isArray(raw)
    && (Object.getPrototypeOf(raw) === Object.prototype || Object.getPrototypeOf(raw) === null);
}

function array(raw: unknown): raw is readonly unknown[] { return Array.isArray(raw); }

declare const brand: unique symbol;

export type T_Answer = T_SearchAnswer | T_ListAnswer | T_Problem;

export function decodeAnswer(raw: unknown): T_Answer | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "search": return decodeSearchAnswer(raw);
    case "list": return decodeListAnswer(raw);
    case "error": return decodeProblem(raw);
    default: return refusal;
  }
}

export type T_Body = string & { readonly [brand]: "SessionSearch.Body" };

export function isBody(raw: unknown): raw is T_Body {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 1048576;
}
export function makeBody(raw: unknown): T_Body | Refusal {
  return isBody(raw) ? raw : refusal;
}

export function decodeBody(raw: unknown): T_Body | Refusal {
  return makeBody(raw);
}

export type T_Command = { readonly nowMs: T_Time; readonly facts: T_Facts };

export function decodeCommand(raw: unknown): T_Command | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["nowMs", "facts"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "nowMs")) return refusal;
  const v_nowMs = decodeTime(raw["nowMs"]);
  if (v_nowMs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "facts")) return refusal;
  const v_facts = decodeFacts(raw["facts"]);
  if (v_facts instanceof Refusal) return refusal;
  return { nowMs: v_nowMs, facts: v_facts };
}

export type T_Context = { readonly used: T_Time; readonly size: T_Time; readonly stale_after_compaction?: T_Flag };

export function decodeContext(raw: unknown): T_Context | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["used", "size", "stale_after_compaction"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "used")) return refusal;
  const v_used = decodeTime(raw["used"]);
  if (v_used instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "size")) return refusal;
  const v_size = decodeTime(raw["size"]);
  if (v_size instanceof Refusal) return refusal;
  const v_stale_after_compaction = Object.hasOwn(raw, "stale_after_compaction") ? decodeFlag(raw["stale_after_compaction"]) : undefined;
  if (v_stale_after_compaction instanceof Refusal) return refusal;
  return { used: v_used, size: v_size, ...(v_stale_after_compaction === undefined ? {} : { stale_after_compaction: v_stale_after_compaction }) };
}

export type T_Contract = { readonly command: T_Command };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["command"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "command")) return refusal;
  const v_command = decodeCommand(raw["command"]);
  if (v_command instanceof Refusal) return refusal;
  return { command: v_command };
}

export type T_Entries = readonly T_Entry[];

export function decodeEntries(raw: unknown): T_Entries | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Entry>();
  for (const item of raw) {
    const value = decodeEntry(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Entry = { readonly seq: T_Time; readonly revision: T_Label; readonly strings: T_Leaves };

export function decodeEntry(raw: unknown): T_Entry | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["seq", "revision", "strings"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "seq")) return refusal;
  const v_seq = decodeTime(raw["seq"]);
  if (v_seq instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "revision")) return refusal;
  const v_revision = decodeLabel(raw["revision"]);
  if (v_revision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "strings")) return refusal;
  const v_strings = decodeLeaves(raw["strings"]);
  if (v_strings instanceof Refusal) return refusal;
  return { seq: v_seq, revision: v_revision, strings: v_strings };
}

export type T_ErrorTag = "error";

export function decodeErrorTag(raw: unknown): T_ErrorTag | Refusal {
  return raw === "error" ? raw : refusal;
}

export type T_Execution = { readonly machine: T_Label; readonly workspace: T_Label; readonly cwd: T_Label };

export function decodeExecution(raw: unknown): T_Execution | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["machine", "workspace", "cwd"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "machine")) return refusal;
  const v_machine = decodeLabel(raw["machine"]);
  if (v_machine instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "workspace")) return refusal;
  const v_workspace = decodeLabel(raw["workspace"]);
  if (v_workspace instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cwd")) return refusal;
  const v_cwd = decodeLabel(raw["cwd"]);
  if (v_cwd instanceof Refusal) return refusal;
  return { machine: v_machine, workspace: v_workspace, cwd: v_cwd };
}

export type T_Fact = T_Search | T_Listing;

export function decodeFact(raw: unknown): T_Fact | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "search": return decodeSearch(raw);
    case "list": return decodeListing(raw);
    default: return refusal;
  }
}

export type T_Facts = readonly T_Fact[];

export function decodeFacts(raw: unknown): T_Facts | Refusal {
  if (!array(raw) || raw.length > 1) return refusal;
  const values = new Array<T_Fact>();
  for (const item of raw) {
    const value = decodeFact(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_Found = { readonly matches: T_Hits; readonly scanned: T_Time; readonly next_before: T_Position; readonly reached_start: T_Flag; readonly source: T_Source };

export function decodeFound(raw: unknown): T_Found | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["matches", "scanned", "next_before", "reached_start", "source"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "matches")) return refusal;
  const v_matches = decodeHits(raw["matches"]);
  if (v_matches instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "scanned")) return refusal;
  const v_scanned = decodeTime(raw["scanned"]);
  if (v_scanned instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "next_before")) return refusal;
  const v_next_before = decodePosition(raw["next_before"]);
  if (v_next_before instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "reached_start")) return refusal;
  const v_reached_start = decodeFlag(raw["reached_start"]);
  if (v_reached_start instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "source")) return refusal;
  const v_source = decodeSource(raw["source"]);
  if (v_source instanceof Refusal) return refusal;
  return { matches: v_matches, scanned: v_scanned, next_before: v_next_before, reached_start: v_reached_start, source: v_source };
}

export type T_Hit = { readonly seq: T_Time; readonly path: T_Body; readonly text: T_Label; readonly offset: T_Time; readonly revision: T_Label };

export function decodeHit(raw: unknown): T_Hit | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["seq", "path", "text", "offset", "revision"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "seq")) return refusal;
  const v_seq = decodeTime(raw["seq"]);
  if (v_seq instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "path")) return refusal;
  const v_path = decodeBody(raw["path"]);
  if (v_path instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "text")) return refusal;
  const v_text = decodeLabel(raw["text"]);
  if (v_text instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "offset")) return refusal;
  const v_offset = decodeTime(raw["offset"]);
  if (v_offset instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "revision")) return refusal;
  const v_revision = decodeLabel(raw["revision"]);
  if (v_revision instanceof Refusal) return refusal;
  return { seq: v_seq, path: v_path, text: v_text, offset: v_offset, revision: v_revision };
}

export type T_Hits = readonly T_Hit[];

export function decodeHits(raw: unknown): T_Hits | Refusal {
  if (!array(raw) || raw.length > 64) return refusal;
  const values = new Array<T_Hit>();
  for (const item of raw) {
    const value = decodeHit(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Label = string & { readonly [brand]: "SessionSearch.Label" };

export function isLabel(raw: unknown): raw is T_Label {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 65536;
}
export function makeLabel(raw: unknown): T_Label | Refusal {
  return isLabel(raw) ? raw : refusal;
}

export function decodeLabel(raw: unknown): T_Label | Refusal {
  return makeLabel(raw);
}

export type T_Leaf = { readonly parts: T_Parts; readonly text: T_Body };

export function decodeLeaf(raw: unknown): T_Leaf | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["parts", "text"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "parts")) return refusal;
  const v_parts = decodeParts(raw["parts"]);
  if (v_parts instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "text")) return refusal;
  const v_text = decodeBody(raw["text"]);
  if (v_text instanceof Refusal) return refusal;
  return { parts: v_parts, text: v_text };
}

export type T_Leaves = readonly T_Leaf[];

export function decodeLeaves(raw: unknown): T_Leaves | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Leaf>();
  for (const item of raw) {
    const value = decodeLeaf(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_ListAnswer = { readonly tag: T_ListTag; readonly value: T_Listed };

export function decodeListAnswer(raw: unknown): T_ListAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeListTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeListed(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_ListArgs = { readonly status?: T_TextArg; readonly limit?: T_NumberArg; readonly after?: T_TextArg; readonly query?: T_TextArg; readonly provider?: T_TextArg; readonly machine?: T_TextArg; readonly workspace?: T_TextArg };

export function decodeListArgs(raw: unknown): T_ListArgs | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["status", "limit", "after", "query", "provider", "machine", "workspace"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  const v_status = Object.hasOwn(raw, "status") ? decodeTextArg(raw["status"]) : undefined;
  if (v_status instanceof Refusal) return refusal;
  const v_limit = Object.hasOwn(raw, "limit") ? decodeNumberArg(raw["limit"]) : undefined;
  if (v_limit instanceof Refusal) return refusal;
  const v_after = Object.hasOwn(raw, "after") ? decodeTextArg(raw["after"]) : undefined;
  if (v_after instanceof Refusal) return refusal;
  const v_query = Object.hasOwn(raw, "query") ? decodeTextArg(raw["query"]) : undefined;
  if (v_query instanceof Refusal) return refusal;
  const v_provider = Object.hasOwn(raw, "provider") ? decodeTextArg(raw["provider"]) : undefined;
  if (v_provider instanceof Refusal) return refusal;
  const v_machine = Object.hasOwn(raw, "machine") ? decodeTextArg(raw["machine"]) : undefined;
  if (v_machine instanceof Refusal) return refusal;
  const v_workspace = Object.hasOwn(raw, "workspace") ? decodeTextArg(raw["workspace"]) : undefined;
  if (v_workspace instanceof Refusal) return refusal;
  return { ...(v_status === undefined ? {} : { status: v_status }), ...(v_limit === undefined ? {} : { limit: v_limit }), ...(v_after === undefined ? {} : { after: v_after }), ...(v_query === undefined ? {} : { query: v_query }), ...(v_provider === undefined ? {} : { provider: v_provider }), ...(v_machine === undefined ? {} : { machine: v_machine }), ...(v_workspace === undefined ? {} : { workspace: v_workspace }) };
}

export type T_ListTag = "list";

export function decodeListTag(raw: unknown): T_ListTag | Refusal {
  return raw === "list" ? raw : refusal;
}

export type T_Listed = { readonly sessions: T_Sessions; readonly next: T_TextArg };

export function decodeListed(raw: unknown): T_Listed | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["sessions", "next"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "sessions")) return refusal;
  const v_sessions = decodeSessions(raw["sessions"]);
  if (v_sessions instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "next")) return refusal;
  const v_next = decodeTextArg(raw["next"]);
  if (v_next instanceof Refusal) return refusal;
  return { sessions: v_sessions, next: v_next };
}

export type T_Listing = { readonly tag: T_ListTag; readonly args: T_ListArgs; readonly rows: T_Rows };

export function decodeListing(raw: unknown): T_Listing | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "args", "rows"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeListTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "args")) return refusal;
  const v_args = decodeListArgs(raw["args"]);
  if (v_args instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "rows")) return refusal;
  const v_rows = decodeRows(raw["rows"]);
  if (v_rows instanceof Refusal) return refusal;
  return { tag: v_tag, args: v_args, rows: v_rows };
}

export type T_MaybeContext = T_Context | null;

export function decodeMaybeContext(raw: unknown): T_MaybeContext | Refusal {
  return raw === null ? null : decodeContext(raw);
}

export type T_MaybeExecution = T_Execution | null;

export function decodeMaybeExecution(raw: unknown): T_MaybeExecution | Refusal {
  return raw === null ? null : decodeExecution(raw);
}

export type T_NumberArg = T_Signed | null;

export function decodeNumberArg(raw: unknown): T_NumberArg | Refusal {
  return raw === null ? null : decodeSigned(raw);
}

export type T_Parts = readonly T_Label[];

export function decodeParts(raw: unknown): T_Parts | Refusal {
  if (!array(raw) || raw.length > 128) return refusal;
  const values = new Array<T_Label>();
  for (const item of raw) {
    const value = decodeLabel(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Position = T_Time | null;

export function decodePosition(raw: unknown): T_Position | Refusal {
  return raw === null ? null : decodeTime(raw);
}

export type T_Problem = { readonly tag: T_ErrorTag; readonly error: T_Label };

export function decodeProblem(raw: unknown): T_Problem | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "error"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeErrorTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "error")) return refusal;
  const v_error = decodeLabel(raw["error"]);
  if (v_error instanceof Refusal) return refusal;
  return { tag: v_tag, error: v_error };
}

export type T_Row = { readonly workspaceId: T_TextArg; readonly workspaceName: T_TextArg; readonly view: T_Session };

export function decodeRow(raw: unknown): T_Row | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["workspaceId", "workspaceName", "view"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "workspaceId")) return refusal;
  const v_workspaceId = decodeTextArg(raw["workspaceId"]);
  if (v_workspaceId instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "workspaceName")) return refusal;
  const v_workspaceName = decodeTextArg(raw["workspaceName"]);
  if (v_workspaceName instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "view")) return refusal;
  const v_view = decodeSession(raw["view"]);
  if (v_view instanceof Refusal) return refusal;
  return { workspaceId: v_workspaceId, workspaceName: v_workspaceName, view: v_view };
}

export type T_Rows = readonly T_Row[];

export function decodeRows(raw: unknown): T_Rows | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Row>();
  for (const item of raw) {
    const value = decodeRow(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Search = { readonly tag: T_SearchTag; readonly args: T_SearchArgs; readonly events: T_Entries; readonly start: T_Flag; readonly source: T_Source };

export function decodeSearch(raw: unknown): T_Search | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "args", "events", "start", "source"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeSearchTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "args")) return refusal;
  const v_args = decodeSearchArgs(raw["args"]);
  if (v_args instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "events")) return refusal;
  const v_events = decodeEntries(raw["events"]);
  if (v_events instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "start")) return refusal;
  const v_start = decodeFlag(raw["start"]);
  if (v_start instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "source")) return refusal;
  const v_source = decodeSource(raw["source"]);
  if (v_source instanceof Refusal) return refusal;
  return { tag: v_tag, args: v_args, events: v_events, start: v_start, source: v_source };
}

export type T_SearchAnswer = { readonly tag: T_SearchTag; readonly value: T_Found };

export function decodeSearchAnswer(raw: unknown): T_SearchAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeSearchTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeFound(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_SearchArgs = { readonly query?: T_TextArg; readonly before?: T_NumberArg; readonly limit?: T_NumberArg; readonly chars?: T_NumberArg };

export function decodeSearchArgs(raw: unknown): T_SearchArgs | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["query", "before", "limit", "chars"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  const v_query = Object.hasOwn(raw, "query") ? decodeTextArg(raw["query"]) : undefined;
  if (v_query instanceof Refusal) return refusal;
  const v_before = Object.hasOwn(raw, "before") ? decodeNumberArg(raw["before"]) : undefined;
  if (v_before instanceof Refusal) return refusal;
  const v_limit = Object.hasOwn(raw, "limit") ? decodeNumberArg(raw["limit"]) : undefined;
  if (v_limit instanceof Refusal) return refusal;
  const v_chars = Object.hasOwn(raw, "chars") ? decodeNumberArg(raw["chars"]) : undefined;
  if (v_chars instanceof Refusal) return refusal;
  return { ...(v_query === undefined ? {} : { query: v_query }), ...(v_before === undefined ? {} : { before: v_before }), ...(v_limit === undefined ? {} : { limit: v_limit }), ...(v_chars === undefined ? {} : { chars: v_chars }) };
}

export type T_SearchTag = "search";

export function decodeSearchTag(raw: unknown): T_SearchTag | Refusal {
  return raw === "search" ? raw : refusal;
}

export type T_Session = { readonly id: T_Label; readonly title: T_Label; readonly provider: T_Label; readonly provider_account_id: T_TextArg; readonly provider_version: T_Label; readonly status: T_Label; readonly machine: T_Label; readonly workspace: T_TextArg; readonly cwd: T_Label; readonly execution: T_MaybeExecution; readonly paused: T_Flag; readonly queued: T_Time; readonly drafts: T_Time; readonly events: T_Time; readonly background_tasks: T_Time; readonly context: T_MaybeContext };

export function decodeSession(raw: unknown): T_Session | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "title", "provider", "provider_account_id", "provider_version", "status", "machine", "workspace", "cwd", "execution", "paused", "queued", "drafts", "events", "background_tasks", "context"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "title")) return refusal;
  const v_title = decodeLabel(raw["title"]);
  if (v_title instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "provider")) return refusal;
  const v_provider = decodeLabel(raw["provider"]);
  if (v_provider instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "provider_account_id")) return refusal;
  const v_provider_account_id = decodeTextArg(raw["provider_account_id"]);
  if (v_provider_account_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "provider_version")) return refusal;
  const v_provider_version = decodeLabel(raw["provider_version"]);
  if (v_provider_version instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "status")) return refusal;
  const v_status = decodeLabel(raw["status"]);
  if (v_status instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "machine")) return refusal;
  const v_machine = decodeLabel(raw["machine"]);
  if (v_machine instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "workspace")) return refusal;
  const v_workspace = decodeTextArg(raw["workspace"]);
  if (v_workspace instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cwd")) return refusal;
  const v_cwd = decodeLabel(raw["cwd"]);
  if (v_cwd instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "execution")) return refusal;
  const v_execution = decodeMaybeExecution(raw["execution"]);
  if (v_execution instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "paused")) return refusal;
  const v_paused = decodeFlag(raw["paused"]);
  if (v_paused instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "queued")) return refusal;
  const v_queued = decodeTime(raw["queued"]);
  if (v_queued instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "drafts")) return refusal;
  const v_drafts = decodeTime(raw["drafts"]);
  if (v_drafts instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "events")) return refusal;
  const v_events = decodeTime(raw["events"]);
  if (v_events instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "background_tasks")) return refusal;
  const v_background_tasks = decodeTime(raw["background_tasks"]);
  if (v_background_tasks instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "context")) return refusal;
  const v_context = decodeMaybeContext(raw["context"]);
  if (v_context instanceof Refusal) return refusal;
  return { id: v_id, title: v_title, provider: v_provider, provider_account_id: v_provider_account_id, provider_version: v_provider_version, status: v_status, machine: v_machine, workspace: v_workspace, cwd: v_cwd, execution: v_execution, paused: v_paused, queued: v_queued, drafts: v_drafts, events: v_events, background_tasks: v_background_tasks, context: v_context };
}

export type T_Sessions = readonly T_Session[];

export function decodeSessions(raw: unknown): T_Sessions | Refusal {
  if (!array(raw) || raw.length > 200) return refusal;
  const values = new Array<T_Session>();
  for (const item of raw) {
    const value = decodeSession(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Signed = number & { readonly [brand]: "SessionSearch.Signed" };

export function isSigned(raw: unknown): raw is T_Signed {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= -9007199254740991 && raw <= 9007199254740991;
}
export function makeSigned(raw: unknown): T_Signed | Refusal {
  return isSigned(raw) ? raw : refusal;
}

export function decodeSigned(raw: unknown): T_Signed | Refusal {
  return makeSigned(raw);
}

export type T_Source = "durable" | "memory";

export function decodeSource(raw: unknown): T_Source | Refusal {
  return raw === "durable" || raw === "memory" ? raw : refusal;
}

export type T_TextArg = T_Label | null;

export function decodeTextArg(raw: unknown): T_TextArg | Refusal {
  return raw === null ? null : decodeLabel(raw);
}

export type T_Time = number & { readonly [brand]: "SessionSearch.Time" };

export function isTime(raw: unknown): raw is T_Time {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeTime(raw: unknown): T_Time | Refusal {
  return isTime(raw) ? raw : refusal;
}

export function decodeTime(raw: unknown): T_Time | Refusal {
  return makeTime(raw);
}
