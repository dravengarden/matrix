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

export type T_Accepted = { readonly tag: T_AcceptedTag; readonly session: T_Id; readonly operation: T_Id; readonly start?: T_Start };

export function decodeAccepted(raw: unknown): T_Accepted | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session", "operation", "start"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeAcceptedTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "session")) return refusal;
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "operation")) return refusal;
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return refusal;
  const v_start = Object.hasOwn(raw, "start") ? decodeStart(raw["start"]) : undefined;
  if (v_start instanceof Refusal) return refusal;
  return { tag: v_tag, session: v_session, operation: v_operation, ...(v_start === undefined ? {} : { start: v_start }) };
}

export type T_AcceptedTag = "accepted";

export function decodeAcceptedTag(raw: unknown): T_AcceptedTag | Refusal {
  return raw === "accepted" ? raw : refusal;
}

export type T_Approval = { readonly tag: T_ApprovalTag; readonly epoch: T_Count; readonly sequence: T_Count; readonly request: T_Id; readonly question: T_Body; readonly options: T_Options };

export function decodeApproval(raw: unknown): T_Approval | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "epoch", "sequence", "request", "question", "options"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeApprovalTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "epoch")) return refusal;
  const v_epoch = decodeCount(raw["epoch"]);
  if (v_epoch instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "sequence")) return refusal;
  const v_sequence = decodeCount(raw["sequence"]);
  if (v_sequence instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "request")) return refusal;
  const v_request = decodeId(raw["request"]);
  if (v_request instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "question")) return refusal;
  const v_question = decodeBody(raw["question"]);
  if (v_question instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "options")) return refusal;
  const v_options = decodeOptions(raw["options"]);
  if (v_options instanceof Refusal) return refusal;
  return { tag: v_tag, epoch: v_epoch, sequence: v_sequence, request: v_request, question: v_question, options: v_options };
}

export type T_ApprovalTag = "approval";

export function decodeApprovalTag(raw: unknown): T_ApprovalTag | Refusal {
  return raw === "approval" ? raw : refusal;
}

export type T_Approve = { readonly tag: T_ApproveTag; readonly operation: T_Id; readonly session: T_Id; readonly epoch: T_Count; readonly sequence: T_Count; readonly request: T_Id; readonly option: T_Id };

export function decodeApprove(raw: unknown): T_Approve | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "epoch", "sequence", "request", "option"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeApproveTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "operation")) return refusal;
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "session")) return refusal;
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "epoch")) return refusal;
  const v_epoch = decodeCount(raw["epoch"]);
  if (v_epoch instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "sequence")) return refusal;
  const v_sequence = decodeCount(raw["sequence"]);
  if (v_sequence instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "request")) return refusal;
  const v_request = decodeId(raw["request"]);
  if (v_request instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "option")) return refusal;
  const v_option = decodeId(raw["option"]);
  if (v_option instanceof Refusal) return refusal;
  return { tag: v_tag, operation: v_operation, session: v_session, epoch: v_epoch, sequence: v_sequence, request: v_request, option: v_option };
}

export type T_ApproveTag = "approve";

export function decodeApproveTag(raw: unknown): T_ApproveTag | Refusal {
  return raw === "approve" ? raw : refusal;
}

export type T_Body = string & { readonly [brand]: "Service.Body" };

export function isBody(raw: unknown): raw is T_Body {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 8192;
}
export function makeBody(raw: unknown): T_Body | Refusal {
  return isBody(raw) ? raw : refusal;
}

export function decodeBody(raw: unknown): T_Body | Refusal {
  return makeBody(raw);
}

