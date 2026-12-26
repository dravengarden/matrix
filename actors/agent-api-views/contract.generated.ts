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

export type T_Body = string & { readonly [brand]: "AgentViews.Body" };

export function isBody(raw: unknown): raw is T_Body {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 65536;
}
export function makeBody(raw: unknown): T_Body | Refusal {
  return isBody(raw) ? raw : refusal;
}

export function decodeBody(raw: unknown): T_Body | Refusal {
  return makeBody(raw);
}

export type T_Catalog = readonly T_Kind[];

export function decodeCatalog(raw: unknown): T_Catalog | Refusal {
  if (!array(raw) || raw.length > 64) return refusal;
  const values = new Array<T_Kind>();
  for (const item of raw) {
    const value = decodeKind(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Command = T_Plan | T_Transcript | T_Help | T_Problem;

export function decodeCommand(raw: unknown): T_Command | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "plan": return decodePlan(raw);
    case "events": return decodeTranscript(raw);
    case "help": return decodeHelp(raw);
    case "problem": return decodeProblem(raw);
    default: return refusal;
  }
}

export type T_Contract = { readonly state: T_State; readonly command: T_Command };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["state", "command"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeState(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "command")) return refusal;
  const v_command = decodeCommand(raw["command"]);
  if (v_command instanceof Refusal) return refusal;
  return { state: v_state, command: v_command };
}

export type T_Cost = { readonly kinds: T_Names; readonly bytes: T_Nat; readonly nodes: T_Nat; readonly rows: T_Nat; readonly cards: T_Nat; readonly expanded: T_Nat; readonly heavy: T_Nat; readonly page: T_Flag };

export function decodeCost(raw: unknown): T_Cost | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["kinds", "bytes", "nodes", "rows", "cards", "expanded", "heavy", "page"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "kinds")) return refusal;
  const v_kinds = decodeNames(raw["kinds"]);
  if (v_kinds instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "bytes")) return refusal;
  const v_bytes = decodeNat(raw["bytes"]);
  if (v_bytes instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "nodes")) return refusal;
  const v_nodes = decodeNat(raw["nodes"]);
  if (v_nodes instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "rows")) return refusal;
  const v_rows = decodeNat(raw["rows"]);
  if (v_rows instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cards")) return refusal;
  const v_cards = decodeNat(raw["cards"]);
  if (v_cards instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "expanded")) return refusal;
  const v_expanded = decodeNat(raw["expanded"]);
  if (v_expanded instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "heavy")) return refusal;
  const v_heavy = decodeNat(raw["heavy"]);
  if (v_heavy instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "page")) return refusal;
  const v_page = decodeFlag(raw["page"]);
  if (v_page instanceof Refusal) return refusal;
  return { kinds: v_kinds, bytes: v_bytes, nodes: v_nodes, rows: v_rows, cards: v_cards, expanded: v_expanded, heavy: v_heavy, page: v_page };
}

export type T_Count = { readonly name: T_Key; readonly count: T_Nat };

export function decodeCount(raw: unknown): T_Count | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["name", "count"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "name")) return refusal;
  const v_name = decodeKey(raw["name"]);
  if (v_name instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "count")) return refusal;
  const v_count = decodeNat(raw["count"]);
  if (v_count instanceof Refusal) return refusal;
  return { name: v_name, count: v_count };
}

export type T_Counts = readonly T_Count[];

export function decodeCounts(raw: unknown): T_Counts | Refusal {
  if (!array(raw) || raw.length > 64) return refusal;
  const values = new Array<T_Count>();
  for (const item of raw) {
    const value = decodeCount(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Cursor = { readonly after?: T_Nat; readonly before?: T_Nat };

export function decodeCursor(raw: unknown): T_Cursor | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["after", "before"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  const v_after = Object.hasOwn(raw, "after") ? decodeNat(raw["after"]) : undefined;
  if (v_after instanceof Refusal) return refusal;
  const v_before = Object.hasOwn(raw, "before") ? decodeNat(raw["before"]) : undefined;
  if (v_before instanceof Refusal) return refusal;
  return { ...(v_after === undefined ? {} : { after: v_after }), ...(v_before === undefined ? {} : { before: v_before }) };
}

export type T_Diagnostic = { readonly code: T_Key; readonly message: T_Body };

export function decodeDiagnostic(raw: unknown): T_Diagnostic | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["code", "message"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "code")) return refusal;
  const v_code = decodeKey(raw["code"]);
  if (v_code instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "message")) return refusal;
  const v_message = decodeBody(raw["message"]);
  if (v_message instanceof Refusal) return refusal;
  return { code: v_code, message: v_message };
}

