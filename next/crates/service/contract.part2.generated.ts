// Generated from contract.tsp. Do not edit.
export * from "./contract.part1.generated.ts";
import { Refusal, record, refusal, type T_LookupTag, decodeLookupTag, type T_Id, decodeId, type T_Count, decodeCount, type T_SetOption, decodeSetOption, type T_EndAnyway, decodeEndAnyway, type T_EndWorker, decodeEndWorker, type T_Dismiss, decodeDismiss, type T_Reevaluate, decodeReevaluate, type T_ReadReply, decodeReadReply, type T_Resume, decodeResume, type T_Create, decodeCreate, type T_Prompt, decodePrompt, type T_Withdraw, decodeWithdraw, type T_Replace, decodeReplace, type T_Reorder, decodeReorder, type T_Stop, decodeStop, type T_Approve, decodeApprove, type T_ReplyTag, decodeReplyTag, type T_Detail, decodeDetail, type T_Body, decodeBody, array, type T_HeldReason, decodeHeldReason, type T_Activity, decodeActivity, type T_Start, decodeStart, type T_Approval, decodeApproval, type T_Unknown, decodeUnknown, type T_Held, decodeHeld, type T_StoppedQueue, decodeStoppedQueue, type T_Accepted, decodeAccepted, brand } from "./contract.part1.generated.ts";


export type T_Lookup = { readonly tag: T_LookupTag; readonly session: T_Id; readonly operation: T_Id };

export function decodeLookup(raw: unknown): T_Lookup | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session", "operation"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeLookupTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  return { tag: v_tag, session: v_session, operation: v_operation };
}

export type T_ListTag = "list";

export function decodeListTag(raw: unknown): T_ListTag | Refusal {
  return raw === "list" ? raw : refusal;
}

export type T_PageCursor = { readonly position: T_Count };

export function decodePageCursor(raw: unknown): T_PageCursor | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["position"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "position")) return new Refusal("position", "required");
  const v_position = decodeCount(raw["position"]);
  if (v_position instanceof Refusal) return v_position.at("position");
  return { position: v_position };
}

export type T_ListSessions = { readonly tag: T_ListTag; readonly after?: T_PageCursor };

export function decodeListSessions(raw: unknown): T_ListSessions | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "after"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeListTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  const v_after = Object.hasOwn(raw, "after") ? decodePageCursor(raw["after"]) : undefined;
  if (v_after instanceof Refusal) return v_after.at("after");
  return { tag: v_tag, ...(v_after === undefined ? {} : { after: v_after }) };
}

export type T_HistoryTag = "history";

export function decodeHistoryTag(raw: unknown): T_HistoryTag | Refusal {
  return raw === "history" ? raw : refusal;
}

export type T_History = { readonly tag: T_HistoryTag; readonly session: T_Id; readonly after?: T_PageCursor };

export function decodeHistory(raw: unknown): T_History | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session", "after"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeHistoryTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_after = Object.hasOwn(raw, "after") ? decodePageCursor(raw["after"]) : undefined;
  if (v_after instanceof Refusal) return v_after.at("after");
  return { tag: v_tag, session: v_session, ...(v_after === undefined ? {} : { after: v_after }) };
}

export type T_ReasonsTag = "reasons";

export function decodeReasonsTag(raw: unknown): T_ReasonsTag | Refusal {
  return raw === "reasons" ? raw : refusal;
}

export type T_Reasons = { readonly tag: T_ReasonsTag; readonly session: T_Id; readonly after?: T_PageCursor };

export function decodeReasons(raw: unknown): T_Reasons | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session", "after"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeReasonsTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_after = Object.hasOwn(raw, "after") ? decodePageCursor(raw["after"]) : undefined;
  if (v_after instanceof Refusal) return v_after.at("after");
  return { tag: v_tag, session: v_session, ...(v_after === undefined ? {} : { after: v_after }) };
}

export type T_Request = T_SetOption | T_EndAnyway | T_EndWorker | T_Dismiss | T_Reevaluate | T_ReadReply | T_Resume | T_Create | T_Prompt | T_Withdraw | T_Replace | T_Reorder | T_Stop | T_Approve | T_Lookup | T_ListSessions | T_History | T_Reasons;

