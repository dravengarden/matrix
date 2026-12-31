// Generated from contract.tsp. Do not edit.
export class Refusal {
  readonly refused: true = true;
  readonly field: string;
  readonly rule: string;
  readonly value: unknown;
  constructor(field: string = "", rule: string = "invalid type", value?: unknown) {
    this.field = field;
    this.rule = rule;
    this.value = value;
  }
  at(field: string): Refusal {
    return new Refusal(field + (this.field === "" ? "" : "." + this.field), this.rule, this.value);
  }
}
export const refusal: Refusal = new Refusal();
export function record(raw: unknown): raw is Readonly<Record<string, unknown>> {
  return typeof raw === "object" && raw !== null && !Array.isArray(raw)
    && (Object.getPrototypeOf(raw) === Object.prototype || Object.getPrototypeOf(raw) === null);
}

export function array(raw: unknown): raw is readonly unknown[] { return Array.isArray(raw); }

export declare const brand: unique symbol;

export type T_LogoutTag = "logout";

export function decodeLogoutTag(raw: unknown): T_LogoutTag | Refusal {
  return raw === "logout" ? raw : refusal;
}

export type T_Id = string & { readonly [brand]: "Account.Id" };

export function isId(raw: unknown): raw is T_Id {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 128 && "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".includes(c));
}
export function makeId(raw: unknown): T_Id | Refusal {
  return isId(raw) ? raw : new Refusal("", "Id", raw);
}

export function decodeId(raw: unknown): T_Id | Refusal {
  return makeId(raw);
}

export type T_Count = number & { readonly [brand]: "Account.Count" };

export function isCount(raw: unknown): raw is T_Count {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeCount(raw: unknown): T_Count | Refusal {
  return isCount(raw) ? raw : new Refusal("", "Count", raw);
}

export function decodeCount(raw: unknown): T_Count | Refusal {
  return makeCount(raw);
}

export type T_Logout = { readonly tag: T_LogoutTag; readonly operation: T_Id; readonly generation: T_Count };

export function decodeLogout(raw: unknown): T_Logout | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "generation"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeLogoutTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "generation")) return new Refusal("generation", "required");
  const v_generation = decodeCount(raw["generation"]);
  if (v_generation instanceof Refusal) return v_generation.at("generation");
  return { tag: v_tag, operation: v_operation, generation: v_generation };
}

export type T_StatusTag = "status";

export function decodeStatusTag(raw: unknown): T_StatusTag | Refusal {
  return raw === "status" ? raw : refusal;
}

export type T_AccountStatus = { readonly tag: T_StatusTag };

export function decodeAccountStatus(raw: unknown): T_AccountStatus | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeStatusTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  return { tag: v_tag };
}

export type T_OpenTag = "open";

export function decodeOpenTag(raw: unknown): T_OpenTag | Refusal {
  return raw === "open" ? raw : refusal;
}

export type T_Detail = string & { readonly [brand]: "Account.Detail" };

export function isDetail(raw: unknown): raw is T_Detail {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 512;
}
export function makeDetail(raw: unknown): T_Detail | Refusal {
  return isDetail(raw) ? raw : new Refusal("", "Detail", raw);
}

export function decodeDetail(raw: unknown): T_Detail | Refusal {
  return makeDetail(raw);
}

export type T_OpenAccount = { readonly tag: T_OpenTag; readonly number: T_Count; readonly approval: T_Detail };

export function decodeOpenAccount(raw: unknown): T_OpenAccount | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "number", "approval"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeOpenTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "number")) return new Refusal("number", "required");
  const v_number = decodeCount(raw["number"]);
  if (v_number instanceof Refusal) return v_number.at("number");
  if (!Object.hasOwn(raw, "approval")) return new Refusal("approval", "required");
  const v_approval = decodeDetail(raw["approval"]);
  if (v_approval instanceof Refusal) return v_approval.at("approval");
  return { tag: v_tag, number: v_number, approval: v_approval };
}

export type T_AdoptTag = "adopt";

export function decodeAdoptTag(raw: unknown): T_AdoptTag | Refusal {
  return raw === "adopt" ? raw : refusal;
}

export type T_AdoptLogin = { readonly tag: T_AdoptTag; readonly account_id: T_Id; readonly generation: T_Count; readonly request_id: T_Id };

