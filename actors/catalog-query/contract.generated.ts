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

export type T_Answer = T_Found | T_Changed | T_Expensive;

export function decodeAnswer(raw: unknown): T_Answer | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "find": return decodeFound(raw);
    case "diff": return decodeChanged(raw);
    case "query_too_expensive": return decodeExpensive(raw);
    default: return refusal;
  }
}

export type T_Card = { readonly ref: T_Label; readonly kind: T_Label; readonly name: T_Label; readonly summary: T_Label; readonly state: T_Label; readonly rev: T_Label; readonly links: T_Links };

export function decodeCard(raw: unknown): T_Card | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["ref", "kind", "name", "summary", "state", "rev", "links"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "ref")) return refusal;
  const v_ref = decodeLabel(raw["ref"]);
  if (v_ref instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "kind")) return refusal;
  const v_kind = decodeLabel(raw["kind"]);
  if (v_kind instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "name")) return refusal;
  const v_name = decodeLabel(raw["name"]);
  if (v_name instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "summary")) return refusal;
  const v_summary = decodeLabel(raw["summary"]);
  if (v_summary instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeLabel(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "rev")) return refusal;
  const v_rev = decodeLabel(raw["rev"]);
  if (v_rev instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "links")) return refusal;
  const v_links = decodeLinks(raw["links"]);
  if (v_links instanceof Refusal) return refusal;
  return { ref: v_ref, kind: v_kind, name: v_name, summary: v_summary, state: v_state, rev: v_rev, links: v_links };
}

export type T_Cards = readonly T_Card[];

export function decodeCards(raw: unknown): T_Cards | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Card>();
  for (const item of raw) {
    const value = decodeCard(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Cause = "external_unavailability" | "policy_narrowing" | "runtime_override" | "pending_activation" | "definition_drift";

export function decodeCause(raw: unknown): T_Cause | Refusal {
  return raw === "external_unavailability" || raw === "policy_narrowing" || raw === "runtime_override" || raw === "pending_activation" || raw === "definition_drift" ? raw : refusal;
}

export type T_Change = "changed" | "added" | "removed";

export function decodeChange(raw: unknown): T_Change | Refusal {
  return raw === "changed" || raw === "added" || raw === "removed" ? raw : refusal;
}

export type T_Changed = { readonly tag: T_DiffTag; readonly total: T_Num; readonly next?: T_Num; readonly take: T_Take; readonly items: T_Deltas };

export function decodeChanged(raw: unknown): T_Changed | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "total", "next", "take", "items"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeDiffTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "total")) return refusal;
  const v_total = decodeNum(raw["total"]);
  if (v_total instanceof Refusal) return refusal;
  const v_next = Object.hasOwn(raw, "next") ? decodeNum(raw["next"]) : undefined;
  if (v_next instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "take")) return refusal;
  const v_take = decodeTake(raw["take"]);
  if (v_take instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "items")) return refusal;
  const v_items = decodeDeltas(raw["items"]);
  if (v_items instanceof Refusal) return refusal;
  return { tag: v_tag, total: v_total, ...(v_next === undefined ? {} : { next: v_next }), take: v_take, items: v_items };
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

export type T_Count = { readonly state: T_Label; readonly count: T_Num };

export function decodeCount(raw: unknown): T_Count | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["state", "count"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeLabel(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "count")) return refusal;
  const v_count = decodeNum(raw["count"]);
  if (v_count instanceof Refusal) return refusal;
  return { state: v_state, count: v_count };
}

export type T_Counts = readonly T_Count[];

export function decodeCounts(raw: unknown): T_Counts | Refusal {
  if (!array(raw) || raw.length > 5) return refusal;
  const values = new Array<T_Count>();
  for (const item of raw) {
    const value = decodeCount(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Delta = { readonly ref: T_Label; readonly change: T_Change; readonly left: T_Side; readonly right: T_Side; readonly cause?: T_Cause };

export function decodeDelta(raw: unknown): T_Delta | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["ref", "change", "left", "right", "cause"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "ref")) return refusal;
  const v_ref = decodeLabel(raw["ref"]);
  if (v_ref instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "change")) return refusal;
  const v_change = decodeChange(raw["change"]);
  if (v_change instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "left")) return refusal;
  const v_left = decodeSide(raw["left"]);
  if (v_left instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "right")) return refusal;
  const v_right = decodeSide(raw["right"]);
  if (v_right instanceof Refusal) return refusal;
  const v_cause = Object.hasOwn(raw, "cause") ? decodeCause(raw["cause"]) : undefined;
  if (v_cause instanceof Refusal) return refusal;
  return { ref: v_ref, change: v_change, left: v_left, right: v_right, ...(v_cause === undefined ? {} : { cause: v_cause }) };
}