export type T_Entries = readonly T_Entry[];

export function decodeEntries(raw: unknown): T_Entries | Refusal {
  if (!array(raw) || raw.length > 256) return refusal;
  const values = new Array<T_Entry>();
  for (const item of raw) {
    const value = decodeEntry(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Entry = { readonly status?: T_Key; readonly content?: T_Body };

export function decodeEntry(raw: unknown): T_Entry | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["status", "content"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  const v_status = Object.hasOwn(raw, "status") ? decodeKey(raw["status"]) : undefined;
  if (v_status instanceof Refusal) return refusal;
  const v_content = Object.hasOwn(raw, "content") ? decodeBody(raw["content"]) : undefined;
  if (v_content instanceof Refusal) return refusal;
  return { ...(v_status === undefined ? {} : { status: v_status }), ...(v_content === undefined ? {} : { content: v_content }) };
}

export type T_Event = { readonly seq: T_Nat; readonly kind: T_Key; readonly text?: T_Body; readonly tool?: T_Tool; readonly entries?: T_Entries; readonly block?: T_Key; readonly detail?: T_Body };

export function decodeEvent(raw: unknown): T_Event | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["seq", "kind", "text", "tool", "entries", "block", "detail"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "seq")) return refusal;
  const v_seq = decodeNat(raw["seq"]);
  if (v_seq instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "kind")) return refusal;
  const v_kind = decodeKey(raw["kind"]);
  if (v_kind instanceof Refusal) return refusal;
  const v_text = Object.hasOwn(raw, "text") ? decodeBody(raw["text"]) : undefined;
  if (v_text instanceof Refusal) return refusal;
  const v_tool = Object.hasOwn(raw, "tool") ? decodeTool(raw["tool"]) : undefined;
  if (v_tool instanceof Refusal) return refusal;
  const v_entries = Object.hasOwn(raw, "entries") ? decodeEntries(raw["entries"]) : undefined;
  if (v_entries instanceof Refusal) return refusal;
  const v_block = Object.hasOwn(raw, "block") ? decodeKey(raw["block"]) : undefined;
  if (v_block instanceof Refusal) return refusal;
  const v_detail = Object.hasOwn(raw, "detail") ? decodeBody(raw["detail"]) : undefined;
  if (v_detail instanceof Refusal) return refusal;
  return { seq: v_seq, kind: v_kind, ...(v_text === undefined ? {} : { text: v_text }), ...(v_tool === undefined ? {} : { tool: v_tool }), ...(v_entries === undefined ? {} : { entries: v_entries }), ...(v_block === undefined ? {} : { block: v_block }), ...(v_detail === undefined ? {} : { detail: v_detail }) };
}

export type T_Events = readonly T_Event[];

export function decodeEvents(raw: unknown): T_Events | Refusal {
  if (!array(raw) || raw.length > 2000) return refusal;
  const values = new Array<T_Event>();
  for (const item of raw) {
    const value = decodeEvent(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_EventsTag = "events";

export function decodeEventsTag(raw: unknown): T_EventsTag | Refusal {
  return raw === "events" ? raw : refusal;
}

export type T_Field = { readonly name: T_Key; readonly type: T_Key; readonly activation?: T_Key };

export function decodeField(raw: unknown): T_Field | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["name", "type", "activation"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "name")) return refusal;
  const v_name = decodeKey(raw["name"]);
  if (v_name instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "type")) return refusal;
  const v_type = decodeKey(raw["type"]);
  if (v_type instanceof Refusal) return refusal;
  const v_activation = Object.hasOwn(raw, "activation") ? decodeKey(raw["activation"]) : undefined;
  if (v_activation instanceof Refusal) return refusal;
  return { name: v_name, type: v_type, ...(v_activation === undefined ? {} : { activation: v_activation }) };
}

export type T_Fields = readonly T_Field[];

