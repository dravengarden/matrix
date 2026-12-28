// Generated from contract.tsp. Do not edit.
export * from "./contract.part3.generated.ts";
import { Refusal, record, refusal, newer, type T_Id, decodeId, type T_Body, decodeBody, type T_SteerState, decodeSteerState, type T_Detail, decodeDetail, array, type T_Approval, decodeApproval, type T_Unknown, decodeUnknown, type T_HeldReason, decodeHeldReason, type T_Held, decodeHeld, type T_CallOrigin, decodeCallOrigin, type T_PromptText, decodePromptText, type T_Attachments, decodeAttachments, type T_CallFlag, decodeCallFlag, type T_StoppedQueue, decodeStoppedQueue, type T_RecordTag, decodeRecordTag, type T_Summary, decodeSummary, type T_PageCursor, decodePageCursor, type T_LookupResultTag, decodeLookupResultTag, type T_SessionInfo, decodeSessionInfo, type T_DraftPage, decodeDraftPage, type T_Stored, decodeStored, type T_ReplyPage, decodeReplyPage, type T_Accepted, decodeAccepted, type T_Request, decodeRequest, type T_FileName, decodeFileName, type T_Count, decodeCount, brand, type T_AnswerInput, decodeAnswerInput, type T_UploadDigest, decodeUploadDigest } from "./contract.part3.generated.ts";


export type T_SteerView = { readonly operation: T_Id; readonly text: T_Body; readonly state: T_SteerState; readonly reason?: T_Detail };

