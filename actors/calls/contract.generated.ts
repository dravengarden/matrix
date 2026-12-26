// Generated from contract.tsp. Do not edit.
export * from "./contract.part1.generated.ts";
import { Refusal, record, refusal, type T_OutcomeTag, decodeOutcomeTag, type T_Label, decodeLabel, type T_Flag, decodeFlag, type T_DisplayTag, decodeDisplayTag, type T_State, decodeState, type T_Fault, decodeFault, type T_Num, decodeNum, type T_LineTag, decodeLineTag, type T_Entity, decodeEntity, type T_Body, decodeBody, array, type T_TaskTag, decodeTaskTag, type T_PreferencesTag, decodePreferencesTag, type T_Names, decodeNames, type T_Presets, decodePresets, type T_Rank, decodeRank, type T_Routing, decodeRouting, type T_Rounds, decodeRounds } from "./contract.part1.generated.ts";


export type T_Outcome = { readonly tag: T_OutcomeTag; readonly stop: T_Label; readonly stopping: T_Flag; readonly cancel_requested: T_Flag; readonly refusal?: T_Label; readonly truncated: T_Flag; readonly image_error?: T_Label; readonly invalid: T_Flag; readonly incomplete: T_Flag };

export function decodeOutcome(raw: unknown): T_Outcome | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "stop", "stopping", "cancel_requested", "refusal", "truncated", "image_error", "invalid", "incomplete"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeOutcomeTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "stop")) return refusal;
  const v_stop = decodeLabel(raw["stop"]);
  if (v_stop instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "stopping")) return refusal;
  const v_stopping = decodeFlag(raw["stopping"]);
  if (v_stopping instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cancel_requested")) return refusal;
  const v_cancel_requested = decodeFlag(raw["cancel_requested"]);
  if (v_cancel_requested instanceof Refusal) return refusal;
  const v_refusal = Object.hasOwn(raw, "refusal") ? decodeLabel(raw["refusal"]) : undefined;
  if (v_refusal instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "truncated")) return refusal;
  const v_truncated = decodeFlag(raw["truncated"]);
  if (v_truncated instanceof Refusal) return refusal;
  const v_image_error = Object.hasOwn(raw, "image_error") ? decodeLabel(raw["image_error"]) : undefined;
  if (v_image_error instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "invalid")) return refusal;
  const v_invalid = decodeFlag(raw["invalid"]);
  if (v_invalid instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "incomplete")) return refusal;
  const v_incomplete = decodeFlag(raw["incomplete"]);
  if (v_incomplete instanceof Refusal) return refusal;
  return { tag: v_tag, stop: v_stop, stopping: v_stopping, cancel_requested: v_cancel_requested, ...(v_refusal === undefined ? {} : { refusal: v_refusal }), truncated: v_truncated, ...(v_image_error === undefined ? {} : { image_error: v_image_error }), invalid: v_invalid, incomplete: v_incomplete };
}

export type T_Display = { readonly tag: T_DisplayTag; readonly call_id: T_Label; readonly title?: T_Label; readonly state: T_State; readonly error?: T_Fault; readonly review: T_Flag; readonly findings: T_Num };

export function decodeDisplay(raw: unknown): T_Display | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "call_id", "title", "state", "error", "review", "findings"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeDisplayTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "call_id")) return refusal;
  const v_call_id = decodeLabel(raw["call_id"]);
  if (v_call_id instanceof Refusal) return refusal;
  const v_title = Object.hasOwn(raw, "title") ? decodeLabel(raw["title"]) : undefined;
  if (v_title instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeState(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  const v_error = Object.hasOwn(raw, "error") ? decodeFault(raw["error"]) : undefined;
  if (v_error instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "review")) return refusal;
  const v_review = decodeFlag(raw["review"]);
  if (v_review instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "findings")) return refusal;
  const v_findings = decodeNum(raw["findings"]);
  if (v_findings instanceof Refusal) return refusal;
  return { tag: v_tag, call_id: v_call_id, ...(v_title === undefined ? {} : { title: v_title }), state: v_state, ...(v_error === undefined ? {} : { error: v_error }), review: v_review, findings: v_findings };
}