export type T_Deltas = readonly T_Delta[];

export function decodeDeltas(raw: unknown): T_Deltas | Refusal {
  if (!array(raw) || raw.length > 32) return refusal;
  const values = new Array<T_Delta>();
  for (const item of raw) {
    const value = decodeDelta(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Diff = { readonly pair: T_Pair; readonly right: T_Snapshot };

export function decodeDiff(raw: unknown): T_Diff | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["pair", "right"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "pair")) return refusal;
  const v_pair = decodePair(raw["pair"]);
  if (v_pair instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "right")) return refusal;
  const v_right = decodeSnapshot(raw["right"]);
  if (v_right instanceof Refusal) return refusal;
  return { pair: v_pair, right: v_right };
}

export type T_DiffTag = "diff";

export function decodeDiffTag(raw: unknown): T_DiffTag | Refusal {
  return raw === "diff" ? raw : refusal;
}

export type T_ErrorTag = "query_too_expensive";

export function decodeErrorTag(raw: unknown): T_ErrorTag | Refusal {
  return raw === "query_too_expensive" ? raw : refusal;
}

export type T_Evidence = { readonly ref: T_Label; readonly external_unavailability?: T_Flag; readonly policy_narrowing?: T_Flag; readonly runtime_override?: T_Flag; readonly pending_activation?: T_Flag };

export function decodeEvidence(raw: unknown): T_Evidence | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["ref", "external_unavailability", "policy_narrowing", "runtime_override", "pending_activation"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "ref")) return refusal;
  const v_ref = decodeLabel(raw["ref"]);
  if (v_ref instanceof Refusal) return refusal;
  const v_external_unavailability = Object.hasOwn(raw, "external_unavailability") ? decodeFlag(raw["external_unavailability"]) : undefined;
  if (v_external_unavailability instanceof Refusal) return refusal;
  const v_policy_narrowing = Object.hasOwn(raw, "policy_narrowing") ? decodeFlag(raw["policy_narrowing"]) : undefined;
  if (v_policy_narrowing instanceof Refusal) return refusal;
  const v_runtime_override = Object.hasOwn(raw, "runtime_override") ? decodeFlag(raw["runtime_override"]) : undefined;
  if (v_runtime_override instanceof Refusal) return refusal;
  const v_pending_activation = Object.hasOwn(raw, "pending_activation") ? decodeFlag(raw["pending_activation"]) : undefined;
  if (v_pending_activation instanceof Refusal) return refusal;
  return { ref: v_ref, ...(v_external_unavailability === undefined ? {} : { external_unavailability: v_external_unavailability }), ...(v_policy_narrowing === undefined ? {} : { policy_narrowing: v_policy_narrowing }), ...(v_runtime_override === undefined ? {} : { runtime_override: v_runtime_override }), ...(v_pending_activation === undefined ? {} : { pending_activation: v_pending_activation }) };
}

export type T_Expensive = { readonly tag: T_ErrorTag };

export function decodeExpensive(raw: unknown): T_Expensive | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeErrorTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  return { tag: v_tag };
}

export type T_Fact = { readonly kind: T_Label; readonly filters: T_Filters; readonly link?: T_Link; readonly select?: T_Fields; readonly left: T_Snapshot; readonly diff?: T_Diff; readonly start: T_Num; readonly take: T_Take };

export function decodeFact(raw: unknown): T_Fact | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["kind", "filters", "link", "select", "left", "diff", "start", "take"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "kind")) return refusal;
  const v_kind = decodeLabel(raw["kind"]);
  if (v_kind instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "filters")) return refusal;
  const v_filters = decodeFilters(raw["filters"]);
  if (v_filters instanceof Refusal) return refusal;
  const v_link = Object.hasOwn(raw, "link") ? decodeLink(raw["link"]) : undefined;
  if (v_link instanceof Refusal) return refusal;
  const v_select = Object.hasOwn(raw, "select") ? decodeFields(raw["select"]) : undefined;
  if (v_select instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "left")) return refusal;
  const v_left = decodeSnapshot(raw["left"]);
  if (v_left instanceof Refusal) return refusal;
  const v_diff = Object.hasOwn(raw, "diff") ? decodeDiff(raw["diff"]) : undefined;
  if (v_diff instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "start")) return refusal;
  const v_start = decodeNum(raw["start"]);
  if (v_start instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "take")) return refusal;
  const v_take = decodeTake(raw["take"]);
  if (v_take instanceof Refusal) return refusal;
  return { kind: v_kind, filters: v_filters, ...(v_link === undefined ? {} : { link: v_link }), ...(v_select === undefined ? {} : { select: v_select }), left: v_left, ...(v_diff === undefined ? {} : { diff: v_diff }), start: v_start, take: v_take };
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

