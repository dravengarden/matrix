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

export type T_Action = "reload";

export function decodeAction(raw: unknown): T_Action | Refusal {
  return raw === "reload" ? raw : refusal;
}

export type T_Answer = { readonly sessions: T_Rows };

export function decodeAnswer(raw: unknown): T_Answer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["sessions"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "sessions")) return refusal;
  const v_sessions = decodeRows(raw["sessions"]);
  if (v_sessions instanceof Refusal) return refusal;
  return { sessions: v_sessions };
}

export type T_Available = { readonly version: T_Id; readonly digest: T_Id; readonly when_idle?: T_Flag; readonly automatic_at_ms?: T_Stamp; readonly on_open?: T_Flag };

export function decodeAvailable(raw: unknown): T_Available | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["version", "digest", "when_idle", "automatic_at_ms", "on_open"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "version")) return refusal;
  const v_version = decodeId(raw["version"]);
  if (v_version instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "digest")) return refusal;
  const v_digest = decodeId(raw["digest"]);
  if (v_digest instanceof Refusal) return refusal;
  const v_when_idle = Object.hasOwn(raw, "when_idle") ? decodeFlag(raw["when_idle"]) : undefined;
  if (v_when_idle instanceof Refusal) return refusal;
  const v_automatic_at_ms = Object.hasOwn(raw, "automatic_at_ms") ? decodeStamp(raw["automatic_at_ms"]) : undefined;
  if (v_automatic_at_ms instanceof Refusal) return refusal;
  const v_on_open = Object.hasOwn(raw, "on_open") ? decodeFlag(raw["on_open"]) : undefined;
  if (v_on_open instanceof Refusal) return refusal;
  return { version: v_version, digest: v_digest, ...(v_when_idle === undefined ? {} : { when_idle: v_when_idle }), ...(v_automatic_at_ms === undefined ? {} : { automatic_at_ms: v_automatic_at_ms }), ...(v_on_open === undefined ? {} : { on_open: v_on_open }) };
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

export type T_Fact = { readonly order: T_Order; readonly sessions: T_Sessions; readonly left_out: T_Rows };

export function decodeFact(raw: unknown): T_Fact | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["order", "sessions", "left_out"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "order")) return refusal;
  const v_order = decodeOrder(raw["order"]);
  if (v_order instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "sessions")) return refusal;
  const v_sessions = decodeSessions(raw["sessions"]);
  if (v_sessions instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "left_out")) return refusal;
  const v_left_out = decodeRows(raw["left_out"]);
  if (v_left_out instanceof Refusal) return refusal;
  return { order: v_order, sessions: v_sessions, left_out: v_left_out };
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

export type T_Id = string & { readonly [brand]: "SessionList.Id" };

export function isId(raw: unknown): raw is T_Id {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 4096;
}
export function makeId(raw: unknown): T_Id | Refusal {
  return isId(raw) ? raw : refusal;
}

export function decodeId(raw: unknown): T_Id | Refusal {
  return makeId(raw);
}

export type T_Lifecycle = { readonly status: T_Status; readonly detail?: T_TextValue };

export function decodeLifecycle(raw: unknown): T_Lifecycle | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["status", "detail"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "status")) return refusal;
  const v_status = decodeStatus(raw["status"]);
  if (v_status instanceof Refusal) return refusal;
  const v_detail = Object.hasOwn(raw, "detail") ? decodeTextValue(raw["detail"]) : undefined;
  if (v_detail instanceof Refusal) return refusal;
  return { status: v_status, ...(v_detail === undefined ? {} : { detail: v_detail }) };
}

export type T_Offer = { readonly version: T_Id; readonly digest: T_Id; readonly when_idle: T_Flag; readonly on_open: T_Flag; readonly remaining_ms?: T_Time };

export function decodeOffer(raw: unknown): T_Offer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["version", "digest", "when_idle", "on_open", "remaining_ms"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "version")) return refusal;
  const v_version = decodeId(raw["version"]);
  if (v_version instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "digest")) return refusal;
  const v_digest = decodeId(raw["digest"]);
  if (v_digest instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "when_idle")) return refusal;
  const v_when_idle = decodeFlag(raw["when_idle"]);
  if (v_when_idle instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "on_open")) return refusal;
  const v_on_open = decodeFlag(raw["on_open"]);
  if (v_on_open instanceof Refusal) return refusal;
  const v_remaining_ms = Object.hasOwn(raw, "remaining_ms") ? decodeTime(raw["remaining_ms"]) : undefined;
  if (v_remaining_ms instanceof Refusal) return refusal;
  return { version: v_version, digest: v_digest, when_idle: v_when_idle, on_open: v_on_open, ...(v_remaining_ms === undefined ? {} : { remaining_ms: v_remaining_ms }) };
}

export type T_Order = readonly T_Id[];