export function decodeRequest(raw: unknown): T_Request | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "set_option": return decodeSetOption(raw);
    case "end_anyway": return decodeEndAnyway(raw);
    case "end_worker": return decodeEndWorker(raw);
    case "dismiss": return decodeDismiss(raw);
    case "reevaluate": return decodeReevaluate(raw);
    case "reply": return decodeReadReply(raw);
    case "resume": return decodeResume(raw);
    case "create": return decodeCreate(raw);
    case "prompt": return decodePrompt(raw);
    case "withdraw": return decodeWithdraw(raw);
    case "replace": return decodeReplace(raw);
    case "reorder": return decodeReorder(raw);
    case "stop": return decodeStop(raw);
    case "approve": return decodeApprove(raw);
    case "lookup": return decodeLookup(raw);
    case "list": return decodeListSessions(raw);
    case "history": return decodeHistory(raw);
    case "reasons": return decodeReasons(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_StoredTag = "stored";

export function decodeStoredTag(raw: unknown): T_StoredTag | Refusal {
  return raw === "stored" ? raw : refusal;
}

export type T_Stored = { readonly tag: T_StoredTag; readonly session: T_Id; readonly operation: T_Id };

export function decodeStored(raw: unknown): T_Stored | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session", "operation"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeStoredTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  return { tag: v_tag, session: v_session, operation: v_operation };
}

export type T_ReplyPage = { readonly tag: T_ReplyTag; readonly session: T_Id; readonly reference: T_Detail; readonly offset: T_Count; readonly text: T_Body; readonly next: T_Count };

export function decodeReplyPage(raw: unknown): T_ReplyPage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session", "reference", "offset", "text", "next"];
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
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodeBody(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  if (!Object.hasOwn(raw, "next")) return new Refusal("next", "required");
  const v_next = decodeCount(raw["next"]);
  if (v_next instanceof Refusal) return v_next.at("next");
  return { tag: v_tag, session: v_session, reference: v_reference, offset: v_offset, text: v_text, next: v_next };
}

export type T_LookupResultTag = "lookup_result";

export function decodeLookupResultTag(raw: unknown): T_LookupResultTag | Refusal {
  return raw === "lookup_result" ? raw : refusal;
}

export type T_RecordTag = "record";

export function decodeRecordTag(raw: unknown): T_RecordTag | Refusal {
  return raw === "record" ? raw : refusal;
}

export type T_SessionOptions = null | boolean | number | string | readonly T_SessionOptions[] | { readonly [key: string]: T_SessionOptions };

export function decodeSessionOptions(raw: unknown): T_SessionOptions | Refusal {
  let remaining = 8192;
  function valid(value: unknown, depth: number): value is T_SessionOptions {
    if (depth > 32 || --remaining < 0) return false;
    if (value === null || typeof value === "boolean") return true;
    if (typeof value === "number") return Math.abs(value) <= Number.MAX_SAFE_INTEGER;
    if (typeof value === "string") {
      remaining -= value.length;
      return remaining >= 0 && value.isWellFormed();
    }
    if (array(value)) {
      for (const v of value) if (!valid(v, depth + 1)) return false;
      return true;
    }
    if (!record(value)) return false;
    for (const key of Object.keys(value)) {
      remaining -= key.length;
      if (!key.isWellFormed() || !valid(value[key], depth + 1)) return false;
    }
    return true;
  }
  return valid(raw, 0) && new TextEncoder().encode(JSON.stringify(raw)).length <= 8192 ? raw : refusal;
}

export type T_UsageContext = { readonly used: T_Count; readonly size: T_Count };

export function decodeUsageContext(raw: unknown): T_UsageContext | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["used", "size"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "used")) return new Refusal("used", "required");
  const v_used = decodeCount(raw["used"]);
  if (v_used instanceof Refusal) return v_used.at("used");
  if (!Object.hasOwn(raw, "size")) return new Refusal("size", "required");
  const v_size = decodeCount(raw["size"]);
  if (v_size instanceof Refusal) return v_size.at("size");
  return { used: v_used, size: v_size };
}