export function decodeAdoptLogin(raw: unknown): T_AdoptLogin | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "account_id", "generation", "request_id"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeAdoptTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "account_id")) return new Refusal("account_id", "required");
  const v_account_id = decodeId(raw["account_id"]);
  if (v_account_id instanceof Refusal) return v_account_id.at("account_id");
  if (!Object.hasOwn(raw, "generation")) return new Refusal("generation", "required");
  const v_generation = decodeCount(raw["generation"]);
  if (v_generation instanceof Refusal) return v_generation.at("generation");
  if (!Object.hasOwn(raw, "request_id")) return new Refusal("request_id", "required");
  const v_request_id = decodeId(raw["request_id"]);
  if (v_request_id instanceof Refusal) return v_request_id.at("request_id");
  return { tag: v_tag, account_id: v_account_id, generation: v_generation, request_id: v_request_id };
}

export type T_BeginTag = "begin_login";

export function decodeBeginTag(raw: unknown): T_BeginTag | Refusal {
  return raw === "begin_login" ? raw : refusal;
}

export type T_BeginLogin = { readonly tag: T_BeginTag; readonly operation: T_Id };

export function decodeBeginLogin(raw: unknown): T_BeginLogin | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeBeginTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  return { tag: v_tag, operation: v_operation };
}

export type T_QueryTag = "login_status";

export function decodeQueryTag(raw: unknown): T_QueryTag | Refusal {
  return raw === "login_status" ? raw : refusal;
}

export type T_LoginStatus = { readonly tag: T_QueryTag; readonly request_id?: T_Id };

export function decodeLoginStatus(raw: unknown): T_LoginStatus | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "request_id"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeQueryTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  const v_request_id = Object.hasOwn(raw, "request_id") ? decodeId(raw["request_id"]) : undefined;
  if (v_request_id instanceof Refusal) return v_request_id.at("request_id");
  return { tag: v_tag, ...(v_request_id === undefined ? {} : { request_id: v_request_id }) };
}

export type T_CancelTag = "cancel_login";

export function decodeCancelTag(raw: unknown): T_CancelTag | Refusal {
  return raw === "cancel_login" ? raw : refusal;
}

export type T_CancelLogin = { readonly tag: T_CancelTag; readonly request_id: T_Id };

export function decodeCancelLogin(raw: unknown): T_CancelLogin | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "request_id"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeCancelTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "request_id")) return new Refusal("request_id", "required");
  const v_request_id = decodeId(raw["request_id"]);
  if (v_request_id instanceof Refusal) return v_request_id.at("request_id");
  return { tag: v_tag, request_id: v_request_id };
}

export type T_CodeTag = "submit_login_code";

export function decodeCodeTag(raw: unknown): T_CodeTag | Refusal {
  return raw === "submit_login_code" ? raw : refusal;
}

export type T_LoginCode = string & { readonly [brand]: "Account.LoginCode" };

export function isLoginCode(raw: unknown): raw is T_LoginCode {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 4096;
}
export function makeLoginCode(raw: unknown): T_LoginCode | Refusal {
  return isLoginCode(raw) ? raw : new Refusal("", "LoginCode", raw);
}

export function decodeLoginCode(raw: unknown): T_LoginCode | Refusal {
  return makeLoginCode(raw);
}

export type T_SubmitLoginCode = { readonly tag: T_CodeTag; readonly request_id: T_Id; readonly code: T_LoginCode };

export function decodeSubmitLoginCode(raw: unknown): T_SubmitLoginCode | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "request_id", "code"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeCodeTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "request_id")) return new Refusal("request_id", "required");
  const v_request_id = decodeId(raw["request_id"]);
  if (v_request_id instanceof Refusal) return v_request_id.at("request_id");
  if (!Object.hasOwn(raw, "code")) return new Refusal("code", "required");
  const v_code = decodeLoginCode(raw["code"]);
  if (v_code instanceof Refusal) return v_code.at("code");
  return { tag: v_tag, request_id: v_request_id, code: v_code };
}

export type T_ReleaseTag = "release";

export function decodeReleaseTag(raw: unknown): T_ReleaseTag | Refusal {
  return raw === "release" ? raw : refusal;
}

export type T_Body = string & { readonly [brand]: "Account.Body" };

export function isBody(raw: unknown): raw is T_Body {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 8192;
}
export function makeBody(raw: unknown): T_Body | Refusal {
  return isBody(raw) ? raw : new Refusal("", "Body", raw);
}

export function decodeBody(raw: unknown): T_Body | Refusal {
  return makeBody(raw);
}

export type T_ReleaseHold = { readonly tag: T_ReleaseTag; readonly id: T_Id; readonly reason: T_Body };