export type T_Field = "ref" | "kind" | "name" | "summary" | "state" | "rev";

export function decodeField(raw: unknown): T_Field | Refusal {
  return raw === "ref" || raw === "kind" || raw === "name" || raw === "summary" || raw === "state" || raw === "rev" ? raw : refusal;
}

export type T_Fields = readonly T_Field[];

export function decodeFields(raw: unknown): T_Fields | Refusal {
  if (!array(raw) || raw.length > 6) return refusal;
  const values = new Array<T_Field>();
  for (const item of raw) {
    const value = decodeField(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Filter = { readonly field: T_Field; readonly values?: T_Values; readonly not?: T_Label; readonly prefix?: T_Label; readonly gte?: T_Label; readonly lte?: T_Label };

export function decodeFilter(raw: unknown): T_Filter | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["field", "values", "not", "prefix", "gte", "lte"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "field")) return refusal;
  const v_field = decodeField(raw["field"]);
  if (v_field instanceof Refusal) return refusal;
  const v_values = Object.hasOwn(raw, "values") ? decodeValues(raw["values"]) : undefined;
  if (v_values instanceof Refusal) return refusal;
  const v_not = Object.hasOwn(raw, "not") ? decodeLabel(raw["not"]) : undefined;
  if (v_not instanceof Refusal) return refusal;
  const v_prefix = Object.hasOwn(raw, "prefix") ? decodeLabel(raw["prefix"]) : undefined;
  if (v_prefix instanceof Refusal) return refusal;
  const v_gte = Object.hasOwn(raw, "gte") ? decodeLabel(raw["gte"]) : undefined;
  if (v_gte instanceof Refusal) return refusal;
  const v_lte = Object.hasOwn(raw, "lte") ? decodeLabel(raw["lte"]) : undefined;
  if (v_lte instanceof Refusal) return refusal;
  return { field: v_field, ...(v_values === undefined ? {} : { values: v_values }), ...(v_not === undefined ? {} : { not: v_not }), ...(v_prefix === undefined ? {} : { prefix: v_prefix }), ...(v_gte === undefined ? {} : { gte: v_gte }), ...(v_lte === undefined ? {} : { lte: v_lte }) };
}

export type T_Filters = readonly T_Filter[];

export function decodeFilters(raw: unknown): T_Filters | Refusal {
  if (!array(raw) || raw.length > 6) return refusal;
  const values = new Array<T_Filter>();
  for (const item of raw) {
    const value = decodeFilter(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_FindTag = "find";

export function decodeFindTag(raw: unknown): T_FindTag | Refusal {
  return raw === "find" ? raw : refusal;
}

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_Found = { readonly tag: T_FindTag; readonly refine?: T_Counts; readonly total: T_Num; readonly next?: T_Num; readonly take: T_Take; readonly items: T_Projections };

export function decodeFound(raw: unknown): T_Found | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "refine", "total", "next", "take", "items"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeFindTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  const v_refine = Object.hasOwn(raw, "refine") ? decodeCounts(raw["refine"]) : undefined;
  if (v_refine instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "total")) return refusal;
  const v_total = decodeNum(raw["total"]);
  if (v_total instanceof Refusal) return refusal;
  const v_next = Object.hasOwn(raw, "next") ? decodeNum(raw["next"]) : undefined;
  if (v_next instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "take")) return refusal;
  const v_take = decodeTake(raw["take"]);
  if (v_take instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "items")) return refusal;
  const v_items = decodeProjections(raw["items"]);
  if (v_items instanceof Refusal) return refusal;
  return { tag: v_tag, ...(v_refine === undefined ? {} : { refine: v_refine }), total: v_total, ...(v_next === undefined ? {} : { next: v_next }), take: v_take, items: v_items };
}

export type T_Label = string & { readonly [brand]: "CatalogQuery.Label" };

export function isLabel(raw: unknown): raw is T_Label {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 8192;
}
export function makeLabel(raw: unknown): T_Label | Refusal {
  return isLabel(raw) ? raw : refusal;
}

export function decodeLabel(raw: unknown): T_Label | Refusal {
  return makeLabel(raw);
}

export type T_Link = { readonly rel: T_Label; readonly filters: T_Filters };

export function decodeLink(raw: unknown): T_Link | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["rel", "filters"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "rel")) return refusal;
  const v_rel = decodeLabel(raw["rel"]);
  if (v_rel instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "filters")) return refusal;
  const v_filters = decodeFilters(raw["filters"]);
  if (v_filters instanceof Refusal) return refusal;
  return { rel: v_rel, filters: v_filters };
}