export function decodeFields(raw: unknown): T_Fields | Refusal {
  if (!array(raw) || raw.length > 256) return refusal;
  const values = new Array<T_Field>();
  for (const item of raw) {
    const value = decodeField(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Filters = readonly T_Predicate[];

export function decodeFilters(raw: unknown): T_Filters | Refusal {
  if (!array(raw) || raw.length > 8) return refusal;
  const values = new Array<T_Predicate>();
  for (const item of raw) {
    const value = decodePredicate(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_Help = { readonly tag: T_HelpTag; readonly nowMs: T_Nat; readonly reads: T_Operations; readonly actions: T_Operations };

export function decodeHelp(raw: unknown): T_Help | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "nowMs", "reads", "actions"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeHelpTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "nowMs")) return refusal;
  const v_nowMs = decodeNat(raw["nowMs"]);
  if (v_nowMs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "reads")) return refusal;
  const v_reads = decodeOperations(raw["reads"]);
  if (v_reads instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "actions")) return refusal;
  const v_actions = decodeOperations(raw["actions"]);
  if (v_actions instanceof Refusal) return refusal;
  return { tag: v_tag, nowMs: v_nowMs, reads: v_reads, actions: v_actions };
}

export type T_HelpTag = "help";

export function decodeHelpTag(raw: unknown): T_HelpTag | Refusal {
  return raw === "help" ? raw : refusal;
}

export type T_Item = { readonly seq: T_Nat; readonly to: T_Nat; readonly kind: T_Key; readonly text?: T_Body; readonly tool?: T_Tool; readonly truncated?: T_Flag };

export function decodeItem(raw: unknown): T_Item | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["seq", "to", "kind", "text", "tool", "truncated"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "seq")) return refusal;
  const v_seq = decodeNat(raw["seq"]);
  if (v_seq instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "to")) return refusal;
  const v_to = decodeNat(raw["to"]);
  if (v_to instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "kind")) return refusal;
  const v_kind = decodeKey(raw["kind"]);
  if (v_kind instanceof Refusal) return refusal;
  const v_text = Object.hasOwn(raw, "text") ? decodeBody(raw["text"]) : undefined;
  if (v_text instanceof Refusal) return refusal;
  const v_tool = Object.hasOwn(raw, "tool") ? decodeTool(raw["tool"]) : undefined;
  if (v_tool instanceof Refusal) return refusal;
  const v_truncated = Object.hasOwn(raw, "truncated") ? decodeFlag(raw["truncated"]) : undefined;
  if (v_truncated instanceof Refusal) return refusal;
  return { seq: v_seq, to: v_to, kind: v_kind, ...(v_text === undefined ? {} : { text: v_text }), ...(v_tool === undefined ? {} : { tool: v_tool }), ...(v_truncated === undefined ? {} : { truncated: v_truncated }) };
}

export type T_Items = readonly T_Item[];

export function decodeItems(raw: unknown): T_Items | Refusal {
  if (!array(raw) || raw.length > 100) return refusal;
  const values = new Array<T_Item>();
  for (const item of raw) {
    const value = decodeItem(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Key = string & { readonly [brand]: "AgentViews.Key" };

export function isKey(raw: unknown): raw is T_Key {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 320;
}
export function makeKey(raw: unknown): T_Key | Refusal {
  return isKey(raw) ? raw : refusal;
}

export function decodeKey(raw: unknown): T_Key | Refusal {
  return makeKey(raw);
}

export type T_Kind = { readonly name: T_Key; readonly facts: T_Fields; readonly facets: T_Names; readonly links: T_Links; readonly sections: T_Fields };

export function decodeKind(raw: unknown): T_Kind | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["name", "facts", "facets", "links", "sections"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "name")) return refusal;
  const v_name = decodeKey(raw["name"]);
  if (v_name instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "facts")) return refusal;
  const v_facts = decodeFields(raw["facts"]);
  if (v_facts instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "facets")) return refusal;
  const v_facets = decodeNames(raw["facets"]);
  if (v_facets instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "links")) return refusal;
  const v_links = decodeLinks(raw["links"]);
  if (v_links instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "sections")) return refusal;
  const v_sections = decodeFields(raw["sections"]);
  if (v_sections instanceof Refusal) return refusal;
  return { name: v_name, facts: v_facts, facets: v_facets, links: v_links, sections: v_sections };
}

export type T_Link = { readonly name: T_Key; readonly take: T_Nat; readonly select?: T_Names };