export function decodeReleaseHold(raw: unknown): T_ReleaseHold | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "id", "reason"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeReleaseTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeBody(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { tag: v_tag, id: v_id, reason: v_reason };
}

export type T_HandoverTag = "handover";

export function decodeHandoverTag(raw: unknown): T_HandoverTag | Refusal {
  return raw === "handover" ? raw : refusal;
}

export type T_StepJson = string & { readonly [brand]: "Account.StepJson" };

export function isStepJson(raw: unknown): raw is T_StepJson {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 60000;
}
export function makeStepJson(raw: unknown): T_StepJson | Refusal {
  return isStepJson(raw) ? raw : new Refusal("", "StepJson", raw);
}

export function decodeStepJson(raw: unknown): T_StepJson | Refusal {
  return makeStepJson(raw);
}

export type T_Handover = { readonly tag: T_HandoverTag; readonly number: T_Count; readonly step: T_StepJson };

export function decodeHandover(raw: unknown): T_Handover | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "number", "step"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeHandoverTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "number")) return new Refusal("number", "required");
  const v_number = decodeCount(raw["number"]);
  if (v_number instanceof Refusal) return v_number.at("number");
  if (!Object.hasOwn(raw, "step")) return new Refusal("step", "required");
  const v_step = decodeStepJson(raw["step"]);
  if (v_step instanceof Refusal) return v_step.at("step");
  return { tag: v_tag, number: v_number, step: v_step };
}

export type T_BrakeSeenTag = "brake_seen";

export function decodeBrakeSeenTag(raw: unknown): T_BrakeSeenTag | Refusal {
  return raw === "brake_seen" ? raw : refusal;
}

export type T_BrakeSeen = { readonly tag: T_BrakeSeenTag };

export function decodeBrakeSeen(raw: unknown): T_BrakeSeen | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeBrakeSeenTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  return { tag: v_tag };
}

export type T_AccountCommand = T_Logout | T_AccountStatus | T_OpenAccount | T_AdoptLogin | T_BeginLogin | T_LoginStatus | T_CancelLogin | T_SubmitLoginCode | T_ReleaseHold | T_Handover | T_BrakeSeen;

export function decodeAccountCommand(raw: unknown): T_AccountCommand | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "logout": return decodeLogout(raw);
    case "status": return decodeAccountStatus(raw);
    case "open": return decodeOpenAccount(raw);
    case "adopt": return decodeAdoptLogin(raw);
    case "begin_login": return decodeBeginLogin(raw);
    case "login_status": return decodeLoginStatus(raw);
    case "cancel_login": return decodeCancelLogin(raw);
    case "submit_login_code": return decodeSubmitLoginCode(raw);
    case "release": return decodeReleaseHold(raw);
    case "handover": return decodeHandover(raw);
    case "brake_seen": return decodeBrakeSeen(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_AccountHold = { readonly id: T_Id; readonly reason: T_Body; readonly releasable: T_Flag; readonly group?: T_Body };

export function decodeAccountHold(raw: unknown): T_AccountHold | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "reason", "releasable", "group"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeBody(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  if (!Object.hasOwn(raw, "releasable")) return new Refusal("releasable", "required");
  const v_releasable = decodeFlag(raw["releasable"]);
  if (v_releasable instanceof Refusal) return v_releasable.at("releasable");
  const v_group = Object.hasOwn(raw, "group") ? decodeBody(raw["group"]) : undefined;
  if (v_group instanceof Refusal) return v_group.at("group");
  return { id: v_id, reason: v_reason, releasable: v_releasable, ...(v_group === undefined ? {} : { group: v_group }) };
}

export type T_Percentage = number & { readonly [brand]: "Account.Percentage" };

export function isPercentage(raw: unknown): raw is T_Percentage {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 100;
}
export function makePercentage(raw: unknown): T_Percentage | Refusal {
  return isPercentage(raw) ? raw : new Refusal("", "Percentage", raw);
}

export function decodePercentage(raw: unknown): T_Percentage | Refusal {
  return makePercentage(raw);
}

export type T_Meter = { readonly used: T_Percentage; readonly reset?: T_Count };

export function decodeMeter(raw: unknown): T_Meter | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["used", "reset"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "used")) return new Refusal("used", "required");
  const v_used = decodePercentage(raw["used"]);
  if (v_used instanceof Refusal) return v_used.at("used");
  const v_reset = Object.hasOwn(raw, "reset") ? decodeCount(raw["reset"]) : undefined;
  if (v_reset instanceof Refusal) return v_reset.at("reset");
  return { used: v_used, ...(v_reset === undefined ? {} : { reset: v_reset }) };
}