export type T_IssueState = "waiting" | "held";

export function decodeIssueState(raw: unknown): T_IssueState | Refusal {
  return raw === "waiting" || raw === "held" ? raw : new Refusal("", "waiting | held", raw);
}

export type T_InputIssue = { readonly input_id: T_Detail; readonly state: T_IssueState; readonly reason: T_HeldReason };

export function decodeInputIssue(raw: unknown): T_InputIssue | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["input_id", "state", "reason"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "input_id")) return new Refusal("input_id", "required");
  const v_input_id = decodeDetail(raw["input_id"]);
  if (v_input_id instanceof Refusal) return v_input_id.at("input_id");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeIssueState(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeHeldReason(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { input_id: v_input_id, state: v_state, reason: v_reason };
}

export type T_WorkerState = "available" | "ending" | "ended" | "unknown";

export function decodeWorkerState(raw: unknown): T_WorkerState | Refusal {
  return raw === "available" || raw === "ending" || raw === "ended" || raw === "unknown" ? raw : new Refusal("", "available | ending | ended | unknown", raw);
}

export type T_WorkerView = { readonly attempt_id: T_Id; readonly state: T_WorkerState; readonly reason?: T_Detail };

export function decodeWorkerView(raw: unknown): T_WorkerView | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["attempt_id", "state", "reason"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeId(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeWorkerState(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  const v_reason = Object.hasOwn(raw, "reason") ? decodeDetail(raw["reason"]) : undefined;
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { attempt_id: v_attempt_id, state: v_state, ...(v_reason === undefined ? {} : { reason: v_reason }) };
}

export type T_Summary = { readonly options?: T_SessionOptions; readonly title: T_Detail; readonly created_ms: T_Count; readonly changed_ms: T_Count; readonly last: T_Count; readonly activity: T_Activity; readonly approvals: T_Count; readonly questions: T_Count; readonly queued: T_Count; readonly context?: T_UsageContext; readonly session: T_Id; readonly provider: T_Id; readonly project?: T_Id; readonly start: T_Start; readonly issue?: T_InputIssue; readonly worker?: T_WorkerView };

export function decodeSummary(raw: unknown): T_Summary | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["options", "title", "created_ms", "changed_ms", "last", "activity", "approvals", "questions", "queued", "context", "session", "provider", "project", "start", "issue", "worker"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_options = Object.hasOwn(raw, "options") ? decodeSessionOptions(raw["options"]) : undefined;
  if (v_options instanceof Refusal) return v_options.at("options");
  if (!Object.hasOwn(raw, "title")) return new Refusal("title", "required");
  const v_title = decodeDetail(raw["title"]);
  if (v_title instanceof Refusal) return v_title.at("title");
  if (!Object.hasOwn(raw, "created_ms")) return new Refusal("created_ms", "required");
  const v_created_ms = decodeCount(raw["created_ms"]);
  if (v_created_ms instanceof Refusal) return v_created_ms.at("created_ms");
  if (!Object.hasOwn(raw, "changed_ms")) return new Refusal("changed_ms", "required");
  const v_changed_ms = decodeCount(raw["changed_ms"]);
  if (v_changed_ms instanceof Refusal) return v_changed_ms.at("changed_ms");
  if (!Object.hasOwn(raw, "last")) return new Refusal("last", "required");
  const v_last = decodeCount(raw["last"]);
  if (v_last instanceof Refusal) return v_last.at("last");
  if (!Object.hasOwn(raw, "activity")) return new Refusal("activity", "required");
  const v_activity = decodeActivity(raw["activity"]);
  if (v_activity instanceof Refusal) return v_activity.at("activity");
  if (!Object.hasOwn(raw, "approvals")) return new Refusal("approvals", "required");
  const v_approvals = decodeCount(raw["approvals"]);
  if (v_approvals instanceof Refusal) return v_approvals.at("approvals");
  if (!Object.hasOwn(raw, "questions")) return new Refusal("questions", "required");
  const v_questions = decodeCount(raw["questions"]);
  if (v_questions instanceof Refusal) return v_questions.at("questions");
  if (!Object.hasOwn(raw, "queued")) return new Refusal("queued", "required");
  const v_queued = decodeCount(raw["queued"]);
  if (v_queued instanceof Refusal) return v_queued.at("queued");
  const v_context = Object.hasOwn(raw, "context") ? decodeUsageContext(raw["context"]) : undefined;
  if (v_context instanceof Refusal) return v_context.at("context");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "provider")) return new Refusal("provider", "required");
  const v_provider = decodeId(raw["provider"]);
  if (v_provider instanceof Refusal) return v_provider.at("provider");
  const v_project = Object.hasOwn(raw, "project") ? decodeId(raw["project"]) : undefined;
  if (v_project instanceof Refusal) return v_project.at("project");
  if (!Object.hasOwn(raw, "start")) return new Refusal("start", "required");
  const v_start = decodeStart(raw["start"]);
  if (v_start instanceof Refusal) return v_start.at("start");
  const v_issue = Object.hasOwn(raw, "issue") ? decodeInputIssue(raw["issue"]) : undefined;
  if (v_issue instanceof Refusal) return v_issue.at("issue");
  const v_worker = Object.hasOwn(raw, "worker") ? decodeWorkerView(raw["worker"]) : undefined;
  if (v_worker instanceof Refusal) return v_worker.at("worker");
  return { ...(v_options === undefined ? {} : { options: v_options }), title: v_title, created_ms: v_created_ms, changed_ms: v_changed_ms, last: v_last, activity: v_activity, approvals: v_approvals, questions: v_questions, queued: v_queued, ...(v_context === undefined ? {} : { context: v_context }), session: v_session, provider: v_provider, ...(v_project === undefined ? {} : { project: v_project }), start: v_start, ...(v_issue === undefined ? {} : { issue: v_issue }), ...(v_worker === undefined ? {} : { worker: v_worker }) };
}

export type T_WaitingTag = "waiting";

export function decodeWaitingTag(raw: unknown): T_WaitingTag | Refusal {
  return raw === "waiting" ? raw : refusal;
}

export type T_QueuedTag = "queued";

export function decodeQueuedTag(raw: unknown): T_QueuedTag | Refusal {
  return raw === "queued" ? raw : refusal;
}

export type T_Queued = { readonly tag: T_QueuedTag };

export function decodeQueued(raw: unknown): T_Queued | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeQueuedTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  return { tag: v_tag };
}

