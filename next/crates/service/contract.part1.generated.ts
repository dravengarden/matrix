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

export type T_AcceptedTag = "accepted";

export function decodeAcceptedTag(raw: unknown): T_AcceptedTag | Refusal {
  return raw === "accepted" ? raw : refusal;
}

export type T_Id = string & { readonly [brand]: "Service.Id" };

export function isId(raw: unknown): raw is T_Id {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 128 && "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".includes(c));
}
export function makeId(raw: unknown): T_Id | Refusal {
  return isId(raw) ? raw : new Refusal("", "Id", raw);
}

export function decodeId(raw: unknown): T_Id | Refusal {
  return makeId(raw);
}

export type T_ReadyTag = "ready";

export function decodeReadyTag(raw: unknown): T_ReadyTag | Refusal {
  return raw === "ready" ? raw : refusal;
}

export type T_Ready = { readonly tag: T_ReadyTag };

export function decodeReady(raw: unknown): T_Ready | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeReadyTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  return { tag: v_tag };
}

export type T_UnknownTag = "unknown";

export function decodeUnknownTag(raw: unknown): T_UnknownTag | Refusal {
  return raw === "unknown" ? raw : refusal;
}

export type T_Detail = string & { readonly [brand]: "Service.Detail" };

export function isDetail(raw: unknown): raw is T_Detail {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 512;
}
export function makeDetail(raw: unknown): T_Detail | Refusal {
  return isDetail(raw) ? raw : new Refusal("", "Detail", raw);
}

export function decodeDetail(raw: unknown): T_Detail | Refusal {
  return makeDetail(raw);
}

export type T_Unknown = { readonly tag: T_UnknownTag; readonly attempt_id: T_Id; readonly link: T_Detail; readonly reason?: T_Detail };

export function decodeUnknown(raw: unknown): T_Unknown | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "attempt_id", "link", "reason"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeUnknownTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeId(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  if (!Object.hasOwn(raw, "link")) return new Refusal("link", "required");
  const v_link = decodeDetail(raw["link"]);
  if (v_link instanceof Refusal) return v_link.at("link");
  const v_reason = Object.hasOwn(raw, "reason") ? decodeDetail(raw["reason"]) : undefined;
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { tag: v_tag, attempt_id: v_attempt_id, link: v_link, ...(v_reason === undefined ? {} : { reason: v_reason }) };
}

export type T_HeldTag = "held";

export function decodeHeldTag(raw: unknown): T_HeldTag | Refusal {
  return raw === "held" ? raw : refusal;
}

export type T_HeldReason = string & { readonly [brand]: "Service.HeldReason" };

export function isHeldReason(raw: unknown): raw is T_HeldReason {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 512;
}
export function makeHeldReason(raw: unknown): T_HeldReason | Refusal {
  return isHeldReason(raw) ? raw : new Refusal("", "HeldReason", raw);
}

export function decodeHeldReason(raw: unknown): T_HeldReason | Refusal {
  return makeHeldReason(raw);
}

export type T_Held = { readonly tag: T_HeldTag; readonly reason: T_HeldReason };

export function decodeHeld(raw: unknown): T_Held | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "reason"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeHeldTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeHeldReason(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { tag: v_tag, reason: v_reason };
}

export type T_PendingTag = "waiting";

export function decodePendingTag(raw: unknown): T_PendingTag | Refusal {
  return raw === "waiting" ? raw : refusal;
}

export type T_Pending = { readonly tag: T_PendingTag; readonly reason: T_HeldReason };

export function decodePending(raw: unknown): T_Pending | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "reason"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodePendingTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeHeldReason(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { tag: v_tag, reason: v_reason };
}

export type T_StartingTag = "starting";

export function decodeStartingTag(raw: unknown): T_StartingTag | Refusal {
  return raw === "starting" ? raw : refusal;
}

export type T_Starting = { readonly tag: T_StartingTag; readonly attempt_id: T_Id; readonly reason: T_HeldReason };