export type T_Limit = { readonly id: T_Id; readonly name: T_Detail; readonly used: T_Percentage; readonly reset?: T_Count; readonly minutes?: T_Count };

export function decodeLimit(raw: unknown): T_Limit | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "name", "used", "reset", "minutes"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "name")) return new Refusal("name", "required");
  const v_name = decodeDetail(raw["name"]);
  if (v_name instanceof Refusal) return v_name.at("name");
  if (!Object.hasOwn(raw, "used")) return new Refusal("used", "required");
  const v_used = decodePercentage(raw["used"]);
  if (v_used instanceof Refusal) return v_used.at("used");
  const v_reset = Object.hasOwn(raw, "reset") ? decodeCount(raw["reset"]) : undefined;
  if (v_reset instanceof Refusal) return v_reset.at("reset");
  const v_minutes = Object.hasOwn(raw, "minutes") ? decodeCount(raw["minutes"]) : undefined;
  if (v_minutes instanceof Refusal) return v_minutes.at("minutes");
  return { id: v_id, name: v_name, used: v_used, ...(v_reset === undefined ? {} : { reset: v_reset }), ...(v_minutes === undefined ? {} : { minutes: v_minutes }) };
}

export type T_Limits = readonly T_Limit[];

export function decodeLimits(raw: unknown): T_Limits | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 64) return new Refusal("", "length <= 64", raw.length);
  const values = new Array<T_Limit>();
  for (const item of raw) {
    const value = decodeLimit(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Quota = { readonly read_ms: T_Count; readonly short?: T_Meter; readonly week?: T_Meter; readonly limits?: T_Limits };

export function decodeQuota(raw: unknown): T_Quota | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["read_ms", "short", "week", "limits"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "read_ms")) return new Refusal("read_ms", "required");
  const v_read_ms = decodeCount(raw["read_ms"]);
  if (v_read_ms instanceof Refusal) return v_read_ms.at("read_ms");
  const v_short = Object.hasOwn(raw, "short") ? decodeMeter(raw["short"]) : undefined;
  if (v_short instanceof Refusal) return v_short.at("short");
  const v_week = Object.hasOwn(raw, "week") ? decodeMeter(raw["week"]) : undefined;
  if (v_week instanceof Refusal) return v_week.at("week");
  const v_limits = Object.hasOwn(raw, "limits") ? decodeLimits(raw["limits"]) : undefined;
  if (v_limits instanceof Refusal) return v_limits.at("limits");
  return { read_ms: v_read_ms, ...(v_short === undefined ? {} : { short: v_short }), ...(v_week === undefined ? {} : { week: v_week }), ...(v_limits === undefined ? {} : { limits: v_limits }) };
}

export type T_QuotaRefresh = { readonly last_ms: T_Count; readonly next_ms: T_Count; readonly busy: T_Flag; readonly failed?: T_Id };

export function decodeQuotaRefresh(raw: unknown): T_QuotaRefresh | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["last_ms", "next_ms", "busy", "failed"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "last_ms")) return new Refusal("last_ms", "required");
  const v_last_ms = decodeCount(raw["last_ms"]);
  if (v_last_ms instanceof Refusal) return v_last_ms.at("last_ms");
  if (!Object.hasOwn(raw, "next_ms")) return new Refusal("next_ms", "required");
  const v_next_ms = decodeCount(raw["next_ms"]);
  if (v_next_ms instanceof Refusal) return v_next_ms.at("next_ms");
  if (!Object.hasOwn(raw, "busy")) return new Refusal("busy", "required");
  const v_busy = decodeFlag(raw["busy"]);
  if (v_busy instanceof Refusal) return v_busy.at("busy");
  const v_failed = Object.hasOwn(raw, "failed") ? decodeId(raw["failed"]) : undefined;
  if (v_failed instanceof Refusal) return v_failed.at("failed");
  return { last_ms: v_last_ms, next_ms: v_next_ms, busy: v_busy, ...(v_failed === undefined ? {} : { failed: v_failed }) };
}

export type T_TurnReading = { readonly read_ms: T_Count; readonly total: T_Count; readonly context_size?: T_Count; readonly input?: T_Count; readonly output?: T_Count; readonly cached?: T_Count; readonly reasoning?: T_Count };