export type T_Contract = { readonly command: T_Request; readonly state: T_Response };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["command", "state"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "command")) return refusal;
  const v_command = decodeRequest(raw["command"]);
  if (v_command instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeResponse(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  return { command: v_command, state: v_state };
}

export type T_Count = number & { readonly [brand]: "Service.Count" };

export function isCount(raw: unknown): raw is T_Count {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeCount(raw: unknown): T_Count | Refusal {
  return isCount(raw) ? raw : refusal;
}

export function decodeCount(raw: unknown): T_Count | Refusal {
  return makeCount(raw);
}

export type T_Create = { readonly tag: T_CreateTag; readonly operation: T_Id; readonly session: T_Id; readonly provider: T_Id; readonly first?: T_Body };

export function decodeCreate(raw: unknown): T_Create | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "provider", "first"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeCreateTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "operation")) return refusal;
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "session")) return refusal;
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "provider")) return refusal;
  const v_provider = decodeId(raw["provider"]);
  if (v_provider instanceof Refusal) return refusal;
  const v_first = Object.hasOwn(raw, "first") ? decodeBody(raw["first"]) : undefined;
  if (v_first instanceof Refusal) return refusal;
  return { tag: v_tag, operation: v_operation, session: v_session, provider: v_provider, ...(v_first === undefined ? {} : { first: v_first }) };
}

export type T_CreateTag = "create";

export function decodeCreateTag(raw: unknown): T_CreateTag | Refusal {
  return raw === "create" ? raw : refusal;
}

export type T_Delivered = { readonly tag: T_DeliveredTag; readonly reply: T_Body };

export function decodeDelivered(raw: unknown): T_Delivered | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "reply"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeDeliveredTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "reply")) return refusal;
  const v_reply = decodeBody(raw["reply"]);
  if (v_reply instanceof Refusal) return refusal;
  return { tag: v_tag, reply: v_reply };
}

export type T_DeliveredTag = "delivered";

export function decodeDeliveredTag(raw: unknown): T_DeliveredTag | Refusal {
  return raw === "delivered" ? raw : refusal;
}

export type T_Detail = string & { readonly [brand]: "Service.Detail" };

export function isDetail(raw: unknown): raw is T_Detail {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 512;
}
export function makeDetail(raw: unknown): T_Detail | Refusal {
  return isDetail(raw) ? raw : refusal;
}

export function decodeDetail(raw: unknown): T_Detail | Refusal {
  return makeDetail(raw);
}

export type T_Entries = readonly T_Entry[];

export function decodeEntries(raw: unknown): T_Entries | Refusal {
  if (!array(raw) || raw.length > 32) return refusal;
  const values = new Array<T_Entry>();
  for (const item of raw) {
    const value = decodeEntry(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Entry = { readonly prompt: T_Id; readonly text: T_Body; readonly state: T_Visible };

export function decodeEntry(raw: unknown): T_Entry | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["prompt", "text", "state"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "prompt")) return refusal;
  const v_prompt = decodeId(raw["prompt"]);
  if (v_prompt instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "text")) return refusal;
  const v_text = decodeBody(raw["text"]);
  if (v_text instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeVisible(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  return { prompt: v_prompt, text: v_text, state: v_state };
}

export type T_ErrorTag = "error";

export function decodeErrorTag(raw: unknown): T_ErrorTag | Refusal {
  return raw === "error" ? raw : refusal;
}

export type T_History = { readonly tag: T_HistoryTag; readonly session: T_Id };

export function decodeHistory(raw: unknown): T_History | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeHistoryTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "session")) return refusal;
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return refusal;
  return { tag: v_tag, session: v_session };
}

export type T_HistoryTag = "history";

export function decodeHistoryTag(raw: unknown): T_HistoryTag | Refusal {
  return raw === "history" ? raw : refusal;
}

export type T_Id = string & { readonly [brand]: "Service.Id" };

export function isId(raw: unknown): raw is T_Id {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 128 && "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".includes(c));
}
export function makeId(raw: unknown): T_Id | Refusal {
  return isId(raw) ? raw : refusal;
}

export function decodeId(raw: unknown): T_Id | Refusal {
  return makeId(raw);
}

export type T_Kept = { readonly tag: T_KeptTag; readonly reason: T_Detail };

export function decodeKept(raw: unknown): T_Kept | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "reason"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeKeptTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "reason")) return refusal;
  const v_reason = decodeDetail(raw["reason"]);
  if (v_reason instanceof Refusal) return refusal;
  return { tag: v_tag, reason: v_reason };
}

export type T_KeptTag = "kept";

export function decodeKeptTag(raw: unknown): T_KeptTag | Refusal {
  return raw === "kept" ? raw : refusal;
}

export type T_ListSessions = { readonly tag: T_ListTag };