export function decodeLink(raw: unknown): T_Link | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["name", "take", "select"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "name")) return refusal;
  const v_name = decodeKey(raw["name"]);
  if (v_name instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "take")) return refusal;
  const v_take = decodeNat(raw["take"]);
  if (v_take instanceof Refusal) return refusal;
  const v_select = Object.hasOwn(raw, "select") ? decodeNames(raw["select"]) : undefined;
  if (v_select instanceof Refusal) return refusal;
  return { name: v_name, take: v_take, ...(v_select === undefined ? {} : { select: v_select }) };
}

export type T_Links = readonly T_Link[];

export function decodeLinks(raw: unknown): T_Links | Refusal {
  if (!array(raw) || raw.length > 16) return refusal;
  const values = new Array<T_Link>();
  for (const item of raw) {
    const value = decodeLink(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Names = readonly T_Key[];

export function decodeNames(raw: unknown): T_Names | Refusal {
  if (!array(raw) || raw.length > 64) return refusal;
  const values = new Array<T_Key>();
  for (const item of raw) {
    const value = decodeKey(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Nat = number & { readonly [brand]: "AgentViews.Nat" };

export function isNat(raw: unknown): raw is T_Nat {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeNat(raw: unknown): T_Nat | Refusal {
  return isNat(raw) ? raw : refusal;
}

export function decodeNat(raw: unknown): T_Nat | Refusal {
  return makeNat(raw);
}

export type T_Next = T_Cursor | null;

export function decodeNext(raw: unknown): T_Next | Refusal {
  return raw === null ? null : decodeCursor(raw);
}

export type T_Operations = readonly T_Key[];

export function decodeOperations(raw: unknown): T_Operations | Refusal {
  if (!array(raw) || raw.length > 512) return refusal;
  const values = new Array<T_Key>();
  for (const item of raw) {
    const value = decodeKey(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Page = { readonly total: T_Nat; readonly take: T_Nat; readonly next?: T_Nat; readonly rows: T_Rows; readonly states: T_Counts };

export function decodePage(raw: unknown): T_Page | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["total", "take", "next", "rows", "states"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "total")) return refusal;
  const v_total = decodeNat(raw["total"]);
  if (v_total instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "take")) return refusal;
  const v_take = decodeNat(raw["take"]);
  if (v_take instanceof Refusal) return refusal;
  const v_next = Object.hasOwn(raw, "next") ? decodeNat(raw["next"]) : undefined;
  if (v_next instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "rows")) return refusal;
  const v_rows = decodeRows(raw["rows"]);
  if (v_rows instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "states")) return refusal;
  const v_states = decodeCounts(raw["states"]);
  if (v_states instanceof Refusal) return refusal;
  return { total: v_total, take: v_take, ...(v_next === undefined ? {} : { next: v_next }), rows: v_rows, states: v_states };
}

export type T_Plan = { readonly tag: T_PlanTag; readonly nowMs: T_Nat; readonly catalog: T_Catalog; readonly query: T_Query; readonly rows?: T_Rows; readonly offset?: T_Nat };

export function decodePlan(raw: unknown): T_Plan | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "nowMs", "catalog", "query", "rows", "offset"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodePlanTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "nowMs")) return refusal;
  const v_nowMs = decodeNat(raw["nowMs"]);
  if (v_nowMs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "catalog")) return refusal;
  const v_catalog = decodeCatalog(raw["catalog"]);
  if (v_catalog instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "query")) return refusal;
  const v_query = decodeQuery(raw["query"]);
  if (v_query instanceof Refusal) return refusal;
  const v_rows = Object.hasOwn(raw, "rows") ? decodeRows(raw["rows"]) : undefined;
  if (v_rows instanceof Refusal) return refusal;
  const v_offset = Object.hasOwn(raw, "offset") ? decodeNat(raw["offset"]) : undefined;
  if (v_offset instanceof Refusal) return refusal;
  return { tag: v_tag, nowMs: v_nowMs, catalog: v_catalog, query: v_query, ...(v_rows === undefined ? {} : { rows: v_rows }), ...(v_offset === undefined ? {} : { offset: v_offset }) };
}

export type T_PlanTag = "plan";

export function decodePlanTag(raw: unknown): T_PlanTag | Refusal {
  return raw === "plan" ? raw : refusal;
}

export type T_Predicate = { readonly field: T_Key; readonly values?: T_Names; readonly prefix?: T_Key; readonly not?: T_Key; readonly gte?: T_Key; readonly lte?: T_Key };