export type T_ReviewLine = { readonly tag: T_LineTag; readonly code?: T_Label; readonly unknown: T_Flag; readonly request_id?: T_Label; readonly used?: T_Num; readonly limit?: T_Num };

export function decodeReviewLine(raw: unknown): T_ReviewLine | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "code", "unknown", "request_id", "used", "limit"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeLineTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  const v_code = Object.hasOwn(raw, "code") ? decodeLabel(raw["code"]) : undefined;
  if (v_code instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "unknown")) return refusal;
  const v_unknown = decodeFlag(raw["unknown"]);
  if (v_unknown instanceof Refusal) return refusal;
  const v_request_id = Object.hasOwn(raw, "request_id") ? decodeLabel(raw["request_id"]) : undefined;
  if (v_request_id instanceof Refusal) return refusal;
  const v_used = Object.hasOwn(raw, "used") ? decodeNum(raw["used"]) : undefined;
  if (v_used instanceof Refusal) return refusal;
  const v_limit = Object.hasOwn(raw, "limit") ? decodeNum(raw["limit"]) : undefined;
  if (v_limit instanceof Refusal) return refusal;
  return { tag: v_tag, ...(v_code === undefined ? {} : { code: v_code }), unknown: v_unknown, ...(v_request_id === undefined ? {} : { request_id: v_request_id }), ...(v_used === undefined ? {} : { used: v_used }), ...(v_limit === undefined ? {} : { limit: v_limit }) };
}

export type T_Source = "managed_call" | "target_bg_command" | "tier_b_durable" | "native_acp" | "direct_native_observed" | "tier_a_subagent" | "remote_claude_keeper";

export function decodeSource(raw: unknown): T_Source | Refusal {
  return raw === "managed_call" || raw === "target_bg_command" || raw === "tier_b_durable" || raw === "native_acp" || raw === "direct_native_observed" || raw === "tier_a_subagent" || raw === "remote_claude_keeper" ? raw : refusal;
}

export type T_Task = { readonly id: T_Label; readonly source: T_Source; readonly entity: T_Entity; readonly state: T_Label; readonly updated: T_Num; readonly title?: T_Body; readonly provider?: T_Label; readonly detail?: T_Body; readonly cancel_state?: T_Label; readonly live: T_Flag; readonly unavailable: T_Flag; readonly exited: T_Flag; readonly delivery?: T_Label; readonly reason?: T_Label };

export function decodeTask(raw: unknown): T_Task | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "source", "entity", "state", "updated", "title", "provider", "detail", "cancel_state", "live", "unavailable", "exited", "delivery", "reason"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "source")) return refusal;
  const v_source = decodeSource(raw["source"]);
  if (v_source instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "entity")) return refusal;
  const v_entity = decodeEntity(raw["entity"]);
  if (v_entity instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeLabel(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "updated")) return refusal;
  const v_updated = decodeNum(raw["updated"]);
  if (v_updated instanceof Refusal) return refusal;
  const v_title = Object.hasOwn(raw, "title") ? decodeBody(raw["title"]) : undefined;
  if (v_title instanceof Refusal) return refusal;
  const v_provider = Object.hasOwn(raw, "provider") ? decodeLabel(raw["provider"]) : undefined;
  if (v_provider instanceof Refusal) return refusal;
  const v_detail = Object.hasOwn(raw, "detail") ? decodeBody(raw["detail"]) : undefined;
  if (v_detail instanceof Refusal) return refusal;
  const v_cancel_state = Object.hasOwn(raw, "cancel_state") ? decodeLabel(raw["cancel_state"]) : undefined;
  if (v_cancel_state instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "live")) return refusal;
  const v_live = decodeFlag(raw["live"]);
  if (v_live instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "unavailable")) return refusal;
  const v_unavailable = decodeFlag(raw["unavailable"]);
  if (v_unavailable instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "exited")) return refusal;
  const v_exited = decodeFlag(raw["exited"]);
  if (v_exited instanceof Refusal) return refusal;
  const v_delivery = Object.hasOwn(raw, "delivery") ? decodeLabel(raw["delivery"]) : undefined;
  if (v_delivery instanceof Refusal) return refusal;
  const v_reason = Object.hasOwn(raw, "reason") ? decodeLabel(raw["reason"]) : undefined;
  if (v_reason instanceof Refusal) return refusal;
  return { id: v_id, source: v_source, entity: v_entity, state: v_state, updated: v_updated, ...(v_title === undefined ? {} : { title: v_title }), ...(v_provider === undefined ? {} : { provider: v_provider }), ...(v_detail === undefined ? {} : { detail: v_detail }), ...(v_cancel_state === undefined ? {} : { cancel_state: v_cancel_state }), live: v_live, unavailable: v_unavailable, exited: v_exited, ...(v_delivery === undefined ? {} : { delivery: v_delivery }), ...(v_reason === undefined ? {} : { reason: v_reason }) };
}