export type T_UnavailableTag = "unavailable";

export function decodeUnavailableTag(raw: unknown): T_UnavailableTag | Refusal {
  return raw === "unavailable" ? raw : refusal;
}

export type T_Unavailable = { readonly tag: T_UnavailableTag; readonly reason: T_Detail };

export function decodeUnavailable(raw: unknown): T_Unavailable | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "reason"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeUnavailableTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeDetail(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { tag: v_tag, reason: v_reason };
}

export type T_Wait = T_Approval | T_Queued | T_Unknown | T_Unavailable;

export function decodeWait(raw: unknown): T_Wait | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "approval": return decodeApproval(raw);
    case "queued": return decodeQueued(raw);
    case "unknown": return decodeUnknown(raw);
    case "unavailable": return decodeUnavailable(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_Waiting = { readonly tag: T_WaitingTag; readonly reason: T_Wait };

export function decodeWaiting(raw: unknown): T_Waiting | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "reason"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeWaitingTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeWait(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { tag: v_tag, reason: v_reason };
}

export type T_DeliveredTag = "delivered";

export function decodeDeliveredTag(raw: unknown): T_DeliveredTag | Refusal {
  return raw === "delivered" ? raw : refusal;
}

export type T_Delivered = { readonly tag: T_DeliveredTag; readonly reply: T_Body; readonly reference?: T_Detail };

export function decodeDelivered(raw: unknown): T_Delivered | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "reply", "reference"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeDeliveredTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "reply")) return new Refusal("reply", "required");
  const v_reply = decodeBody(raw["reply"]);
  if (v_reply instanceof Refusal) return v_reply.at("reply");
  const v_reference = Object.hasOwn(raw, "reference") ? decodeDetail(raw["reference"]) : undefined;
  if (v_reference instanceof Refusal) return v_reference.at("reference");
  return { tag: v_tag, reply: v_reply, ...(v_reference === undefined ? {} : { reference: v_reference }) };
}