export function decodeSteerView(raw: unknown): T_SteerView | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["operation", "text", "state", "reason"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodeBody(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeSteerState(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  const v_reason = Object.hasOwn(raw, "reason") ? decodeDetail(raw["reason"]) : undefined;
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { operation: v_operation, text: v_text, state: v_state, ...(v_reason === undefined ? {} : { reason: v_reason }) };
}

export type T_Steers = readonly T_SteerView[];

export function decodeSteers(raw: unknown): T_Steers | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 128) return new Refusal("", "length <= 128", raw.length);
  const values = new Array<T_SteerView>();
  for (const item of raw) {
    const value = decodeSteerView(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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

export type T_Entry = { readonly origin?: T_CallOrigin; readonly steers?: T_Steers; readonly prompt: T_Id; readonly text: T_PromptText; readonly content?: T_Attachments; readonly state: T_Visible; readonly moved?: T_CallFlag };

export function decodeEntry(raw: unknown): T_Entry | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["origin", "steers", "prompt", "text", "content", "state", "moved"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_origin = Object.hasOwn(raw, "origin") ? decodeCallOrigin(raw["origin"]) : undefined;
  if (v_origin instanceof Refusal) return v_origin.at("origin");
  const v_steers = Object.hasOwn(raw, "steers") ? decodeSteers(raw["steers"]) : undefined;
  if (v_steers instanceof Refusal) return v_steers.at("steers");
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeId(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodePromptText(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  const v_content = Object.hasOwn(raw, "content") ? decodeAttachments(raw["content"]) : undefined;
  if (v_content instanceof Refusal) return v_content.at("content");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeVisible(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  const v_moved = Object.hasOwn(raw, "moved") ? decodeCallFlag(raw["moved"]) : undefined;
  if (v_moved instanceof Refusal) return v_moved.at("moved");
  return { ...(v_origin === undefined ? {} : { origin: v_origin }), ...(v_steers === undefined ? {} : { steers: v_steers }), prompt: v_prompt, text: v_text, ...(v_content === undefined ? {} : { content: v_content }), state: v_state, ...(v_moved === undefined ? {} : { moved: v_moved }) };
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "prompts")) return new Refusal("prompts", "required");
  const v_prompts = decodeStoppedQueue(raw["prompts"]);
  if (v_prompts instanceof Refusal) return v_prompts.at("prompts");
  return { prompts: v_prompts };
}

export type T_RecordPage = { readonly tag: T_RecordTag; readonly summary: T_Summary; readonly items: T_Entries; readonly next?: T_PageCursor; readonly stopped_queue?: T_QueueView; readonly queue?: T_QueueView };

export function decodeRecordPage(raw: unknown): T_RecordPage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "summary", "items", "next", "stopped_queue", "queue"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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

export type T_Response = T_SessionInfo | T_DraftPage | T_Stored | T_ReplyPage | T_Accepted | T_LookupResult | T_Listing | T_RecordPage | T_Problem;

export function decodeResponse(raw: unknown): T_Response | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "info": return decodeSessionInfo(raw);
    case "drafts": return decodeDraftPage(raw);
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "command")) return new Refusal("command", "required");
  const v_command = decodeRequest(raw["command"]);
  if (v_command instanceof Refusal) return v_command.at("command");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeResponse(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  return { command: v_command, state: v_state };
}

export type T_DiffAsk = { readonly session: T_Id; readonly path: T_FileName; readonly old?: T_FileName; readonly base: T_CallFlag; readonly context: T_Count; readonly whitespace: T_CallFlag };

export function decodeDiffAsk(raw: unknown): T_DiffAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "path", "old", "base", "context", "whitespace"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "path")) return new Refusal("path", "required");
  const v_path = decodeFileName(raw["path"]);
  if (v_path instanceof Refusal) return v_path.at("path");
  const v_old = Object.hasOwn(raw, "old") ? decodeFileName(raw["old"]) : undefined;
  if (v_old instanceof Refusal) return v_old.at("old");
  if (!Object.hasOwn(raw, "base")) return new Refusal("base", "required");
  const v_base = decodeCallFlag(raw["base"]);
  if (v_base instanceof Refusal) return v_base.at("base");
  if (!Object.hasOwn(raw, "context")) return new Refusal("context", "required");
  const v_context = decodeCount(raw["context"]);
  if (v_context instanceof Refusal) return v_context.at("context");
  if (!Object.hasOwn(raw, "whitespace")) return new Refusal("whitespace", "required");
  const v_whitespace = decodeCallFlag(raw["whitespace"]);
  if (v_whitespace instanceof Refusal) return v_whitespace.at("whitespace");
  return { session: v_session, path: v_path, ...(v_old === undefined ? {} : { old: v_old }), base: v_base, context: v_context, whitespace: v_whitespace };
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

export type T_Event = { readonly position: T_Count; readonly prompt?: T_Id; readonly answer?: T_AnswerInput; readonly frame: T_FrameText };

export function decodeEvent(raw: unknown): T_Event | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["position", "prompt", "answer", "frame"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "position")) return new Refusal("position", "required");
  const v_position = decodeCount(raw["position"]);
  if (v_position instanceof Refusal) return v_position.at("position");
  const v_prompt = Object.hasOwn(raw, "prompt") ? decodeId(raw["prompt"]) : undefined;
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  const v_answer = Object.hasOwn(raw, "answer") ? decodeAnswerInput(raw["answer"]) : undefined;
  if (v_answer instanceof Refusal) return v_answer.at("answer");
  if (!Object.hasOwn(raw, "frame")) return new Refusal("frame", "required");
  const v_frame = decodeFrameText(raw["frame"]);
  if (v_frame instanceof Refusal) return v_frame.at("frame");
  return { position: v_position, ...(v_prompt === undefined ? {} : { prompt: v_prompt }), ...(v_answer === undefined ? {} : { answer: v_answer }), frame: v_frame };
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

export type T_ExplainAsk = { readonly session: T_Id; readonly reuse?: T_Id };

export function decodeExplainAsk(raw: unknown): T_ExplainAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "reuse"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_reuse = Object.hasOwn(raw, "reuse") ? decodeId(raw["reuse"]) : undefined;
  if (v_reuse instanceof Refusal) return v_reuse.at("reuse");
  return { session: v_session, ...(v_reuse === undefined ? {} : { reuse: v_reuse }) };
}