export function decodePredicate(raw: unknown): T_Predicate | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["field", "values", "prefix", "not", "gte", "lte"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "field")) return refusal;
  const v_field = decodeKey(raw["field"]);
  if (v_field instanceof Refusal) return refusal;
  const v_values = Object.hasOwn(raw, "values") ? decodeNames(raw["values"]) : undefined;
  if (v_values instanceof Refusal) return refusal;
  const v_prefix = Object.hasOwn(raw, "prefix") ? decodeKey(raw["prefix"]) : undefined;
  if (v_prefix instanceof Refusal) return refusal;
  const v_not = Object.hasOwn(raw, "not") ? decodeKey(raw["not"]) : undefined;
  if (v_not instanceof Refusal) return refusal;
  const v_gte = Object.hasOwn(raw, "gte") ? decodeKey(raw["gte"]) : undefined;
  if (v_gte instanceof Refusal) return refusal;
  const v_lte = Object.hasOwn(raw, "lte") ? decodeKey(raw["lte"]) : undefined;
  if (v_lte instanceof Refusal) return refusal;
  return { field: v_field, ...(v_values === undefined ? {} : { values: v_values }), ...(v_prefix === undefined ? {} : { prefix: v_prefix }), ...(v_not === undefined ? {} : { not: v_not }), ...(v_gte === undefined ? {} : { gte: v_gte }), ...(v_lte === undefined ? {} : { lte: v_lte }) };
}

export type T_Problem = { readonly tag: T_ProblemTag; readonly nowMs: T_Nat; readonly code: T_Key; readonly op?: T_Key; readonly detail?: T_Body; readonly echo?: T_Body; readonly topics?: T_Names };

export function decodeProblem(raw: unknown): T_Problem | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "nowMs", "code", "op", "detail", "echo", "topics"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeProblemTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "nowMs")) return refusal;
  const v_nowMs = decodeNat(raw["nowMs"]);
  if (v_nowMs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "code")) return refusal;
  const v_code = decodeKey(raw["code"]);
  if (v_code instanceof Refusal) return refusal;
  const v_op = Object.hasOwn(raw, "op") ? decodeKey(raw["op"]) : undefined;
  if (v_op instanceof Refusal) return refusal;
  const v_detail = Object.hasOwn(raw, "detail") ? decodeBody(raw["detail"]) : undefined;
  if (v_detail instanceof Refusal) return refusal;
  const v_echo = Object.hasOwn(raw, "echo") ? decodeBody(raw["echo"]) : undefined;
  if (v_echo instanceof Refusal) return refusal;
  const v_topics = Object.hasOwn(raw, "topics") ? decodeNames(raw["topics"]) : undefined;
  if (v_topics instanceof Refusal) return refusal;
  return { tag: v_tag, nowMs: v_nowMs, code: v_code, ...(v_op === undefined ? {} : { op: v_op }), ...(v_detail === undefined ? {} : { detail: v_detail }), ...(v_echo === undefined ? {} : { echo: v_echo }), ...(v_topics === undefined ? {} : { topics: v_topics }) };
}

export type T_ProblemTag = "problem";

export function decodeProblemTag(raw: unknown): T_ProblemTag | Refusal {
  return raw === "problem" ? raw : refusal;
}

export type T_Proposal = { readonly mode: T_Key; readonly kind: T_Key; readonly take: T_Nat; readonly sources: T_Names; readonly cost: T_Cost; readonly direct?: T_Names };

export function decodeProposal(raw: unknown): T_Proposal | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["mode", "kind", "take", "sources", "cost", "direct"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "mode")) return refusal;
  const v_mode = decodeKey(raw["mode"]);
  if (v_mode instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "kind")) return refusal;
  const v_kind = decodeKey(raw["kind"]);
  if (v_kind instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "take")) return refusal;
  const v_take = decodeNat(raw["take"]);
  if (v_take instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "sources")) return refusal;
  const v_sources = decodeNames(raw["sources"]);
  if (v_sources instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cost")) return refusal;
  const v_cost = decodeCost(raw["cost"]);
  if (v_cost instanceof Refusal) return refusal;
  const v_direct = Object.hasOwn(raw, "direct") ? decodeNames(raw["direct"]) : undefined;
  if (v_direct instanceof Refusal) return refusal;
  return { mode: v_mode, kind: v_kind, take: v_take, sources: v_sources, cost: v_cost, ...(v_direct === undefined ? {} : { direct: v_direct }) };
}