export function decodeStarting(raw: unknown): T_Starting | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "attempt_id", "reason"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeStartingTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeId(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeHeldReason(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { tag: v_tag, attempt_id: v_attempt_id, reason: v_reason };
}

export type T_RefusedTag = "refused";

export function decodeRefusedTag(raw: unknown): T_RefusedTag | Refusal {
  return raw === "refused" ? raw : refusal;
}

export type T_Refused = { readonly tag: T_RefusedTag; readonly reason: T_HeldReason };

export function decodeRefused(raw: unknown): T_Refused | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "reason"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeRefusedTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeHeldReason(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { tag: v_tag, reason: v_reason };
}

export type T_Start = T_Ready | T_Unknown | T_Held | T_Pending | T_Starting | T_Refused;

export function decodeStart(raw: unknown): T_Start | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "ready": return decodeReady(raw);
    case "unknown": return decodeUnknown(raw);
    case "held": return decodeHeld(raw);
    case "waiting": return decodePending(raw);
    case "starting": return decodeStarting(raw);
    case "refused": return decodeRefused(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_Accepted = { readonly tag: T_AcceptedTag; readonly session: T_Id; readonly operation: T_Id; readonly start?: T_Start };

export function decodeAccepted(raw: unknown): T_Accepted | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session", "operation", "start"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeAcceptedTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  const v_start = Object.hasOwn(raw, "start") ? decodeStart(raw["start"]) : undefined;
  if (v_start instanceof Refusal) return v_start.at("start");
  return { tag: v_tag, session: v_session, operation: v_operation, ...(v_start === undefined ? {} : { start: v_start }) };
}

export type T_Activity = "idle" | "busy" | "starting" | "stopping";

export function decodeActivity(raw: unknown): T_Activity | Refusal {
  return raw === "idle" || raw === "busy" || raw === "starting" || raw === "stopping" ? raw : new Refusal("", "idle | busy | starting | stopping", raw);
}

export type T_ApprovalTag = "approval";

export function decodeApprovalTag(raw: unknown): T_ApprovalTag | Refusal {
  return raw === "approval" ? raw : refusal;
}

export type T_Count = number & { readonly [brand]: "Service.Count" };

export function isCount(raw: unknown): raw is T_Count {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeCount(raw: unknown): T_Count | Refusal {
  return isCount(raw) ? raw : new Refusal("", "Count", raw);
}

export function decodeCount(raw: unknown): T_Count | Refusal {
  return makeCount(raw);
}

export type T_Body = string & { readonly [brand]: "Service.Body" };

export function isBody(raw: unknown): raw is T_Body {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 8192;
}
export function makeBody(raw: unknown): T_Body | Refusal {
  return isBody(raw) ? raw : new Refusal("", "Body", raw);
}

export function decodeBody(raw: unknown): T_Body | Refusal {
  return makeBody(raw);
}

export type T_Options = readonly T_Id[];

export function decodeOptions(raw: unknown): T_Options | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 16) return new Refusal("", "length <= 16", raw.length);
  const values = new Array<T_Id>();
  for (const item of raw) {
    const value = decodeId(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Approval = { readonly tag: T_ApprovalTag; readonly epoch: T_Count; readonly sequence: T_Count; readonly request: T_Id; readonly question: T_Body; readonly reference?: T_Detail; readonly options: T_Options };

export function decodeApproval(raw: unknown): T_Approval | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "epoch", "sequence", "request", "question", "reference", "options"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeApprovalTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "epoch")) return new Refusal("epoch", "required");
  const v_epoch = decodeCount(raw["epoch"]);
  if (v_epoch instanceof Refusal) return v_epoch.at("epoch");
  if (!Object.hasOwn(raw, "sequence")) return new Refusal("sequence", "required");
  const v_sequence = decodeCount(raw["sequence"]);
  if (v_sequence instanceof Refusal) return v_sequence.at("sequence");
  if (!Object.hasOwn(raw, "request")) return new Refusal("request", "required");
  const v_request = decodeId(raw["request"]);
  if (v_request instanceof Refusal) return v_request.at("request");
  if (!Object.hasOwn(raw, "question")) return new Refusal("question", "required");
  const v_question = decodeBody(raw["question"]);
  if (v_question instanceof Refusal) return v_question.at("question");
  const v_reference = Object.hasOwn(raw, "reference") ? decodeDetail(raw["reference"]) : undefined;
  if (v_reference instanceof Refusal) return v_reference.at("reference");
  if (!Object.hasOwn(raw, "options")) return new Refusal("options", "required");
  const v_options = decodeOptions(raw["options"]);
  if (v_options instanceof Refusal) return v_options.at("options");
  return { tag: v_tag, epoch: v_epoch, sequence: v_sequence, request: v_request, question: v_question, ...(v_reference === undefined ? {} : { reference: v_reference }), options: v_options };
}