export type T_ExplainPoint = { readonly message?: T_Detail; readonly reuse?: T_Id };

export function decodeExplainPoint(raw: unknown): T_ExplainPoint | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["message", "reuse"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_message = Object.hasOwn(raw, "message") ? decodeDetail(raw["message"]) : undefined;
  if (v_message instanceof Refusal) return v_message.at("message");
  const v_reuse = Object.hasOwn(raw, "reuse") ? decodeId(raw["reuse"]) : undefined;
  if (v_reuse instanceof Refusal) return v_reuse.at("reuse");
  return { ...(v_message === undefined ? {} : { message: v_message }), ...(v_reuse === undefined ? {} : { reuse: v_reuse }) };
}

export type T_ResourceName = string & { readonly [brand]: "Service.ResourceName" };

export function isResourceName(raw: unknown): raw is T_ResourceName {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 256;
}
export function makeResourceName(raw: unknown): T_ResourceName | Refusal {
  return isResourceName(raw) ? raw : new Refusal("", "ResourceName", raw);
}

export function decodeResourceName(raw: unknown): T_ResourceName | Refusal {
  return makeResourceName(raw);
}

export type T_ResourceNumber = string & { readonly [brand]: "Service.ResourceNumber" };

export function isResourceNumber(raw: unknown): raw is T_ResourceNumber {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 24;
}
export function makeResourceNumber(raw: unknown): T_ResourceNumber | Refusal {
  return isResourceNumber(raw) ? raw : new Refusal("", "ResourceNumber", raw);
}

export function decodeResourceNumber(raw: unknown): T_ResourceNumber | Refusal {
  return makeResourceNumber(raw);
}

export type T_ResourceFilter = string & { readonly [brand]: "Service.ResourceFilter" };

export function isResourceFilter(raw: unknown): raw is T_ResourceFilter {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 64;
}
export function makeResourceFilter(raw: unknown): T_ResourceFilter | Refusal {
  return isResourceFilter(raw) ? raw : new Refusal("", "ResourceFilter", raw);
}

export function decodeResourceFilter(raw: unknown): T_ResourceFilter | Refusal {
  return makeResourceFilter(raw);
}

export type T_ResourcePage = number & { readonly [brand]: "Service.ResourcePage" };

export function isResourcePage(raw: unknown): raw is T_ResourcePage {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 1 && raw <= 1000;
}
export function makeResourcePage(raw: unknown): T_ResourcePage | Refusal {
  return isResourcePage(raw) ? raw : new Refusal("", "ResourcePage", raw);
}

export function decodeResourcePage(raw: unknown): T_ResourcePage | Refusal {
  return makeResourcePage(raw);
}

export type T_ExtensionResource = { readonly plugin: T_ResourceName; readonly version: T_ResourceName; readonly digest: T_ResourceName; readonly remote: T_ResourceName; readonly view: T_ResourceName; readonly item?: T_ResourceNumber; readonly filter?: T_ResourceFilter; readonly page: T_ResourcePage };