export type T_KeptTag = "kept";

export function decodeKeptTag(raw: unknown): T_KeptTag | Refusal {
  return raw === "kept" ? raw : refusal;
}

export type T_Kept = { readonly tag: T_KeptTag; readonly reason: T_Detail };

export function decodeKept(raw: unknown): T_Kept | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "reason"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeKeptTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeDetail(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { tag: v_tag, reason: v_reason };
}

export type T_SendingTag = "sending";

export function decodeSendingTag(raw: unknown): T_SendingTag | Refusal {
  return raw === "sending" ? raw : refusal;
}

export type T_Sending = { readonly tag: T_SendingTag; readonly attempt_id: T_Id };

export function decodeSending(raw: unknown): T_Sending | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "attempt_id"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeSendingTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeId(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  return { tag: v_tag, attempt_id: v_attempt_id };
}

export type T_RunningTag = "running";

export function decodeRunningTag(raw: unknown): T_RunningTag | Refusal {
  return raw === "running" ? raw : refusal;
}

export type T_Running = { readonly tag: T_RunningTag; readonly approval?: T_Approval };

export function decodeRunning(raw: unknown): T_Running | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "approval"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeRunningTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  const v_approval = Object.hasOwn(raw, "approval") ? decodeApproval(raw["approval"]) : undefined;
  if (v_approval instanceof Refusal) return v_approval.at("approval");
  return { tag: v_tag, ...(v_approval === undefined ? {} : { approval: v_approval }) };
}

export type T_EndedTag = "ended";

export function decodeEndedTag(raw: unknown): T_EndedTag | Refusal {
  return raw === "ended" ? raw : refusal;
}

export type T_Ended = { readonly tag: T_EndedTag; readonly reason: T_HeldReason };

export function decodeEnded(raw: unknown): T_Ended | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "reason"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeEndedTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeHeldReason(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { tag: v_tag, reason: v_reason };
}

export type T_Visible = T_Held | T_Waiting | T_Delivered | T_Kept | T_Sending | T_Running | T_Ended | T_Unknown;

export function decodeVisible(raw: unknown): T_Visible | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "held": return decodeHeld(raw);
    case "waiting": return decodeWaiting(raw);
    case "delivered": return decodeDelivered(raw);
    case "kept": return decodeKept(raw);
    case "sending": return decodeSending(raw);
    case "running": return decodeRunning(raw);
    case "ended": return decodeEnded(raw);
    case "unknown": return decodeUnknown(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_Entry = { readonly prompt: T_Id; readonly text: T_Body; readonly state: T_Visible };

export function decodeEntry(raw: unknown): T_Entry | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["prompt", "text", "state"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeId(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodeBody(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeVisible(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  return { prompt: v_prompt, text: v_text, state: v_state };
}

export type T_Entries = readonly T_Entry[];

export function decodeEntries(raw: unknown): T_Entries | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 32) return new Refusal("", "length <= 32", raw.length);
  const values = new Array<T_Entry>();
  for (const item of raw) {
    const value = decodeEntry(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_QueueView = { readonly prompts: T_StoppedQueue };

export function decodeQueueView(raw: unknown): T_QueueView | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["prompts"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "prompts")) return new Refusal("prompts", "required");
  const v_prompts = decodeStoppedQueue(raw["prompts"]);
  if (v_prompts instanceof Refusal) return v_prompts.at("prompts");
  return { prompts: v_prompts };
}

export type T_RecordPage = { readonly tag: T_RecordTag; readonly summary: T_Summary; readonly items: T_Entries; readonly next?: T_PageCursor; readonly stopped_queue?: T_QueueView; readonly queue?: T_QueueView };

export function decodeRecordPage(raw: unknown): T_RecordPage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "summary", "items", "next", "stopped_queue", "queue"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeRecordTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "summary")) return new Refusal("summary", "required");
  const v_summary = decodeSummary(raw["summary"]);
  if (v_summary instanceof Refusal) return v_summary.at("summary");
  if (!Object.hasOwn(raw, "items")) return new Refusal("items", "required");
  const v_items = decodeEntries(raw["items"]);
  if (v_items instanceof Refusal) return v_items.at("items");
  const v_next = Object.hasOwn(raw, "next") ? decodePageCursor(raw["next"]) : undefined;
  if (v_next instanceof Refusal) return v_next.at("next");
  const v_stopped_queue = Object.hasOwn(raw, "stopped_queue") ? decodeQueueView(raw["stopped_queue"]) : undefined;
  if (v_stopped_queue instanceof Refusal) return v_stopped_queue.at("stopped_queue");
  const v_queue = Object.hasOwn(raw, "queue") ? decodeQueueView(raw["queue"]) : undefined;
  if (v_queue instanceof Refusal) return v_queue.at("queue");
  return { tag: v_tag, summary: v_summary, items: v_items, ...(v_next === undefined ? {} : { next: v_next }), ...(v_stopped_queue === undefined ? {} : { stopped_queue: v_stopped_queue }), ...(v_queue === undefined ? {} : { queue: v_queue }) };
}