export function decodeListSessions(raw: unknown): T_ListSessions | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeListTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  return { tag: v_tag };
}

export type T_ListTag = "list";

export function decodeListTag(raw: unknown): T_ListTag | Refusal {
  return raw === "list" ? raw : refusal;
}

export type T_Listing = { readonly tag: T_ListingTag; readonly sessions: T_Sessions };

export function decodeListing(raw: unknown): T_Listing | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "sessions"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeListingTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "sessions")) return refusal;
  const v_sessions = decodeSessions(raw["sessions"]);
  if (v_sessions instanceof Refusal) return refusal;
  return { tag: v_tag, sessions: v_sessions };
}

export type T_ListingTag = "listing";

export function decodeListingTag(raw: unknown): T_ListingTag | Refusal {
  return raw === "listing" ? raw : refusal;
}

export type T_Options = readonly T_Id[];

export function decodeOptions(raw: unknown): T_Options | Refusal {
  if (!array(raw) || raw.length > 16) return refusal;
  const values = new Array<T_Id>();
  for (const item of raw) {
    const value = decodeId(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Problem = { readonly tag: T_ErrorTag; readonly field: T_Detail; readonly rule: T_Detail; readonly value: T_Detail };

export function decodeProblem(raw: unknown): T_Problem | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "field", "rule", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeErrorTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "field")) return refusal;
  const v_field = decodeDetail(raw["field"]);
  if (v_field instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "rule")) return refusal;
  const v_rule = decodeDetail(raw["rule"]);
  if (v_rule instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeDetail(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, field: v_field, rule: v_rule, value: v_value };
}

export type T_Prompt = { readonly tag: T_PromptTag; readonly operation: T_Id; readonly session: T_Id; readonly text: T_Body };

export function decodePrompt(raw: unknown): T_Prompt | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "text"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodePromptTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "operation")) return refusal;
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "session")) return refusal;
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "text")) return refusal;
  const v_text = decodeBody(raw["text"]);
  if (v_text instanceof Refusal) return refusal;
  return { tag: v_tag, operation: v_operation, session: v_session, text: v_text };
}

export type T_PromptTag = "prompt";

export function decodePromptTag(raw: unknown): T_PromptTag | Refusal {
  return raw === "prompt" ? raw : refusal;
}

export type T_Queued = { readonly tag: T_QueuedTag };

export function decodeQueued(raw: unknown): T_Queued | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeQueuedTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  return { tag: v_tag };
}

export type T_QueuedTag = "queued";

export function decodeQueuedTag(raw: unknown): T_QueuedTag | Refusal {
  return raw === "queued" ? raw : refusal;
}

export type T_Ready = { readonly tag: T_ReadyTag };

export function decodeReady(raw: unknown): T_Ready | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeReadyTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  return { tag: v_tag };
}

export type T_ReadyTag = "ready";

export function decodeReadyTag(raw: unknown): T_ReadyTag | Refusal {
  return raw === "ready" ? raw : refusal;
}

export type T_Reasons = { readonly tag: T_ReasonsTag; readonly session: T_Id };

export function decodeReasons(raw: unknown): T_Reasons | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeReasonsTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "session")) return refusal;
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return refusal;
  return { tag: v_tag, session: v_session };
}

export type T_ReasonsTag = "reasons";

export function decodeReasonsTag(raw: unknown): T_ReasonsTag | Refusal {
  return raw === "reasons" ? raw : refusal;
}

export type T_RecordPage = { readonly tag: T_RecordTag; readonly summary: T_Summary; readonly items: T_Entries };

export function decodeRecordPage(raw: unknown): T_RecordPage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "summary", "items"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeRecordTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "summary")) return refusal;
  const v_summary = decodeSummary(raw["summary"]);
  if (v_summary instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "items")) return refusal;
  const v_items = decodeEntries(raw["items"]);
  if (v_items instanceof Refusal) return refusal;
  return { tag: v_tag, summary: v_summary, items: v_items };
}

export type T_RecordTag = "record";

export function decodeRecordTag(raw: unknown): T_RecordTag | Refusal {
  return raw === "record" ? raw : refusal;
}

export type T_Request = T_Create | T_Prompt | T_Stop | T_Approve | T_ListSessions | T_History | T_Reasons;