export type T_Items = readonly T_Task[];

export function decodeItems(raw: unknown): T_Items | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Task>();
  for (const item of raw) {
    const value = decodeTask(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Tasks = { readonly tag: T_TaskTag; readonly items: T_Items };

export function decodeTasks(raw: unknown): T_Tasks | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "items"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeTaskTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "items")) return refusal;
  const v_items = decodeItems(raw["items"]);
  if (v_items instanceof Refusal) return refusal;
  return { tag: v_tag, items: v_items };
}

export type T_RequestKind = "review" | "design_review" | "analysis" | "delegation";

export function decodeRequestKind(raw: unknown): T_RequestKind | Refusal {
  return raw === "review" || raw === "design_review" || raw === "analysis" || raw === "delegation" ? raw : refusal;
}

export type T_Preferences = { readonly tag: T_PreferencesTag; readonly purpose: T_RequestKind; readonly high: T_Flag; readonly conserve: T_Flag; readonly complexity?: T_Label; readonly families: T_Names; readonly standard: T_Flag; readonly pool: T_Presets };

export function decodePreferences(raw: unknown): T_Preferences | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "purpose", "high", "conserve", "complexity", "families", "standard", "pool"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodePreferencesTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "purpose")) return refusal;
  const v_purpose = decodeRequestKind(raw["purpose"]);
  if (v_purpose instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "high")) return refusal;
  const v_high = decodeFlag(raw["high"]);
  if (v_high instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "conserve")) return refusal;
  const v_conserve = decodeFlag(raw["conserve"]);
  if (v_conserve instanceof Refusal) return refusal;
  const v_complexity = Object.hasOwn(raw, "complexity") ? decodeLabel(raw["complexity"]) : undefined;
  if (v_complexity instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "families")) return refusal;
  const v_families = decodeNames(raw["families"]);
  if (v_families instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "standard")) return refusal;
  const v_standard = decodeFlag(raw["standard"]);
  if (v_standard instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "pool")) return refusal;
  const v_pool = decodePresets(raw["pool"]);
  if (v_pool instanceof Refusal) return refusal;
  return { tag: v_tag, purpose: v_purpose, high: v_high, conserve: v_conserve, ...(v_complexity === undefined ? {} : { complexity: v_complexity }), families: v_families, standard: v_standard, pool: v_pool };
}

export type T_Fact = T_Rank | T_Routing | T_Rounds | T_Outcome | T_Display | T_ReviewLine | T_Tasks | T_Preferences;

export function decodeFact(raw: unknown): T_Fact | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "rank": return decodeRank(raw);
    case "routing": return decodeRouting(raw);
    case "rounds": return decodeRounds(raw);
    case "outcome": return decodeOutcome(raw);
    case "display": return decodeDisplay(raw);
    case "review_line": return decodeReviewLine(raw);
    case "tasks": return decodeTasks(raw);
    case "preferences": return decodePreferences(raw);
    default: return refusal;
  }
}

export type T_Facts = readonly T_Fact[];

export function decodeFacts(raw: unknown): T_Facts | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Fact>();
  for (const item of raw) {
    const value = decodeFact(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Command = { readonly nowMs: T_Num; readonly facts: T_Facts };

export function decodeCommand(raw: unknown): T_Command | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["nowMs", "facts"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "nowMs")) return refusal;
  const v_nowMs = decodeNum(raw["nowMs"]);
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