export type T_Query = { readonly from?: T_Key; readonly refs?: T_Names; readonly bulk?: T_Flag; readonly diff?: T_Names; readonly kind?: T_Key; readonly describe?: T_Key; readonly source?: T_Key; readonly select?: T_Names; readonly facet?: T_Key; readonly pointer?: T_Key; readonly take?: T_Nat; readonly since?: T_Nat; readonly page?: T_Flag; readonly explain?: T_Flag; readonly expand?: T_Links; readonly filters?: T_Filters; readonly relation?: T_Key; readonly related?: T_Filters };

export function decodeQuery(raw: unknown): T_Query | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["from", "refs", "bulk", "diff", "kind", "describe", "source", "select", "facet", "pointer", "take", "since", "page", "explain", "expand", "filters", "relation", "related"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  const v_from = Object.hasOwn(raw, "from") ? decodeKey(raw["from"]) : undefined;
  if (v_from instanceof Refusal) return refusal;
  const v_refs = Object.hasOwn(raw, "refs") ? decodeNames(raw["refs"]) : undefined;
  if (v_refs instanceof Refusal) return refusal;
  const v_bulk = Object.hasOwn(raw, "bulk") ? decodeFlag(raw["bulk"]) : undefined;
  if (v_bulk instanceof Refusal) return refusal;
  const v_diff = Object.hasOwn(raw, "diff") ? decodeNames(raw["diff"]) : undefined;
  if (v_diff instanceof Refusal) return refusal;
  const v_kind = Object.hasOwn(raw, "kind") ? decodeKey(raw["kind"]) : undefined;
  if (v_kind instanceof Refusal) return refusal;
  const v_describe = Object.hasOwn(raw, "describe") ? decodeKey(raw["describe"]) : undefined;
  if (v_describe instanceof Refusal) return refusal;
  const v_source = Object.hasOwn(raw, "source") ? decodeKey(raw["source"]) : undefined;
  if (v_source instanceof Refusal) return refusal;
  const v_select = Object.hasOwn(raw, "select") ? decodeNames(raw["select"]) : undefined;
  if (v_select instanceof Refusal) return refusal;
  const v_facet = Object.hasOwn(raw, "facet") ? decodeKey(raw["facet"]) : undefined;
  if (v_facet instanceof Refusal) return refusal;
  const v_pointer = Object.hasOwn(raw, "pointer") ? decodeKey(raw["pointer"]) : undefined;
  if (v_pointer instanceof Refusal) return refusal;
  const v_take = Object.hasOwn(raw, "take") ? decodeNat(raw["take"]) : undefined;
  if (v_take instanceof Refusal) return refusal;
  const v_since = Object.hasOwn(raw, "since") ? decodeNat(raw["since"]) : undefined;
  if (v_since instanceof Refusal) return refusal;
  const v_page = Object.hasOwn(raw, "page") ? decodeFlag(raw["page"]) : undefined;
  if (v_page instanceof Refusal) return refusal;
  const v_explain = Object.hasOwn(raw, "explain") ? decodeFlag(raw["explain"]) : undefined;
  if (v_explain instanceof Refusal) return refusal;
  const v_expand = Object.hasOwn(raw, "expand") ? decodeLinks(raw["expand"]) : undefined;
  if (v_expand instanceof Refusal) return refusal;
  const v_filters = Object.hasOwn(raw, "filters") ? decodeFilters(raw["filters"]) : undefined;
  if (v_filters instanceof Refusal) return refusal;
  const v_relation = Object.hasOwn(raw, "relation") ? decodeKey(raw["relation"]) : undefined;
  if (v_relation instanceof Refusal) return refusal;
  const v_related = Object.hasOwn(raw, "related") ? decodeFilters(raw["related"]) : undefined;
  if (v_related instanceof Refusal) return refusal;
  return { ...(v_from === undefined ? {} : { from: v_from }), ...(v_refs === undefined ? {} : { refs: v_refs }), ...(v_bulk === undefined ? {} : { bulk: v_bulk }), ...(v_diff === undefined ? {} : { diff: v_diff }), ...(v_kind === undefined ? {} : { kind: v_kind }), ...(v_describe === undefined ? {} : { describe: v_describe }), ...(v_source === undefined ? {} : { source: v_source }), ...(v_select === undefined ? {} : { select: v_select }), ...(v_facet === undefined ? {} : { facet: v_facet }), ...(v_pointer === undefined ? {} : { pointer: v_pointer }), ...(v_take === undefined ? {} : { take: v_take }), ...(v_since === undefined ? {} : { since: v_since }), ...(v_page === undefined ? {} : { page: v_page }), ...(v_explain === undefined ? {} : { explain: v_explain }), ...(v_expand === undefined ? {} : { expand: v_expand }), ...(v_filters === undefined ? {} : { filters: v_filters }), ...(v_relation === undefined ? {} : { relation: v_relation }), ...(v_related === undefined ? {} : { related: v_related }) };
}