export function decodeRequest(raw: unknown): T_Request | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "create": return decodeCreate(raw);
    case "prompt": return decodePrompt(raw);
    case "stop": return decodeStop(raw);
    case "approve": return decodeApprove(raw);
    case "list": return decodeListSessions(raw);
    case "history": return decodeHistory(raw);
    case "reasons": return decodeReasons(raw);
    default: return refusal;
  }
}

export type T_Response = T_Accepted | T_Listing | T_RecordPage | T_Problem;

export function decodeResponse(raw: unknown): T_Response | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "accepted": return decodeAccepted(raw);
    case "listing": return decodeListing(raw);
    case "record": return decodeRecordPage(raw);
    case "error": return decodeProblem(raw);
    default: return refusal;
  }
}

export type T_Sessions = readonly T_Summary[];

export function decodeSessions(raw: unknown): T_Sessions | Refusal {
  if (!array(raw) || raw.length > 64) return refusal;
  const values = new Array<T_Summary>();
  for (const item of raw) {
    const value = decodeSummary(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Start = T_Ready | T_Unknown;

export function decodeStart(raw: unknown): T_Start | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "ready": return decodeReady(raw);
    case "unknown": return decodeUnknown(raw);
    default: return refusal;
  }
}

export type T_Stop = { readonly tag: T_StopTag; readonly operation: T_Id; readonly session: T_Id; readonly prompt: T_Id };

export function decodeStop(raw: unknown): T_Stop | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "prompt"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeStopTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "operation")) return refusal;
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "session")) return refusal;
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "prompt")) return refusal;
  const v_prompt = decodeId(raw["prompt"]);
  if (v_prompt instanceof Refusal) return refusal;
  return { tag: v_tag, operation: v_operation, session: v_session, prompt: v_prompt };
}

export type T_StopTag = "stop";

export function decodeStopTag(raw: unknown): T_StopTag | Refusal {
  return raw === "stop" ? raw : refusal;
}

export type T_Summary = { readonly session: T_Id; readonly provider: T_Id; readonly start: T_Start };

export function decodeSummary(raw: unknown): T_Summary | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "provider", "start"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "session")) return refusal;
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "provider")) return refusal;
  const v_provider = decodeId(raw["provider"]);
  if (v_provider instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "start")) return refusal;
  const v_start = decodeStart(raw["start"]);
  if (v_start instanceof Refusal) return refusal;
  return { session: v_session, provider: v_provider, start: v_start };
}

export type T_Unknown = { readonly tag: T_UnknownTag; readonly link: T_Detail };

export function decodeUnknown(raw: unknown): T_Unknown | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "link"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeUnknownTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "link")) return refusal;
  const v_link = decodeDetail(raw["link"]);
  if (v_link instanceof Refusal) return refusal;
  return { tag: v_tag, link: v_link };
}

export type T_UnknownTag = "unknown";

export function decodeUnknownTag(raw: unknown): T_UnknownTag | Refusal {
  return raw === "unknown" ? raw : refusal;
}

export type T_Visible = T_Waiting | T_Delivered | T_Kept;

export function decodeVisible(raw: unknown): T_Visible | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "waiting": return decodeWaiting(raw);
    case "delivered": return decodeDelivered(raw);
    case "kept": return decodeKept(raw);
    default: return refusal;
  }
}

export type T_Wait = T_Approval | T_Queued | T_Unknown;

export function decodeWait(raw: unknown): T_Wait | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "approval": return decodeApproval(raw);
    case "queued": return decodeQueued(raw);
    case "unknown": return decodeUnknown(raw);
    default: return refusal;
  }
}

export type T_Waiting = { readonly tag: T_WaitingTag; readonly reason: T_Wait };

export function decodeWaiting(raw: unknown): T_Waiting | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "reason"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeWaitingTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "reason")) return refusal;
  const v_reason = decodeWait(raw["reason"]);
  if (v_reason instanceof Refusal) return refusal;
  return { tag: v_tag, reason: v_reason };
}

export type T_WaitingTag = "waiting";

export function decodeWaitingTag(raw: unknown): T_WaitingTag | Refusal {
  return raw === "waiting" ? raw : refusal;
}