export function decodeExtensionResource(raw: unknown): T_ExtensionResource | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["plugin", "version", "digest", "remote", "view", "item", "filter", "page"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "plugin")) return new Refusal("plugin", "required");
  const v_plugin = decodeResourceName(raw["plugin"]);
  if (v_plugin instanceof Refusal) return v_plugin.at("plugin");
  if (!Object.hasOwn(raw, "version")) return new Refusal("version", "required");
  const v_version = decodeResourceName(raw["version"]);
  if (v_version instanceof Refusal) return v_version.at("version");
  if (!Object.hasOwn(raw, "digest")) return new Refusal("digest", "required");
  const v_digest = decodeResourceName(raw["digest"]);
  if (v_digest instanceof Refusal) return v_digest.at("digest");
  if (!Object.hasOwn(raw, "remote")) return new Refusal("remote", "required");
  const v_remote = decodeResourceName(raw["remote"]);
  if (v_remote instanceof Refusal) return v_remote.at("remote");
  if (!Object.hasOwn(raw, "view")) return new Refusal("view", "required");
  const v_view = decodeResourceName(raw["view"]);
  if (v_view instanceof Refusal) return v_view.at("view");
  const v_item = Object.hasOwn(raw, "item") ? decodeResourceNumber(raw["item"]) : undefined;
  if (v_item instanceof Refusal) return v_item.at("item");
  const v_filter = Object.hasOwn(raw, "filter") ? decodeResourceFilter(raw["filter"]) : undefined;
  if (v_filter instanceof Refusal) return v_filter.at("filter");
  if (!Object.hasOwn(raw, "page")) return new Refusal("page", "required");
  const v_page = decodeResourcePage(raw["page"]);
  if (v_page instanceof Refusal) return v_page.at("page");
  return { plugin: v_plugin, version: v_version, digest: v_digest, remote: v_remote, view: v_view, ...(v_item === undefined ? {} : { item: v_item }), ...(v_filter === undefined ? {} : { filter: v_filter }), page: v_page };
}

export type T_ExtensionAsk = { readonly session: T_Id; readonly resource?: T_ExtensionResource };

export function decodeExtensionAsk(raw: unknown): T_ExtensionAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "resource"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_resource = Object.hasOwn(raw, "resource") ? decodeExtensionResource(raw["resource"]) : undefined;
  if (v_resource instanceof Refusal) return v_resource.at("resource");
  return { session: v_session, ...(v_resource === undefined ? {} : { resource: v_resource }) };
}

export type T_FileAsk = { readonly session: T_Id; readonly path: T_FileName; readonly offset?: T_Count; readonly revision?: T_Detail };

export function decodeFileAsk(raw: unknown): T_FileAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "path", "offset", "revision"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "path")) return new Refusal("path", "required");
  const v_path = decodeFileName(raw["path"]);
  if (v_path instanceof Refusal) return v_path.at("path");
  const v_offset = Object.hasOwn(raw, "offset") ? decodeCount(raw["offset"]) : undefined;
  if (v_offset instanceof Refusal) return v_offset.at("offset");
  const v_revision = Object.hasOwn(raw, "revision") ? decodeDetail(raw["revision"]) : undefined;
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  return { session: v_session, path: v_path, ...(v_offset === undefined ? {} : { offset: v_offset }), ...(v_revision === undefined ? {} : { revision: v_revision }) };
}

export type T_FileBlob = { readonly path: T_FileName; readonly oid: T_UploadDigest };

export function decodeFileBlob(raw: unknown): T_FileBlob | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["path", "oid"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "path")) return new Refusal("path", "required");
  const v_path = decodeFileName(raw["path"]);
  if (v_path instanceof Refusal) return v_path.at("path");
  if (!Object.hasOwn(raw, "oid")) return new Refusal("oid", "required");
  const v_oid = decodeUploadDigest(raw["oid"]);
  if (v_oid instanceof Refusal) return v_oid.at("oid");
  return { path: v_path, oid: v_oid };
}

export type T_FileBlobAsk = { readonly session: T_Id; readonly path: T_FileName };

export function decodeFileBlobAsk(raw: unknown): T_FileBlobAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "path"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "path")) return new Refusal("path", "required");
  const v_path = decodeFileName(raw["path"]);
  if (v_path instanceof Refusal) return v_path.at("path");
  return { session: v_session, path: v_path };
}

export type T_FileText = string & { readonly [brand]: "Service.FileText" };

export function isFileText(raw: unknown): raw is T_FileText {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 524288;
}
export function makeFileText(raw: unknown): T_FileText | Refusal {
  return isFileText(raw) ? raw : new Refusal("", "FileText", raw);
}