export type T_Row = { readonly ref: T_Key; readonly rev: T_Key; readonly kind?: T_Key; readonly name?: T_Key; readonly summary?: T_Key; readonly state?: T_Key; readonly links?: T_Names };

export function decodeRow(raw: unknown): T_Row | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["ref", "rev", "kind", "name", "summary", "state", "links"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "ref")) return refusal;
  const v_ref = decodeKey(raw["ref"]);
  if (v_ref instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "rev")) return refusal;
  const v_rev = decodeKey(raw["rev"]);
  if (v_rev instanceof Refusal) return refusal;
  const v_kind = Object.hasOwn(raw, "kind") ? decodeKey(raw["kind"]) : undefined;
  if (v_kind instanceof Refusal) return refusal;
  const v_name = Object.hasOwn(raw, "name") ? decodeKey(raw["name"]) : undefined;
  if (v_name instanceof Refusal) return refusal;
  const v_summary = Object.hasOwn(raw, "summary") ? decodeKey(raw["summary"]) : undefined;
  if (v_summary instanceof Refusal) return refusal;
  const v_state = Object.hasOwn(raw, "state") ? decodeKey(raw["state"]) : undefined;
  if (v_state instanceof Refusal) return refusal;
  const v_links = Object.hasOwn(raw, "links") ? decodeNames(raw["links"]) : undefined;
  if (v_links instanceof Refusal) return refusal;
  return { ref: v_ref, rev: v_rev, ...(v_kind === undefined ? {} : { kind: v_kind }), ...(v_name === undefined ? {} : { name: v_name }), ...(v_summary === undefined ? {} : { summary: v_summary }), ...(v_state === undefined ? {} : { state: v_state }), ...(v_links === undefined ? {} : { links: v_links }) };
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

export type T_State = { readonly error?: T_Body; readonly text?: T_Body; readonly proposal?: T_Proposal; readonly page?: T_Page; readonly transcript?: T_TranscriptPage; readonly index?: T_Topics; readonly problem?: T_Diagnostic };

export function decodeState(raw: unknown): T_State | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["error", "text", "proposal", "page", "transcript", "index", "problem"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  const v_error = Object.hasOwn(raw, "error") ? decodeBody(raw["error"]) : undefined;
  if (v_error instanceof Refusal) return refusal;
  const v_text = Object.hasOwn(raw, "text") ? decodeBody(raw["text"]) : undefined;
  if (v_text instanceof Refusal) return refusal;
  const v_proposal = Object.hasOwn(raw, "proposal") ? decodeProposal(raw["proposal"]) : undefined;
  if (v_proposal instanceof Refusal) return refusal;
  const v_page = Object.hasOwn(raw, "page") ? decodePage(raw["page"]) : undefined;
  if (v_page instanceof Refusal) return refusal;
  const v_transcript = Object.hasOwn(raw, "transcript") ? decodeTranscriptPage(raw["transcript"]) : undefined;
  if (v_transcript instanceof Refusal) return refusal;
  const v_index = Object.hasOwn(raw, "index") ? decodeTopics(raw["index"]) : undefined;
  if (v_index instanceof Refusal) return refusal;
  const v_problem = Object.hasOwn(raw, "problem") ? decodeDiagnostic(raw["problem"]) : undefined;
  if (v_problem instanceof Refusal) return refusal;
  return { ...(v_error === undefined ? {} : { error: v_error }), ...(v_text === undefined ? {} : { text: v_text }), ...(v_proposal === undefined ? {} : { proposal: v_proposal }), ...(v_page === undefined ? {} : { page: v_page }), ...(v_transcript === undefined ? {} : { transcript: v_transcript }), ...(v_index === undefined ? {} : { index: v_index }), ...(v_problem === undefined ? {} : { problem: v_problem }) };
}

export type T_Tool = { readonly id: T_Key; readonly title?: T_Body; readonly status?: T_Key; readonly kind?: T_Key };