export function decodeTurnReading(raw: unknown): T_TurnReading | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["read_ms", "total", "context_size", "input", "output", "cached", "reasoning"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "read_ms")) return new Refusal("read_ms", "required");
  const v_read_ms = decodeCount(raw["read_ms"]);
  if (v_read_ms instanceof Refusal) return v_read_ms.at("read_ms");
  if (!Object.hasOwn(raw, "total")) return new Refusal("total", "required");
  const v_total = decodeCount(raw["total"]);
  if (v_total instanceof Refusal) return v_total.at("total");
  const v_context_size = Object.hasOwn(raw, "context_size") ? decodeCount(raw["context_size"]) : undefined;
  if (v_context_size instanceof Refusal) return v_context_size.at("context_size");
  const v_input = Object.hasOwn(raw, "input") ? decodeCount(raw["input"]) : undefined;
  if (v_input instanceof Refusal) return v_input.at("input");
  const v_output = Object.hasOwn(raw, "output") ? decodeCount(raw["output"]) : undefined;
  if (v_output instanceof Refusal) return v_output.at("output");
  const v_cached = Object.hasOwn(raw, "cached") ? decodeCount(raw["cached"]) : undefined;
  if (v_cached instanceof Refusal) return v_cached.at("cached");
  const v_reasoning = Object.hasOwn(raw, "reasoning") ? decodeCount(raw["reasoning"]) : undefined;
  if (v_reasoning instanceof Refusal) return v_reasoning.at("reasoning");
  return { read_ms: v_read_ms, total: v_total, ...(v_context_size === undefined ? {} : { context_size: v_context_size }), ...(v_input === undefined ? {} : { input: v_input }), ...(v_output === undefined ? {} : { output: v_output }), ...(v_cached === undefined ? {} : { cached: v_cached }), ...(v_reasoning === undefined ? {} : { reasoning: v_reasoning }) };
}

export type T_ObservedTotals = { readonly turns: T_Count; readonly measured: T_Count; readonly hits_known: T_Count; readonly input?: T_Count; readonly output?: T_Count; readonly cached?: T_Count; readonly covered_input?: T_Count };

export function decodeObservedTotals(raw: unknown): T_ObservedTotals | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["turns", "measured", "hits_known", "input", "output", "cached", "covered_input"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "turns")) return new Refusal("turns", "required");
  const v_turns = decodeCount(raw["turns"]);
  if (v_turns instanceof Refusal) return v_turns.at("turns");
  if (!Object.hasOwn(raw, "measured")) return new Refusal("measured", "required");
  const v_measured = decodeCount(raw["measured"]);
  if (v_measured instanceof Refusal) return v_measured.at("measured");
  if (!Object.hasOwn(raw, "hits_known")) return new Refusal("hits_known", "required");
  const v_hits_known = decodeCount(raw["hits_known"]);
  if (v_hits_known instanceof Refusal) return v_hits_known.at("hits_known");
  const v_input = Object.hasOwn(raw, "input") ? decodeCount(raw["input"]) : undefined;
  if (v_input instanceof Refusal) return v_input.at("input");
  const v_output = Object.hasOwn(raw, "output") ? decodeCount(raw["output"]) : undefined;
  if (v_output instanceof Refusal) return v_output.at("output");
  const v_cached = Object.hasOwn(raw, "cached") ? decodeCount(raw["cached"]) : undefined;
  if (v_cached instanceof Refusal) return v_cached.at("cached");
  const v_covered_input = Object.hasOwn(raw, "covered_input") ? decodeCount(raw["covered_input"]) : undefined;
  if (v_covered_input instanceof Refusal) return v_covered_input.at("covered_input");
  return { turns: v_turns, measured: v_measured, hits_known: v_hits_known, ...(v_input === undefined ? {} : { input: v_input }), ...(v_output === undefined ? {} : { output: v_output }), ...(v_cached === undefined ? {} : { cached: v_cached }), ...(v_covered_input === undefined ? {} : { covered_input: v_covered_input }) };
}

export type T_ObservedWindows = { readonly at: T_Count; readonly today: T_ObservedTotals; readonly day: T_ObservedTotals; readonly week: T_ObservedTotals; readonly month: T_ObservedTotals };