export function decodeOrder(raw: unknown): T_Order | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Id>();
  for (const item of raw) {
    const value = decodeId(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Row = { readonly id: T_Id; readonly startup_failed?: T_Flag; readonly history_unavailable?: T_TextValue; readonly title: T_TextValue; readonly status: T_Status; readonly paused: T_Flag; readonly worker_pinned?: T_Flag; readonly provider_update_available?: T_Available; readonly resource_wait?: T_TextValue; readonly resource_wait_kind?: T_WaitKind; readonly resource_wait_action?: T_Action; readonly next_schedule_ms?: T_Stamp };

export function decodeRow(raw: unknown): T_Row | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "startup_failed", "history_unavailable", "title", "status", "paused", "worker_pinned", "provider_update_available", "resource_wait", "resource_wait_kind", "resource_wait_action", "next_schedule_ms"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  const v_startup_failed = Object.hasOwn(raw, "startup_failed") ? decodeFlag(raw["startup_failed"]) : undefined;
  if (v_startup_failed instanceof Refusal) return refusal;
  const v_history_unavailable = Object.hasOwn(raw, "history_unavailable") ? decodeTextValue(raw["history_unavailable"]) : undefined;
  if (v_history_unavailable instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "title")) return refusal;
  const v_title = decodeTextValue(raw["title"]);
  if (v_title instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "status")) return refusal;
  const v_status = decodeStatus(raw["status"]);
  if (v_status instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "paused")) return refusal;
  const v_paused = decodeFlag(raw["paused"]);
  if (v_paused instanceof Refusal) return refusal;
  const v_worker_pinned = Object.hasOwn(raw, "worker_pinned") ? decodeFlag(raw["worker_pinned"]) : undefined;
  if (v_worker_pinned instanceof Refusal) return refusal;
  const v_provider_update_available = Object.hasOwn(raw, "provider_update_available") ? decodeAvailable(raw["provider_update_available"]) : undefined;
  if (v_provider_update_available instanceof Refusal) return refusal;
  const v_resource_wait = Object.hasOwn(raw, "resource_wait") ? decodeTextValue(raw["resource_wait"]) : undefined;
  if (v_resource_wait instanceof Refusal) return refusal;
  const v_resource_wait_kind = Object.hasOwn(raw, "resource_wait_kind") ? decodeWaitKind(raw["resource_wait_kind"]) : undefined;
  if (v_resource_wait_kind instanceof Refusal) return refusal;
  const v_resource_wait_action = Object.hasOwn(raw, "resource_wait_action") ? decodeAction(raw["resource_wait_action"]) : undefined;
  if (v_resource_wait_action instanceof Refusal) return refusal;
  const v_next_schedule_ms = Object.hasOwn(raw, "next_schedule_ms") ? decodeStamp(raw["next_schedule_ms"]) : undefined;
  if (v_next_schedule_ms instanceof Refusal) return refusal;
  return { id: v_id, ...(v_startup_failed === undefined ? {} : { startup_failed: v_startup_failed }), ...(v_history_unavailable === undefined ? {} : { history_unavailable: v_history_unavailable }), title: v_title, status: v_status, paused: v_paused, ...(v_worker_pinned === undefined ? {} : { worker_pinned: v_worker_pinned }), ...(v_provider_update_available === undefined ? {} : { provider_update_available: v_provider_update_available }), ...(v_resource_wait === undefined ? {} : { resource_wait: v_resource_wait }), ...(v_resource_wait_kind === undefined ? {} : { resource_wait_kind: v_resource_wait_kind }), ...(v_resource_wait_action === undefined ? {} : { resource_wait_action: v_resource_wait_action }), ...(v_next_schedule_ms === undefined ? {} : { next_schedule_ms: v_next_schedule_ms }) };
}

export type T_Rows = readonly T_Row[];