export function decodeTool(raw: unknown): T_Tool | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "title", "status", "kind"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeKey(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  const v_title = Object.hasOwn(raw, "title") ? decodeBody(raw["title"]) : undefined;
  if (v_title instanceof Refusal) return refusal;
  const v_status = Object.hasOwn(raw, "status") ? decodeKey(raw["status"]) : undefined;
  if (v_status instanceof Refusal) return refusal;
  const v_kind = Object.hasOwn(raw, "kind") ? decodeKey(raw["kind"]) : undefined;
  if (v_kind instanceof Refusal) return refusal;
  return { id: v_id, ...(v_title === undefined ? {} : { title: v_title }), ...(v_status === undefined ? {} : { status: v_status }), ...(v_kind === undefined ? {} : { kind: v_kind }) };
}

export type T_Topic = { readonly topic: T_Key; readonly reads: T_Nat; readonly actions: T_Nat };

export function decodeTopic(raw: unknown): T_Topic | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["topic", "reads", "actions"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "topic")) return refusal;
  const v_topic = decodeKey(raw["topic"]);
  if (v_topic instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "reads")) return refusal;
  const v_reads = decodeNat(raw["reads"]);
  if (v_reads instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "actions")) return refusal;
  const v_actions = decodeNat(raw["actions"]);
  if (v_actions instanceof Refusal) return refusal;
  return { topic: v_topic, reads: v_reads, actions: v_actions };
}

export type T_Topics = readonly T_Topic[];

export function decodeTopics(raw: unknown): T_Topics | Refusal {
  if (!array(raw) || raw.length > 128) return refusal;
  const values = new Array<T_Topic>();
  for (const item of raw) {
    const value = decodeTopic(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Transcript = { readonly tag: T_EventsTag; readonly nowMs: T_Nat; readonly window: T_Events; readonly reachedStart: T_Flag; readonly after?: T_Nat; readonly limit?: T_Nat; readonly chars?: T_Nat; readonly kinds?: T_Names };

export function decodeTranscript(raw: unknown): T_Transcript | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "nowMs", "window", "reachedStart", "after", "limit", "chars", "kinds"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeEventsTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "nowMs")) return refusal;
  const v_nowMs = decodeNat(raw["nowMs"]);
  if (v_nowMs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "window")) return refusal;
  const v_window = decodeEvents(raw["window"]);
  if (v_window instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "reachedStart")) return refusal;
  const v_reachedStart = decodeFlag(raw["reachedStart"]);
  if (v_reachedStart instanceof Refusal) return refusal;
  const v_after = Object.hasOwn(raw, "after") ? decodeNat(raw["after"]) : undefined;
  if (v_after instanceof Refusal) return refusal;
  const v_limit = Object.hasOwn(raw, "limit") ? decodeNat(raw["limit"]) : undefined;
  if (v_limit instanceof Refusal) return refusal;
  const v_chars = Object.hasOwn(raw, "chars") ? decodeNat(raw["chars"]) : undefined;
  if (v_chars instanceof Refusal) return refusal;
  const v_kinds = Object.hasOwn(raw, "kinds") ? decodeNames(raw["kinds"]) : undefined;
  if (v_kinds instanceof Refusal) return refusal;
  return { tag: v_tag, nowMs: v_nowMs, window: v_window, reachedStart: v_reachedStart, ...(v_after === undefined ? {} : { after: v_after }), ...(v_limit === undefined ? {} : { limit: v_limit }), ...(v_chars === undefined ? {} : { chars: v_chars }), ...(v_kinds === undefined ? {} : { kinds: v_kinds }) };
}

export type T_TranscriptPage = { readonly items: T_Items; readonly reached_start: T_Flag; readonly more: T_Flag; readonly next: T_Next };

export function decodeTranscriptPage(raw: unknown): T_TranscriptPage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["items", "reached_start", "more", "next"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "items")) return refusal;
  const v_items = decodeItems(raw["items"]);
  if (v_items instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "reached_start")) return refusal;
  const v_reached_start = decodeFlag(raw["reached_start"]);
  if (v_reached_start instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "more")) return refusal;
  const v_more = decodeFlag(raw["more"]);
  if (v_more instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "next")) return refusal;
  const v_next = decodeNext(raw["next"]);
  if (v_next instanceof Refusal) return refusal;
  return { items: v_items, reached_start: v_reached_start, more: v_more, next: v_next };
}