export type T_ApproveTag = "approve";

export function decodeApproveTag(raw: unknown): T_ApproveTag | Refusal {
  return raw === "approve" ? raw : refusal;
}

export type T_Approve = { readonly tag: T_ApproveTag; readonly operation: T_Id; readonly session: T_Id; readonly epoch: T_Count; readonly sequence: T_Count; readonly request: T_Id; readonly option: T_Id };

export function decodeApprove(raw: unknown): T_Approve | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "epoch", "sequence", "request", "option"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeApproveTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "epoch")) return new Refusal("epoch", "required");
  const v_epoch = decodeCount(raw["epoch"]);
  if (v_epoch instanceof Refusal) return v_epoch.at("epoch");
  if (!Object.hasOwn(raw, "sequence")) return new Refusal("sequence", "required");
  const v_sequence = decodeCount(raw["sequence"]);
  if (v_sequence instanceof Refusal) return v_sequence.at("sequence");
  if (!Object.hasOwn(raw, "request")) return new Refusal("request", "required");
  const v_request = decodeId(raw["request"]);
  if (v_request instanceof Refusal) return v_request.at("request");
  if (!Object.hasOwn(raw, "option")) return new Refusal("option", "required");
  const v_option = decodeId(raw["option"]);
  if (v_option instanceof Refusal) return v_option.at("option");
  return { tag: v_tag, operation: v_operation, session: v_session, epoch: v_epoch, sequence: v_sequence, request: v_request, option: v_option };
}

export type T_CallPurpose = "task" | "review";

export function decodeCallPurpose(raw: unknown): T_CallPurpose | Refusal {
  return raw === "task" || raw === "review" ? raw : new Refusal("", "task | review", raw);
}

export type T_CallState = "open" | "finished" | "failed" | "stopped" | "unclear" | "needs_person";

export function decodeCallState(raw: unknown): T_CallState | Refusal {
  return raw === "open" || raw === "finished" || raw === "failed" || raw === "stopped" || raw === "unclear" || raw === "needs_person" ? raw : new Refusal("", "open | finished | failed | stopped | unclear | needs_person", raw);
}

export type T_CallFlag = boolean;

export function decodeCallFlag(raw: unknown): T_CallFlag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_Call = { readonly call: T_Id; readonly child: T_Id; readonly purpose: T_CallPurpose; readonly state: T_CallState; readonly reason?: T_Detail; readonly approval_waiting: T_CallFlag };

export function decodeCall(raw: unknown): T_Call | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["call", "child", "purpose", "state", "reason", "approval_waiting"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "call")) return new Refusal("call", "required");
  const v_call = decodeId(raw["call"]);
  if (v_call instanceof Refusal) return v_call.at("call");
  if (!Object.hasOwn(raw, "child")) return new Refusal("child", "required");
  const v_child = decodeId(raw["child"]);
  if (v_child instanceof Refusal) return v_child.at("child");
  if (!Object.hasOwn(raw, "purpose")) return new Refusal("purpose", "required");
  const v_purpose = decodeCallPurpose(raw["purpose"]);
  if (v_purpose instanceof Refusal) return v_purpose.at("purpose");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeCallState(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  const v_reason = Object.hasOwn(raw, "reason") ? decodeDetail(raw["reason"]) : undefined;
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  if (!Object.hasOwn(raw, "approval_waiting")) return new Refusal("approval_waiting", "required");
  const v_approval_waiting = decodeCallFlag(raw["approval_waiting"]);
  if (v_approval_waiting instanceof Refusal) return v_approval_waiting.at("approval_waiting");
  return { call: v_call, child: v_child, purpose: v_purpose, state: v_state, ...(v_reason === undefined ? {} : { reason: v_reason }), approval_waiting: v_approval_waiting };
}

export type T_CallCancel = { readonly call: T_Id };

export function decodeCallCancel(raw: unknown): T_CallCancel | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["call"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "call")) return new Refusal("call", "required");
  const v_call = decodeId(raw["call"]);
  if (v_call instanceof Refusal) return v_call.at("call");
  return { call: v_call };
}