export function decodeRows(raw: unknown): T_Rows | Refusal {
  if (!array(raw) || raw.length > 8192) return refusal;
  const values = new Array<T_Row>();
  for (const item of raw) {
    const value = decodeRow(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Schedules = readonly T_Stamp[];

export function decodeSchedules(raw: unknown): T_Schedules | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Stamp>();
  for (const item of raw) {
    const value = decodeStamp(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Session = { readonly id: T_Id; readonly title: T_TextValue; readonly status: T_Status; readonly pinned: T_Flag; readonly failed: T_Flag; readonly paused: T_Flag; readonly schedules: T_Schedules; readonly history?: T_TextValue; readonly left_out_reason?: T_TextValue; readonly resource_wait?: T_TextValue; readonly resource_wait_kind?: T_WaitKind; readonly resource_wait_action?: T_Action; readonly last?: T_Lifecycle; readonly generation: T_Id; readonly updating: T_Flag; readonly offer?: T_Offer };

export function decodeSession(raw: unknown): T_Session | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "title", "status", "pinned", "failed", "paused", "schedules", "history", "left_out_reason", "resource_wait", "resource_wait_kind", "resource_wait_action", "last", "generation", "updating", "offer"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "title")) return refusal;
  const v_title = decodeTextValue(raw["title"]);
  if (v_title instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "status")) return refusal;
  const v_status = decodeStatus(raw["status"]);
  if (v_status instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "pinned")) return refusal;
  const v_pinned = decodeFlag(raw["pinned"]);
  if (v_pinned instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "failed")) return refusal;
  const v_failed = decodeFlag(raw["failed"]);
  if (v_failed instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "paused")) return refusal;
  const v_paused = decodeFlag(raw["paused"]);
  if (v_paused instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "schedules")) return refusal;
  const v_schedules = decodeSchedules(raw["schedules"]);
  if (v_schedules instanceof Refusal) return refusal;
  const v_history = Object.hasOwn(raw, "history") ? decodeTextValue(raw["history"]) : undefined;
  if (v_history instanceof Refusal) return refusal;
  const v_left_out_reason = Object.hasOwn(raw, "left_out_reason") ? decodeTextValue(raw["left_out_reason"]) : undefined;
  if (v_left_out_reason instanceof Refusal) return refusal;
  const v_resource_wait = Object.hasOwn(raw, "resource_wait") ? decodeTextValue(raw["resource_wait"]) : undefined;
  if (v_resource_wait instanceof Refusal) return refusal;
  const v_resource_wait_kind = Object.hasOwn(raw, "resource_wait_kind") ? decodeWaitKind(raw["resource_wait_kind"]) : undefined;
  if (v_resource_wait_kind instanceof Refusal) return refusal;
  const v_resource_wait_action = Object.hasOwn(raw, "resource_wait_action") ? decodeAction(raw["resource_wait_action"]) : undefined;
  if (v_resource_wait_action instanceof Refusal) return refusal;
  const v_last = Object.hasOwn(raw, "last") ? decodeLifecycle(raw["last"]) : undefined;
  if (v_last instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "generation")) return refusal;
  const v_generation = decodeId(raw["generation"]);
  if (v_generation instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "updating")) return refusal;
  const v_updating = decodeFlag(raw["updating"]);
  if (v_updating instanceof Refusal) return refusal;
  const v_offer = Object.hasOwn(raw, "offer") ? decodeOffer(raw["offer"]) : undefined;
  if (v_offer instanceof Refusal) return refusal;
  return { id: v_id, title: v_title, status: v_status, pinned: v_pinned, failed: v_failed, paused: v_paused, schedules: v_schedules, ...(v_history === undefined ? {} : { history: v_history }), ...(v_left_out_reason === undefined ? {} : { left_out_reason: v_left_out_reason }), ...(v_resource_wait === undefined ? {} : { resource_wait: v_resource_wait }), ...(v_resource_wait_kind === undefined ? {} : { resource_wait_kind: v_resource_wait_kind }), ...(v_resource_wait_action === undefined ? {} : { resource_wait_action: v_resource_wait_action }), ...(v_last === undefined ? {} : { last: v_last }), generation: v_generation, updating: v_updating, ...(v_offer === undefined ? {} : { offer: v_offer }) };
}

export type T_Sessions = readonly T_Session[];

export function decodeSessions(raw: unknown): T_Sessions | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Session>();
  for (const item of raw) {
    const value = decodeSession(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Stamp = number & { readonly [brand]: "SessionList.Stamp" };

export function isStamp(raw: unknown): raw is T_Stamp {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= -9007199254740991 && raw <= 9007199254740991;
}
export function makeStamp(raw: unknown): T_Stamp | Refusal {
  return isStamp(raw) ? raw : refusal;
}

export function decodeStamp(raw: unknown): T_Stamp | Refusal {
  return makeStamp(raw);
}

export type T_Status = "starting" | "running" | "busy" | "exited" | "crashed" | "interrupted";

export function decodeStatus(raw: unknown): T_Status | Refusal {
  return raw === "starting" || raw === "running" || raw === "busy" || raw === "exited" || raw === "crashed" || raw === "interrupted" ? raw : refusal;
}

export type T_TextValue = string & { readonly [brand]: "SessionList.TextValue" };

export function isTextValue(raw: unknown): raw is T_TextValue {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 1048576;
}
export function makeTextValue(raw: unknown): T_TextValue | Refusal {
  return isTextValue(raw) ? raw : refusal;
}

export function decodeTextValue(raw: unknown): T_TextValue | Refusal {
  return makeTextValue(raw);
}

export type T_Time = number & { readonly [brand]: "SessionList.Time" };

export function isTime(raw: unknown): raw is T_Time {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeTime(raw: unknown): T_Time | Refusal {
  return isTime(raw) ? raw : refusal;
}

export function decodeTime(raw: unknown): T_Time | Refusal {
  return makeTime(raw);
}

export type T_WaitKind = "start_turn" | "transient" | "stopped";

export function decodeWaitKind(raw: unknown): T_WaitKind | Refusal {
  return raw === "start_turn" || raw === "transient" || raw === "stopped" ? raw : refusal;
}