export type T_LookupResult = { readonly tag: T_LookupResultTag; readonly operation: T_Id; readonly record: T_RecordPage; readonly not_written?: T_Detail };

export function decodeLookupResult(raw: unknown): T_LookupResult | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "record", "not_written"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeLookupResultTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "record")) return new Refusal("record", "required");
  const v_record = decodeRecordPage(raw["record"]);
  if (v_record instanceof Refusal) return v_record.at("record");
  const v_not_written = Object.hasOwn(raw, "not_written") ? decodeDetail(raw["not_written"]) : undefined;
  if (v_not_written instanceof Refusal) return v_not_written.at("not_written");
  return { tag: v_tag, operation: v_operation, record: v_record, ...(v_not_written === undefined ? {} : { not_written: v_not_written }) };
}

export type T_ListingTag = "listing";

export function decodeListingTag(raw: unknown): T_ListingTag | Refusal {
  return raw === "listing" ? raw : refusal;
}

export type T_Sessions = readonly T_Summary[];

export function decodeSessions(raw: unknown): T_Sessions | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 200) return new Refusal("", "length <= 200", raw.length);
  const values = new Array<T_Summary>();
  for (const item of raw) {
    const value = decodeSummary(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Listing = { readonly tag: T_ListingTag; readonly sessions: T_Sessions; readonly next?: T_PageCursor };

export function decodeListing(raw: unknown): T_Listing | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "sessions", "next"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeListingTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "sessions")) return new Refusal("sessions", "required");
  const v_sessions = decodeSessions(raw["sessions"]);
  if (v_sessions instanceof Refusal) return v_sessions.at("sessions");
  const v_next = Object.hasOwn(raw, "next") ? decodePageCursor(raw["next"]) : undefined;
  if (v_next instanceof Refusal) return v_next.at("next");
  return { tag: v_tag, sessions: v_sessions, ...(v_next === undefined ? {} : { next: v_next }) };
}

export type T_ErrorTag = "error";

export function decodeErrorTag(raw: unknown): T_ErrorTag | Refusal {
  return raw === "error" ? raw : refusal;
}

export type T_Problem = { readonly tag: T_ErrorTag; readonly field: T_Detail; readonly rule: T_Detail; readonly value: T_Detail };

export function decodeProblem(raw: unknown): T_Problem | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "field", "rule", "value"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeErrorTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "field")) return new Refusal("field", "required");
  const v_field = decodeDetail(raw["field"]);
  if (v_field instanceof Refusal) return v_field.at("field");
  if (!Object.hasOwn(raw, "rule")) return new Refusal("rule", "required");
  const v_rule = decodeDetail(raw["rule"]);
  if (v_rule instanceof Refusal) return v_rule.at("rule");
  if (!Object.hasOwn(raw, "value")) return new Refusal("value", "required");
  const v_value = decodeDetail(raw["value"]);
  if (v_value instanceof Refusal) return v_value.at("value");
  return { tag: v_tag, field: v_field, rule: v_rule, value: v_value };
}