export type T_CallContinue = { readonly call: T_Id; readonly text: T_Body };

export function decodeCallContinue(raw: unknown): T_CallContinue | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["call", "text"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "call")) return new Refusal("call", "required");
  const v_call = decodeId(raw["call"]);
  if (v_call instanceof Refusal) return v_call.at("call");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodeBody(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  return { call: v_call, text: v_text };
}

export type T_CallDomain = "calls";

export function decodeCallDomain(raw: unknown): T_CallDomain | Refusal {
  return raw === "calls" ? raw : refusal;
}

export type T_CallGet = { readonly call: T_Id };

export function decodeCallGet(raw: unknown): T_CallGet | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["call"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "call")) return new Refusal("call", "required");
  const v_call = decodeId(raw["call"]);
  if (v_call instanceof Refusal) return v_call.at("call");
  return { call: v_call };
}

export type T_CallList = { readonly after?: T_Count };

export function decodeCallList(raw: unknown): T_CallList | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["after"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_after = Object.hasOwn(raw, "after") ? decodeCount(raw["after"]) : undefined;
  if (v_after instanceof Refusal) return v_after.at("after");
  return { ...(v_after === undefined ? {} : { after: v_after }) };
}

export type T_CallNotice = "none" | "owed" | "queued" | "dropped";

export function decodeCallNotice(raw: unknown): T_CallNotice | Refusal {
  return raw === "none" || raw === "owed" || raw === "queued" || raw === "dropped" ? raw : new Refusal("", "none | owed | queued | dropped", raw);
}

export type T_CallOrigin = { readonly call: T_Id; readonly child: T_Id };

export function decodeCallOrigin(raw: unknown): T_CallOrigin | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["call", "child"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "call")) return new Refusal("call", "required");
  const v_call = decodeId(raw["call"]);
  if (v_call instanceof Refusal) return v_call.at("call");
  if (!Object.hasOwn(raw, "child")) return new Refusal("child", "required");
  const v_child = decodeId(raw["child"]);
  if (v_child instanceof Refusal) return v_child.at("child");
  return { call: v_call, child: v_child };
}

export type T_Calls = readonly T_Call[];

export function decodeCalls(raw: unknown): T_Calls | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 64) return new Refusal("", "length <= 64", raw.length);
  const values = new Array<T_Call>();
  for (const item of raw) {
    const value = decodeCall(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_CallPage = { readonly calls: T_Calls; readonly next?: T_Count };

export function decodeCallPage(raw: unknown): T_CallPage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["calls", "next"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "calls")) return new Refusal("calls", "required");
  const v_calls = decodeCalls(raw["calls"]);
  if (v_calls instanceof Refusal) return v_calls.at("calls");
  const v_next = Object.hasOwn(raw, "next") ? decodeCount(raw["next"]) : undefined;
  if (v_next instanceof Refusal) return v_next.at("next");
  return { calls: v_calls, ...(v_next === undefined ? {} : { next: v_next }) };
}

export type T_CallReceipt = { readonly domain: T_CallDomain; readonly operation: T_Id };

export function decodeCallReceipt(raw: unknown): T_CallReceipt | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["domain", "operation"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "domain")) return new Refusal("domain", "required");
  const v_domain = decodeCallDomain(raw["domain"]);
  if (v_domain instanceof Refusal) return v_domain.at("domain");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  return { domain: v_domain, operation: v_operation };
}

export type T_CallResult = { readonly call: T_Id; readonly offset?: T_Count };

export function decodeCallResult(raw: unknown): T_CallResult | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["call", "offset"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "call")) return new Refusal("call", "required");
  const v_call = decodeId(raw["call"]);
  if (v_call instanceof Refusal) return v_call.at("call");
  const v_offset = Object.hasOwn(raw, "offset") ? decodeCount(raw["offset"]) : undefined;
  if (v_offset instanceof Refusal) return v_offset.at("offset");
  return { call: v_call, ...(v_offset === undefined ? {} : { offset: v_offset }) };
}

export type T_CallStart = { readonly provider: T_Id; readonly account?: T_Id; readonly project?: T_Id; readonly purpose: T_CallPurpose; readonly title: T_Detail; readonly text: T_Body; readonly commit?: T_Id; readonly base?: T_Id };