export function decodeObservedWindows(raw: unknown): T_ObservedWindows | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["at", "today", "day", "week", "month"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "at")) return new Refusal("at", "required");
  const v_at = decodeCount(raw["at"]);
  if (v_at instanceof Refusal) return v_at.at("at");
  if (!Object.hasOwn(raw, "today")) return new Refusal("today", "required");
  const v_today = decodeObservedTotals(raw["today"]);
  if (v_today instanceof Refusal) return v_today.at("today");
  if (!Object.hasOwn(raw, "day")) return new Refusal("day", "required");
  const v_day = decodeObservedTotals(raw["day"]);
  if (v_day instanceof Refusal) return v_day.at("day");
  if (!Object.hasOwn(raw, "week")) return new Refusal("week", "required");
  const v_week = decodeObservedTotals(raw["week"]);
  if (v_week instanceof Refusal) return v_week.at("week");
  if (!Object.hasOwn(raw, "month")) return new Refusal("month", "required");
  const v_month = decodeObservedTotals(raw["month"]);
  if (v_month instanceof Refusal) return v_month.at("month");
  return { at: v_at, today: v_today, day: v_day, week: v_week, month: v_month };
}

export type T_AccountReading = { readonly label: T_Id; readonly since_ms?: T_Count; readonly quota?: T_Quota; readonly refresh?: T_QuotaRefresh; readonly turn?: T_TurnReading; readonly observed?: T_ObservedWindows };

export function decodeAccountReading(raw: unknown): T_AccountReading | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["label", "since_ms", "quota", "refresh", "turn", "observed"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "label")) return new Refusal("label", "required");
  const v_label = decodeId(raw["label"]);
  if (v_label instanceof Refusal) return v_label.at("label");
  const v_since_ms = Object.hasOwn(raw, "since_ms") ? decodeCount(raw["since_ms"]) : undefined;
  if (v_since_ms instanceof Refusal) return v_since_ms.at("since_ms");
  const v_quota = Object.hasOwn(raw, "quota") ? decodeQuota(raw["quota"]) : undefined;
  if (v_quota instanceof Refusal) return v_quota.at("quota");
  const v_refresh = Object.hasOwn(raw, "refresh") ? decodeQuotaRefresh(raw["refresh"]) : undefined;
  if (v_refresh instanceof Refusal) return v_refresh.at("refresh");
  const v_turn = Object.hasOwn(raw, "turn") ? decodeTurnReading(raw["turn"]) : undefined;
  if (v_turn instanceof Refusal) return v_turn.at("turn");
  const v_observed = Object.hasOwn(raw, "observed") ? decodeObservedWindows(raw["observed"]) : undefined;
  if (v_observed instanceof Refusal) return v_observed.at("observed");
  return { label: v_label, ...(v_since_ms === undefined ? {} : { since_ms: v_since_ms }), ...(v_quota === undefined ? {} : { quota: v_quota }), ...(v_refresh === undefined ? {} : { refresh: v_refresh }), ...(v_turn === undefined ? {} : { turn: v_turn }), ...(v_observed === undefined ? {} : { observed: v_observed }) };
}

export type T_LoginView = { readonly request_id: T_Id; readonly generation: T_Count; readonly state: T_Id; readonly detail?: T_Detail; readonly verification_url?: T_Body; readonly user_code?: T_Detail; readonly input_required?: T_Flag; readonly expires_at_ms: T_Count };

export function decodeLoginView(raw: unknown): T_LoginView | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["request_id", "generation", "state", "detail", "verification_url", "user_code", "input_required", "expires_at_ms"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "request_id")) return new Refusal("request_id", "required");
  const v_request_id = decodeId(raw["request_id"]);
  if (v_request_id instanceof Refusal) return v_request_id.at("request_id");
  if (!Object.hasOwn(raw, "generation")) return new Refusal("generation", "required");
  const v_generation = decodeCount(raw["generation"]);
  if (v_generation instanceof Refusal) return v_generation.at("generation");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeId(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  const v_detail = Object.hasOwn(raw, "detail") ? decodeDetail(raw["detail"]) : undefined;
  if (v_detail instanceof Refusal) return v_detail.at("detail");
  const v_verification_url = Object.hasOwn(raw, "verification_url") ? decodeBody(raw["verification_url"]) : undefined;
  if (v_verification_url instanceof Refusal) return v_verification_url.at("verification_url");
  const v_user_code = Object.hasOwn(raw, "user_code") ? decodeDetail(raw["user_code"]) : undefined;
  if (v_user_code instanceof Refusal) return v_user_code.at("user_code");
  const v_input_required = Object.hasOwn(raw, "input_required") ? decodeFlag(raw["input_required"]) : undefined;
  if (v_input_required instanceof Refusal) return v_input_required.at("input_required");
  if (!Object.hasOwn(raw, "expires_at_ms")) return new Refusal("expires_at_ms", "required");
  const v_expires_at_ms = decodeCount(raw["expires_at_ms"]);
  if (v_expires_at_ms instanceof Refusal) return v_expires_at_ms.at("expires_at_ms");
  return { request_id: v_request_id, generation: v_generation, state: v_state, ...(v_detail === undefined ? {} : { detail: v_detail }), ...(v_verification_url === undefined ? {} : { verification_url: v_verification_url }), ...(v_user_code === undefined ? {} : { user_code: v_user_code }), ...(v_input_required === undefined ? {} : { input_required: v_input_required }), expires_at_ms: v_expires_at_ms };
}