export type T_Response = T_Stored | T_ReplyPage | T_Accepted | T_LookupResult | T_Listing | T_RecordPage | T_Problem;

export function decodeResponse(raw: unknown): T_Response | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "stored": return decodeStored(raw);
    case "reply": return decodeReplyPage(raw);
    case "accepted": return decodeAccepted(raw);
    case "lookup_result": return decodeLookupResult(raw);
    case "listing": return decodeListing(raw);
    case "record": return decodeRecordPage(raw);
    case "error": return decodeProblem(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_Contract = { readonly command: T_Request; readonly state: T_Response };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["command", "state"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "command")) return new Refusal("command", "required");
  const v_command = decodeRequest(raw["command"]);
  if (v_command instanceof Refusal) return v_command.at("command");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeResponse(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  return { command: v_command, state: v_state };
}

export type T_FrameText = string & { readonly [brand]: "Service.FrameText" };

export function isFrameText(raw: unknown): raw is T_FrameText {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 33554432;
}
export function makeFrameText(raw: unknown): T_FrameText | Refusal {
  return isFrameText(raw) ? raw : new Refusal("", "FrameText", raw);
}

export function decodeFrameText(raw: unknown): T_FrameText | Refusal {
  return makeFrameText(raw);
}

export type T_Event = { readonly position: T_Count; readonly prompt?: T_Id; readonly frame: T_FrameText };

export function decodeEvent(raw: unknown): T_Event | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["position", "prompt", "frame"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "position")) return new Refusal("position", "required");
  const v_position = decodeCount(raw["position"]);
  if (v_position instanceof Refusal) return v_position.at("position");
  const v_prompt = Object.hasOwn(raw, "prompt") ? decodeId(raw["prompt"]) : undefined;
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  if (!Object.hasOwn(raw, "frame")) return new Refusal("frame", "required");
  const v_frame = decodeFrameText(raw["frame"]);
  if (v_frame instanceof Refusal) return v_frame.at("frame");
  return { position: v_position, ...(v_prompt === undefined ? {} : { prompt: v_prompt }), frame: v_frame };
}

export type T_Events = readonly T_Event[];

export function decodeEvents(raw: unknown): T_Events | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 128) return new Refusal("", "length <= 128", raw.length);
  const values = new Array<T_Event>();
  for (const item of raw) {
    const value = decodeEvent(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Notice = { readonly session?: T_Id };

export function decodeNotice(raw: unknown): T_Notice | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_session = Object.hasOwn(raw, "session") ? decodeId(raw["session"]) : undefined;
  if (v_session instanceof Refusal) return v_session.at("session");
  return { ...(v_session === undefined ? {} : { session: v_session }) };
}

export type T_Transcript = { readonly events: T_Events; readonly first: T_Count; readonly last: T_Count };

export function decodeTranscript(raw: unknown): T_Transcript | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["events", "first", "last"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "events")) return new Refusal("events", "required");
  const v_events = decodeEvents(raw["events"]);
  if (v_events instanceof Refusal) return v_events.at("events");
  if (!Object.hasOwn(raw, "first")) return new Refusal("first", "required");
  const v_first = decodeCount(raw["first"]);
  if (v_first instanceof Refusal) return v_first.at("first");
  if (!Object.hasOwn(raw, "last")) return new Refusal("last", "required");
  const v_last = decodeCount(raw["last"]);
  if (v_last instanceof Refusal) return v_last.at("last");
  return { events: v_events, first: v_first, last: v_last };
}

export type T_TranscriptLimit = number & { readonly [brand]: "Service.TranscriptLimit" };

export function isTranscriptLimit(raw: unknown): raw is T_TranscriptLimit {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 1 && raw <= 128;
}
export function makeTranscriptLimit(raw: unknown): T_TranscriptLimit | Refusal {
  return isTranscriptLimit(raw) ? raw : new Refusal("", "TranscriptLimit", raw);
}

export function decodeTranscriptLimit(raw: unknown): T_TranscriptLimit | Refusal {
  return makeTranscriptLimit(raw);
}