export function decodeCallStart(raw: unknown): T_CallStart | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["provider", "account", "project", "purpose", "title", "text", "commit", "base"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "provider")) return new Refusal("provider", "required");
  const v_provider = decodeId(raw["provider"]);
  if (v_provider instanceof Refusal) return v_provider.at("provider");
  const v_account = Object.hasOwn(raw, "account") ? decodeId(raw["account"]) : undefined;
  if (v_account instanceof Refusal) return v_account.at("account");
  const v_project = Object.hasOwn(raw, "project") ? decodeId(raw["project"]) : undefined;
  if (v_project instanceof Refusal) return v_project.at("project");
  if (!Object.hasOwn(raw, "purpose")) return new Refusal("purpose", "required");
  const v_purpose = decodeCallPurpose(raw["purpose"]);
  if (v_purpose instanceof Refusal) return v_purpose.at("purpose");
  if (!Object.hasOwn(raw, "title")) return new Refusal("title", "required");
  const v_title = decodeDetail(raw["title"]);
  if (v_title instanceof Refusal) return v_title.at("title");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodeBody(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  const v_commit = Object.hasOwn(raw, "commit") ? decodeId(raw["commit"]) : undefined;
  if (v_commit instanceof Refusal) return v_commit.at("commit");
  const v_base = Object.hasOwn(raw, "base") ? decodeId(raw["base"]) : undefined;
  if (v_base instanceof Refusal) return v_base.at("base");
  return { provider: v_provider, ...(v_account === undefined ? {} : { account: v_account }), ...(v_project === undefined ? {} : { project: v_project }), purpose: v_purpose, title: v_title, text: v_text, ...(v_commit === undefined ? {} : { commit: v_commit }), ...(v_base === undefined ? {} : { base: v_base }) };
}

export type T_CallText = { readonly text: T_Body; readonly next?: T_Count };

export function decodeCallText(raw: unknown): T_CallText | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["text", "next"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodeBody(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  const v_next = Object.hasOwn(raw, "next") ? decodeCount(raw["next"]) : undefined;
  if (v_next instanceof Refusal) return v_next.at("next");
  return { text: v_text, ...(v_next === undefined ? {} : { next: v_next }) };
}

export type T_CallView = { readonly id: T_Id; readonly purpose: T_CallPurpose; readonly state: T_CallState; readonly notice: T_CallNotice };

export function decodeCallView(raw: unknown): T_CallView | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "purpose", "state", "notice"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "purpose")) return new Refusal("purpose", "required");
  const v_purpose = decodeCallPurpose(raw["purpose"]);
  if (v_purpose instanceof Refusal) return v_purpose.at("purpose");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeCallState(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  if (!Object.hasOwn(raw, "notice")) return new Refusal("notice", "required");
  const v_notice = decodeCallNotice(raw["notice"]);
  if (v_notice instanceof Refusal) return v_notice.at("notice");
  return { id: v_id, purpose: v_purpose, state: v_state, notice: v_notice };
}

export type T_EndAnywayTag = "end_anyway";

export function decodeEndAnywayTag(raw: unknown): T_EndAnywayTag | Refusal {
  return raw === "end_anyway" ? raw : refusal;
}

export type T_EndAnyway = { readonly tag: T_EndAnywayTag; readonly operation: T_Id; readonly session: T_Id; readonly end_id: T_Id };

export function decodeEndAnyway(raw: unknown): T_EndAnyway | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "end_id"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeEndAnywayTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "end_id")) return new Refusal("end_id", "required");
  const v_end_id = decodeId(raw["end_id"]);
  if (v_end_id instanceof Refusal) return v_end_id.at("end_id");
  return { tag: v_tag, operation: v_operation, session: v_session, end_id: v_end_id };
}

export type T_EndWorkerTag = "end_worker";

export function decodeEndWorkerTag(raw: unknown): T_EndWorkerTag | Refusal {
  return raw === "end_worker" ? raw : refusal;
}

export type T_EndWorker = { readonly tag: T_EndWorkerTag; readonly operation: T_Id; readonly session: T_Id; readonly attempt_id: T_Id };

export function decodeEndWorker(raw: unknown): T_EndWorker | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "attempt_id"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeEndWorkerTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeId(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  return { tag: v_tag, operation: v_operation, session: v_session, attempt_id: v_attempt_id };
}