export type T_Holds = readonly T_AccountHold[];

export function decodeHolds(raw: unknown): T_Holds | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 1024) return new Refusal("", "length <= 1024", raw.length);
  const values = new Array<T_AccountHold>();
  for (const item of raw) {
    const value = decodeAccountHold(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_AccountView = { readonly login?: T_LoginView; readonly owner: T_Id; readonly handover?: T_Count; readonly import_gate?: T_Id; readonly login_confirmed: T_Flag; readonly brake_unseen: T_Flag; readonly holds: T_Holds };

export function decodeAccountView(raw: unknown): T_AccountView | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["login", "owner", "handover", "import_gate", "login_confirmed", "brake_unseen", "holds"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_login = Object.hasOwn(raw, "login") ? decodeLoginView(raw["login"]) : undefined;
  if (v_login instanceof Refusal) return v_login.at("login");
  if (!Object.hasOwn(raw, "owner")) return new Refusal("owner", "required");
  const v_owner = decodeId(raw["owner"]);
  if (v_owner instanceof Refusal) return v_owner.at("owner");
  const v_handover = Object.hasOwn(raw, "handover") ? decodeCount(raw["handover"]) : undefined;
  if (v_handover instanceof Refusal) return v_handover.at("handover");
  const v_import_gate = Object.hasOwn(raw, "import_gate") ? decodeId(raw["import_gate"]) : undefined;
  if (v_import_gate instanceof Refusal) return v_import_gate.at("import_gate");
  if (!Object.hasOwn(raw, "login_confirmed")) return new Refusal("login_confirmed", "required");
  const v_login_confirmed = decodeFlag(raw["login_confirmed"]);
  if (v_login_confirmed instanceof Refusal) return v_login_confirmed.at("login_confirmed");
  if (!Object.hasOwn(raw, "brake_unseen")) return new Refusal("brake_unseen", "required");
  const v_brake_unseen = decodeFlag(raw["brake_unseen"]);
  if (v_brake_unseen instanceof Refusal) return v_brake_unseen.at("brake_unseen");
  if (!Object.hasOwn(raw, "holds")) return new Refusal("holds", "required");
  const v_holds = decodeHolds(raw["holds"]);
  if (v_holds instanceof Refusal) return v_holds.at("holds");
  return { ...(v_login === undefined ? {} : { login: v_login }), owner: v_owner, ...(v_handover === undefined ? {} : { handover: v_handover }), ...(v_import_gate === undefined ? {} : { import_gate: v_import_gate }), login_confirmed: v_login_confirmed, brake_unseen: v_brake_unseen, holds: v_holds };
}

export type T_Holders = readonly T_Id[];

export function decodeHolders(raw: unknown): T_Holders | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 65536) return new Refusal("", "length <= 65536", raw.length);
  const values = new Array<T_Id>();
  for (const item of raw) {
    const value = decodeId(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_CapacityRow = { readonly label: T_Id; readonly machine: T_Id; readonly maximum: T_Count; readonly holders: T_Holders };

export function decodeCapacityRow(raw: unknown): T_CapacityRow | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["label", "machine", "maximum", "holders"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "label")) return new Refusal("label", "required");
  const v_label = decodeId(raw["label"]);
  if (v_label instanceof Refusal) return v_label.at("label");
  if (!Object.hasOwn(raw, "machine")) return new Refusal("machine", "required");
  const v_machine = decodeId(raw["machine"]);
  if (v_machine instanceof Refusal) return v_machine.at("machine");
  if (!Object.hasOwn(raw, "maximum")) return new Refusal("maximum", "required");
  const v_maximum = decodeCount(raw["maximum"]);
  if (v_maximum instanceof Refusal) return v_maximum.at("maximum");
  if (!Object.hasOwn(raw, "holders")) return new Refusal("holders", "required");
  const v_holders = decodeHolders(raw["holders"]);
  if (v_holders instanceof Refusal) return v_holders.at("holders");
  return { label: v_label, machine: v_machine, maximum: v_maximum, holders: v_holders };
}

export type T_CapacityRows = readonly T_CapacityRow[];

export function decodeCapacityRows(raw: unknown): T_CapacityRows | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 1024) return new Refusal("", "length <= 1024", raw.length);
  const values = new Array<T_CapacityRow>();
  for (const item of raw) {
    const value = decodeCapacityRow(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Contract = { readonly command: T_AccountCommand; readonly state: T_AccountView };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["command", "state"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "command")) return new Refusal("command", "required");
  const v_command = decodeAccountCommand(raw["command"]);
  if (v_command instanceof Refusal) return v_command.at("command");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeAccountView(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  return { command: v_command, state: v_state };
}

export type T_ExperimentRegistry = { readonly enabled: T_Flag; readonly total: T_Count };

export function decodeExperimentRegistry(raw: unknown): T_ExperimentRegistry | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["enabled", "total"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "enabled")) return new Refusal("enabled", "required");
  const v_enabled = decodeFlag(raw["enabled"]);
  if (v_enabled instanceof Refusal) return v_enabled.at("enabled");
  if (!Object.hasOwn(raw, "total")) return new Refusal("total", "required");
  const v_total = decodeCount(raw["total"]);
  if (v_total instanceof Refusal) return v_total.at("total");
  return { enabled: v_enabled, total: v_total };
}