export function decodeFileText(raw: unknown): T_FileText | Refusal {
  return makeFileText(raw);
}

export type T_FileDiff = { readonly text: T_FileText; readonly limited: T_CallFlag; readonly mark: T_Id };

export function decodeFileDiff(raw: unknown): T_FileDiff | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["text", "limited", "mark"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodeFileText(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  if (!Object.hasOwn(raw, "limited")) return new Refusal("limited", "required");
  const v_limited = decodeCallFlag(raw["limited"]);
  if (v_limited instanceof Refusal) return v_limited.at("limited");
  if (!Object.hasOwn(raw, "mark")) return new Refusal("mark", "required");
  const v_mark = decodeId(raw["mark"]);
  if (v_mark instanceof Refusal) return v_mark.at("mark");
  return { text: v_text, limited: v_limited, mark: v_mark };
}

export type T_FileNames = readonly T_FileName[];

export function decodeFileNames(raw: unknown): T_FileNames | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 20) return new Refusal("", "length <= 20", raw.length);
  const values = new Array<T_FileName>();
  for (const item of raw) {
    const value = decodeFileName(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_FilePart = { readonly size: T_Count; readonly revision: T_Detail; readonly text: T_FileText; readonly media?: T_Detail; readonly binary?: T_CallFlag; readonly limited?: T_CallFlag; readonly next?: T_Count };

export function decodeFilePart(raw: unknown): T_FilePart | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["size", "revision", "text", "media", "binary", "limited", "next"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "size")) return new Refusal("size", "required");
  const v_size = decodeCount(raw["size"]);
  if (v_size instanceof Refusal) return v_size.at("size");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeDetail(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodeFileText(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  const v_media = Object.hasOwn(raw, "media") ? decodeDetail(raw["media"]) : undefined;
  if (v_media instanceof Refusal) return v_media.at("media");
  const v_binary = Object.hasOwn(raw, "binary") ? decodeCallFlag(raw["binary"]) : undefined;
  if (v_binary instanceof Refusal) return v_binary.at("binary");
  const v_limited = Object.hasOwn(raw, "limited") ? decodeCallFlag(raw["limited"]) : undefined;
  if (v_limited instanceof Refusal) return v_limited.at("limited");
  const v_next = Object.hasOwn(raw, "next") ? decodeCount(raw["next"]) : undefined;
  if (v_next instanceof Refusal) return v_next.at("next");
  return { size: v_size, revision: v_revision, text: v_text, ...(v_media === undefined ? {} : { media: v_media }), ...(v_binary === undefined ? {} : { binary: v_binary }), ...(v_limited === undefined ? {} : { limited: v_limited }), ...(v_next === undefined ? {} : { next: v_next }) };
}

export type T_FileQuery = string & { readonly [brand]: "Service.FileQuery" };

export function isFileQuery(raw: unknown): raw is T_FileQuery {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 256;
}
export function makeFileQuery(raw: unknown): T_FileQuery | Refusal {
  return isFileQuery(raw) ? raw : new Refusal("", "FileQuery", raw);
}

export function decodeFileQuery(raw: unknown): T_FileQuery | Refusal {
  return makeFileQuery(raw);
}

export type T_Files = { readonly files: T_FileNames };

export function decodeFiles(raw: unknown): T_Files | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["files"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "files")) return new Refusal("files", "required");
  const v_files = decodeFileNames(raw["files"]);
  if (v_files instanceof Refusal) return v_files.at("files");
  return { files: v_files };
}

export type T_FilesAsk = { readonly session: T_Id; readonly query: T_FileQuery };

export function decodeFilesAsk(raw: unknown): T_FilesAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "query"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "query")) return new Refusal("query", "required");
  const v_query = decodeFileQuery(raw["query"]);
  if (v_query instanceof Refusal) return v_query.at("query");
  return { session: v_session, query: v_query };
}