export type T_DismissTag = "dismiss";

export function decodeDismissTag(raw: unknown): T_DismissTag | Refusal {
  return raw === "dismiss" ? raw : refusal;
}

export type T_Dismiss = { readonly tag: T_DismissTag; readonly operation: T_Id; readonly session: T_Id; readonly input_id: T_Detail };

export function decodeDismiss(raw: unknown): T_Dismiss | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "input_id"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeDismissTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "input_id")) return new Refusal("input_id", "required");
  const v_input_id = decodeDetail(raw["input_id"]);
  if (v_input_id instanceof Refusal) return v_input_id.at("input_id");
  return { tag: v_tag, operation: v_operation, session: v_session, input_id: v_input_id };
}

export type T_ReevaluateTag = "reevaluate";

export function decodeReevaluateTag(raw: unknown): T_ReevaluateTag | Refusal {
  return raw === "reevaluate" ? raw : refusal;
}

export type T_Reevaluate = { readonly tag: T_ReevaluateTag; readonly operation: T_Id; readonly session: T_Id; readonly input_id: T_Detail };

export function decodeReevaluate(raw: unknown): T_Reevaluate | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "input_id"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeReevaluateTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "input_id")) return new Refusal("input_id", "required");
  const v_input_id = decodeDetail(raw["input_id"]);
  if (v_input_id instanceof Refusal) return v_input_id.at("input_id");
  return { tag: v_tag, operation: v_operation, session: v_session, input_id: v_input_id };
}

export type T_ReplyTag = "reply";

export function decodeReplyTag(raw: unknown): T_ReplyTag | Refusal {
  return raw === "reply" ? raw : refusal;
}

export type T_ReadReply = { readonly tag: T_ReplyTag; readonly session: T_Id; readonly reference: T_Detail; readonly offset: T_Count };

export function decodeReadReply(raw: unknown): T_ReadReply | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session", "reference", "offset"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeReplyTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "reference")) return new Refusal("reference", "required");
  const v_reference = decodeDetail(raw["reference"]);
  if (v_reference instanceof Refusal) return v_reference.at("reference");
  if (!Object.hasOwn(raw, "offset")) return new Refusal("offset", "required");
  const v_offset = decodeCount(raw["offset"]);
  if (v_offset instanceof Refusal) return v_offset.at("offset");
  return { tag: v_tag, session: v_session, reference: v_reference, offset: v_offset };
}

export type T_ResumeTag = "resume";

export function decodeResumeTag(raw: unknown): T_ResumeTag | Refusal {
  return raw === "resume" ? raw : refusal;
}

export type T_Resume = { readonly tag: T_ResumeTag; readonly operation: T_Id; readonly session: T_Id };

export function decodeResume(raw: unknown): T_Resume | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeResumeTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  return { tag: v_tag, operation: v_operation, session: v_session };
}

export type T_CreateTag = "create";

export function decodeCreateTag(raw: unknown): T_CreateTag | Refusal {
  return raw === "create" ? raw : refusal;
}

export type T_Create = { readonly tag: T_CreateTag; readonly operation: T_Id; readonly session: T_Id; readonly provider: T_Id; readonly project?: T_Id; readonly first?: T_Body };

export function decodeCreate(raw: unknown): T_Create | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "provider", "project", "first"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeCreateTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "provider")) return new Refusal("provider", "required");
  const v_provider = decodeId(raw["provider"]);
  if (v_provider instanceof Refusal) return v_provider.at("provider");
  const v_project = Object.hasOwn(raw, "project") ? decodeId(raw["project"]) : undefined;
  if (v_project instanceof Refusal) return v_project.at("project");
  const v_first = Object.hasOwn(raw, "first") ? decodeBody(raw["first"]) : undefined;
  if (v_first instanceof Refusal) return v_first.at("first");
  return { tag: v_tag, operation: v_operation, session: v_session, provider: v_provider, ...(v_project === undefined ? {} : { project: v_project }), ...(v_first === undefined ? {} : { first: v_first }) };
}

export type T_PromptTag = "prompt";

export function decodePromptTag(raw: unknown): T_PromptTag | Refusal {
  return raw === "prompt" ? raw : refusal;
}