export type T_ExtensionInstall = { readonly operation_id: T_Id; readonly version: T_Detail; readonly digest: T_Id };

export function decodeExtensionInstall(raw: unknown): T_ExtensionInstall | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["operation_id", "version", "digest"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "operation_id")) return new Refusal("operation_id", "required");
  const v_operation_id = decodeId(raw["operation_id"]);
  if (v_operation_id instanceof Refusal) return v_operation_id.at("operation_id");
  if (!Object.hasOwn(raw, "version")) return new Refusal("version", "required");
  const v_version = decodeDetail(raw["version"]);
  if (v_version instanceof Refusal) return v_version.at("version");
  if (!Object.hasOwn(raw, "digest")) return new Refusal("digest", "required");
  const v_digest = decodeId(raw["digest"]);
  if (v_digest instanceof Refusal) return v_digest.at("digest");
  return { operation_id: v_operation_id, version: v_version, digest: v_digest };
}

export type T_ExtensionRemoval = { readonly plan_id: T_Id; readonly confirm_active_sessions: T_Flag };

export function decodeExtensionRemoval(raw: unknown): T_ExtensionRemoval | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["plan_id", "confirm_active_sessions"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "plan_id")) return new Refusal("plan_id", "required");
  const v_plan_id = decodeId(raw["plan_id"]);
  if (v_plan_id instanceof Refusal) return v_plan_id.at("plan_id");
  if (!Object.hasOwn(raw, "confirm_active_sessions")) return new Refusal("confirm_active_sessions", "required");
  const v_confirm_active_sessions = decodeFlag(raw["confirm_active_sessions"]);
  if (v_confirm_active_sessions instanceof Refusal) return v_confirm_active_sessions.at("confirm_active_sessions");
  return { plan_id: v_plan_id, confirm_active_sessions: v_confirm_active_sessions };
}

export type T_ExtensionAction = { readonly target: T_Id; readonly install?: T_ExtensionInstall; readonly removal?: T_ExtensionRemoval };

export function decodeExtensionAction(raw: unknown): T_ExtensionAction | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["target", "install", "removal"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "target")) return new Refusal("target", "required");
  const v_target = decodeId(raw["target"]);
  if (v_target instanceof Refusal) return v_target.at("target");
  const v_install = Object.hasOwn(raw, "install") ? decodeExtensionInstall(raw["install"]) : undefined;
  if (v_install instanceof Refusal) return v_install.at("install");
  const v_removal = Object.hasOwn(raw, "removal") ? decodeExtensionRemoval(raw["removal"]) : undefined;
  if (v_removal instanceof Refusal) return v_removal.at("removal");
  return { target: v_target, ...(v_install === undefined ? {} : { install: v_install }), ...(v_removal === undefined ? {} : { removal: v_removal }) };
}