export type T_Links = readonly T_Label[];

export function decodeLinks(raw: unknown): T_Links | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Label>();
  for (const item of raw) {
    const value = decodeLabel(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Num = number & { readonly [brand]: "CatalogQuery.Num" };

export function isNum(raw: unknown): raw is T_Num {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeNum(raw: unknown): T_Num | Refusal {
  return isNum(raw) ? raw : refusal;
}

export function decodeNum(raw: unknown): T_Num | Refusal {
  return makeNum(raw);
}

export type T_Pair = "accepted_live" | "live_accepted" | "other";

export function decodePair(raw: unknown): T_Pair | Refusal {
  return raw === "accepted_live" || raw === "live_accepted" || raw === "other" ? raw : refusal;
}

export type T_Projection = { readonly ref?: T_Label; readonly rev: T_Label; readonly kind?: T_Label; readonly name?: T_Label; readonly summary?: T_Label; readonly state?: T_Label };

export function decodeProjection(raw: unknown): T_Projection | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["ref", "rev", "kind", "name", "summary", "state"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  const v_ref = Object.hasOwn(raw, "ref") ? decodeLabel(raw["ref"]) : undefined;
  if (v_ref instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "rev")) return refusal;
  const v_rev = decodeLabel(raw["rev"]);
  if (v_rev instanceof Refusal) return refusal;
  const v_kind = Object.hasOwn(raw, "kind") ? decodeLabel(raw["kind"]) : undefined;
  if (v_kind instanceof Refusal) return refusal;
  const v_name = Object.hasOwn(raw, "name") ? decodeLabel(raw["name"]) : undefined;
  if (v_name instanceof Refusal) return refusal;
  const v_summary = Object.hasOwn(raw, "summary") ? decodeLabel(raw["summary"]) : undefined;
  if (v_summary instanceof Refusal) return refusal;
  const v_state = Object.hasOwn(raw, "state") ? decodeLabel(raw["state"]) : undefined;
  if (v_state instanceof Refusal) return refusal;
  return { ...(v_ref === undefined ? {} : { ref: v_ref }), rev: v_rev, ...(v_kind === undefined ? {} : { kind: v_kind }), ...(v_name === undefined ? {} : { name: v_name }), ...(v_summary === undefined ? {} : { summary: v_summary }), ...(v_state === undefined ? {} : { state: v_state }) };
}

export type T_Projections = readonly T_Projection[];

export function decodeProjections(raw: unknown): T_Projections | Refusal {
  if (!array(raw) || raw.length > 32) return refusal;
  const values = new Array<T_Projection>();
  for (const item of raw) {
    const value = decodeProjection(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Reasons = readonly T_Evidence[];

export function decodeReasons(raw: unknown): T_Reasons | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Evidence>();
  for (const item of raw) {
    const value = decodeEvidence(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Side = T_Projection | null;

export function decodeSide(raw: unknown): T_Side | Refusal {
  return raw === null ? null : decodeProjection(raw);
}

export type T_Snapshot = { readonly cards: T_Cards; readonly tombstones: T_Links; readonly evidence: T_Reasons };

export function decodeSnapshot(raw: unknown): T_Snapshot | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["cards", "tombstones", "evidence"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "cards")) return refusal;
  const v_cards = decodeCards(raw["cards"]);
  if (v_cards instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "tombstones")) return refusal;
  const v_tombstones = decodeLinks(raw["tombstones"]);
  if (v_tombstones instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "evidence")) return refusal;
  const v_evidence = decodeReasons(raw["evidence"]);
  if (v_evidence instanceof Refusal) return refusal;
  return { cards: v_cards, tombstones: v_tombstones, evidence: v_evidence };
}

export type T_Take = number & { readonly [brand]: "CatalogQuery.Take" };

export function isTake(raw: unknown): raw is T_Take {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 1 && raw <= 32;
}
export function makeTake(raw: unknown): T_Take | Refusal {
  return isTake(raw) ? raw : refusal;
}

export function decodeTake(raw: unknown): T_Take | Refusal {
  return makeTake(raw);
}

export type T_Time = number & { readonly [brand]: "CatalogQuery.Time" };

export function isTime(raw: unknown): raw is T_Time {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeTime(raw: unknown): T_Time | Refusal {
  return isTime(raw) ? raw : refusal;
}

export function decodeTime(raw: unknown): T_Time | Refusal {
  return makeTime(raw);
}

export type T_Values = readonly T_Label[];

export function decodeValues(raw: unknown): T_Values | Refusal {
  if (!array(raw) || raw.length > 16) return refusal;
  const values = new Array<T_Label>();
  for (const item of raw) {
    const value = decodeLabel(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}
