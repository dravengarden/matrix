// Generated from contract.tsp. Do not edit.
export * from "./contract.part4.generated.ts";
import { Refusal, record, refusal, newer, type T_WaitingTag, decodeWaitingTag, type T_Wait, decodeWait, type T_Body, decodeBody, type T_Detail, decodeDetail, type T_Id, decodeId, type T_Approval, decodeApproval, type T_HeldReason, decodeHeldReason, type T_Held, decodeHeld, type T_Unknown, decodeUnknown, type T_CallOrigin, decodeCallOrigin, type T_Steers, decodeSteers, type T_PromptText, decodePromptText, type T_Attachments, decodeAttachments, type T_CallFlag, decodeCallFlag, array, type T_StoppedQueue, decodeStoppedQueue, type T_RecordTag, decodeRecordTag, type T_Summary, decodeSummary, type T_PageCursor, decodePageCursor, type T_UploadDigest, decodeUploadDigest, type T_LookupResultTag, decodeLookupResultTag, type T_SessionInfo, decodeSessionInfo, type T_DraftPage, decodeDraftPage, type T_Stored, decodeStored, type T_ReplyPage, decodeReplyPage, type T_Accepted, decodeAccepted, type T_Problem, decodeProblem, type T_Request, decodeRequest, brand, type T_Count, decodeCount, type T_FileName, decodeFileName, type T_AnswerInput, decodeAnswerInput, type T_FrameText, decodeFrameText } from "./contract.part4.generated.ts";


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

export type T_Entry = { readonly origin?: T_CallOrigin; readonly from_session?: T_Id; readonly steers?: T_Steers; readonly prompt: T_Id; readonly text: T_PromptText; readonly content?: T_Attachments; readonly state: T_Visible; readonly moved?: T_CallFlag };

export function decodeEntry(raw: unknown): T_Entry | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["origin", "from_session", "steers", "prompt", "text", "content", "state", "moved"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_origin = Object.hasOwn(raw, "origin") ? decodeCallOrigin(raw["origin"]) : undefined;
  if (v_origin instanceof Refusal) return v_origin.at("origin");
  const v_from_session = Object.hasOwn(raw, "from_session") ? decodeId(raw["from_session"]) : undefined;
  if (v_from_session instanceof Refusal) return v_from_session.at("from_session");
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
  return { ...(v_origin === undefined ? {} : { origin: v_origin }), ...(v_from_session === undefined ? {} : { from_session: v_from_session }), ...(v_steers === undefined ? {} : { steers: v_steers }), prompt: v_prompt, text: v_text, ...(v_content === undefined ? {} : { content: v_content }), state: v_state, ...(v_moved === undefined ? {} : { moved: v_moved }) };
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

export type T_Editing = { readonly id: T_Id; readonly token: T_Id };

export function decodeEditing(raw: unknown): T_Editing | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "token"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "token")) return new Refusal("token", "required");
  const v_token = decodeId(raw["token"]);
  if (v_token instanceof Refusal) return v_token.at("token");
  return { id: v_id, token: v_token };
}

export type T_QueueView = { readonly prompts: T_StoppedQueue; readonly editing?: T_Editing };

export function decodeQueueView(raw: unknown): T_QueueView | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["prompts", "editing"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "prompts")) return new Refusal("prompts", "required");
  const v_prompts = decodeStoppedQueue(raw["prompts"]);
  if (v_prompts instanceof Refusal) return v_prompts.at("prompts");
  const v_editing = Object.hasOwn(raw, "editing") ? decodeEditing(raw["editing"]) : undefined;
  if (v_editing instanceof Refusal) return v_editing.at("editing");
  return { prompts: v_prompts, ...(v_editing === undefined ? {} : { editing: v_editing }) };
}

export type T_RecordPage = { readonly tag: T_RecordTag; readonly summary: T_Summary; readonly items: T_Entries; readonly next?: T_PageCursor; readonly stopped_queue?: T_QueueView; readonly queue?: T_QueueView; readonly pause_mark?: T_UploadDigest };

export function decodeRecordPage(raw: unknown): T_RecordPage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "summary", "items", "next", "stopped_queue", "queue", "pause_mark"];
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
  const v_pause_mark = Object.hasOwn(raw, "pause_mark") ? decodeUploadDigest(raw["pause_mark"]) : undefined;
  if (v_pause_mark instanceof Refusal) return v_pause_mark.at("pause_mark");
  return { tag: v_tag, summary: v_summary, items: v_items, ...(v_next === undefined ? {} : { next: v_next }), ...(v_stopped_queue === undefined ? {} : { stopped_queue: v_stopped_queue }), ...(v_queue === undefined ? {} : { queue: v_queue }), ...(v_pause_mark === undefined ? {} : { pause_mark: v_pause_mark }) };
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

export type T_DefaultField = "project" | "machine" | "runtime_machine" | "default_agent_id" | "provider" | "preset" | "review_directory" | "language_servers";

export function decodeDefaultField(raw: unknown): T_DefaultField | Refusal {
  return raw === "project" || raw === "machine" || raw === "runtime_machine" || raw === "default_agent_id" || raw === "provider" || raw === "preset" || raw === "review_directory" || raw === "language_servers" ? raw : new Refusal("", "project | machine | runtime_machine | default_agent_id | provider | preset | review_directory | language_servers", raw);
}

export type T_DefaultText = string & { readonly [brand]: "Service.DefaultText" };

export function isDefaultText(raw: unknown): raw is T_DefaultText {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 1024;
}
export function makeDefaultText(raw: unknown): T_DefaultText | Refusal {
  return isDefaultText(raw) ? raw : new Refusal("", "DefaultText", raw);
}

export function decodeDefaultText(raw: unknown): T_DefaultText | Refusal {
  return makeDefaultText(raw);
}

export type T_DeliveryMode = "steer" | "tool_boundary" | "next_turn";

export function decodeDeliveryMode(raw: unknown): T_DeliveryMode | Refusal {
  return raw === "steer" || raw === "tool_boundary" || raw === "next_turn" ? raw : new Refusal("", "steer | tool_boundary | next_turn", raw);
}

export type T_DeliveryPolicy = { readonly mode: T_DeliveryMode; readonly revision: T_Count };

export function decodeDeliveryPolicy(raw: unknown): T_DeliveryPolicy | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["mode", "revision"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "mode")) return new Refusal("mode", "required");
  const v_mode = decodeDeliveryMode(raw["mode"]);
  if (v_mode instanceof Refusal) return v_mode.at("mode");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  return { mode: v_mode, revision: v_revision };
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

export type T_Presentation = { readonly path: T_FileName; readonly revision: T_Detail; readonly summary?: T_Body; readonly agent_title: T_CallFlag; readonly feedback: T_CallFlag };

export function decodePresentation(raw: unknown): T_Presentation | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["path", "revision", "summary", "agent_title", "feedback"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "path")) return new Refusal("path", "required");
  const v_path = decodeFileName(raw["path"]);
  if (v_path instanceof Refusal) return v_path.at("path");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeDetail(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  const v_summary = Object.hasOwn(raw, "summary") ? decodeBody(raw["summary"]) : undefined;
  if (v_summary instanceof Refusal) return v_summary.at("summary");
  if (!Object.hasOwn(raw, "agent_title")) return new Refusal("agent_title", "required");
  const v_agent_title = decodeCallFlag(raw["agent_title"]);
  if (v_agent_title instanceof Refusal) return v_agent_title.at("agent_title");
  if (!Object.hasOwn(raw, "feedback")) return new Refusal("feedback", "required");
  const v_feedback = decodeCallFlag(raw["feedback"]);
  if (v_feedback instanceof Refusal) return v_feedback.at("feedback");
  return { path: v_path, revision: v_revision, ...(v_summary === undefined ? {} : { summary: v_summary }), agent_title: v_agent_title, feedback: v_feedback };
}

export type T_PinMeta = { readonly presentation?: T_Presentation; readonly unpinned?: T_CallFlag; readonly id: T_Id; readonly session: T_Id; readonly first: T_Count; readonly last: T_Count; readonly digest: T_UploadDigest; readonly title: T_Detail; readonly created: T_Count };

export function decodePinMeta(raw: unknown): T_PinMeta | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["presentation", "unpinned", "id", "session", "first", "last", "digest", "title", "created"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_presentation = Object.hasOwn(raw, "presentation") ? decodePresentation(raw["presentation"]) : undefined;
  if (v_presentation instanceof Refusal) return v_presentation.at("presentation");
  const v_unpinned = Object.hasOwn(raw, "unpinned") ? decodeCallFlag(raw["unpinned"]) : undefined;
  if (v_unpinned instanceof Refusal) return v_unpinned.at("unpinned");
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "first")) return new Refusal("first", "required");
  const v_first = decodeCount(raw["first"]);
  if (v_first instanceof Refusal) return v_first.at("first");
  if (!Object.hasOwn(raw, "last")) return new Refusal("last", "required");
  const v_last = decodeCount(raw["last"]);
  if (v_last instanceof Refusal) return v_last.at("last");
  if (!Object.hasOwn(raw, "digest")) return new Refusal("digest", "required");
  const v_digest = decodeUploadDigest(raw["digest"]);
  if (v_digest instanceof Refusal) return v_digest.at("digest");
  if (!Object.hasOwn(raw, "title")) return new Refusal("title", "required");
  const v_title = decodeDetail(raw["title"]);
  if (v_title instanceof Refusal) return v_title.at("title");
  if (!Object.hasOwn(raw, "created")) return new Refusal("created", "required");
  const v_created = decodeCount(raw["created"]);
  if (v_created instanceof Refusal) return v_created.at("created");
  return { ...(v_presentation === undefined ? {} : { presentation: v_presentation }), ...(v_unpinned === undefined ? {} : { unpinned: v_unpinned }), id: v_id, session: v_session, first: v_first, last: v_last, digest: v_digest, title: v_title, created: v_created };
}

export type T_PinRows = readonly T_PinMeta[];

export function decodePinRows(raw: unknown): T_PinRows | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 128) return new Refusal("", "length <= 128", raw.length);
  const values = new Array<T_PinMeta>();
  for (const item of raw) {
    const value = decodePinMeta(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_DocumentList = { readonly docs: T_PinRows; readonly before?: T_Count };

export function decodeDocumentList(raw: unknown): T_DocumentList | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["docs", "before"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "docs")) return new Refusal("docs", "required");
  const v_docs = decodePinRows(raw["docs"]);
  if (v_docs instanceof Refusal) return v_docs.at("docs");
  const v_before = Object.hasOwn(raw, "before") ? decodeCount(raw["before"]) : undefined;
  if (v_before instanceof Refusal) return v_before.at("before");
  return { docs: v_docs, ...(v_before === undefined ? {} : { before: v_before }) };
}

export type T_DocumentRead = { readonly trashed: T_CallFlag; readonly before?: T_Count };

export function decodeDocumentRead(raw: unknown): T_DocumentRead | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["trashed", "before"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "trashed")) return new Refusal("trashed", "required");
  const v_trashed = decodeCallFlag(raw["trashed"]);
  if (v_trashed instanceof Refusal) return v_trashed.at("trashed");
  const v_before = Object.hasOwn(raw, "before") ? decodeCount(raw["before"]) : undefined;
  if (v_before instanceof Refusal) return v_before.at("before");
  return { trashed: v_trashed, ...(v_before === undefined ? {} : { before: v_before }) };
}

export type T_DraftGone = { readonly id: T_Id; readonly revision: T_Count };

export function decodeDraftGone(raw: unknown): T_DraftGone | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "revision"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  return { id: v_id, revision: v_revision };
}

export type T_DraftIds = readonly T_Id[];

export function decodeDraftIds(raw: unknown): T_DraftIds | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 100) return new Refusal("", "length <= 100", raw.length);
  const values = new Array<T_Id>();
  for (const item of raw) {
    const value = decodeId(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_DraftOrder = { readonly session: T_Id; readonly expected: T_Count; readonly order: T_DraftIds };

export function decodeDraftOrder(raw: unknown): T_DraftOrder | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "expected", "order"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "expected")) return new Refusal("expected", "required");
  const v_expected = decodeCount(raw["expected"]);
  if (v_expected instanceof Refusal) return v_expected.at("expected");
  if (!Object.hasOwn(raw, "order")) return new Refusal("order", "required");
  const v_order = decodeDraftIds(raw["order"]);
  if (v_order instanceof Refusal) return v_order.at("order");
  return { session: v_session, expected: v_expected, order: v_order };
}

export type T_DraftsGone = readonly T_DraftGone[];

export function decodeDraftsGone(raw: unknown): T_DraftsGone | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 500) return new Refusal("", "length <= 500", raw.length);
  const values = new Array<T_DraftGone>();
  for (const item of raw) {
    const value = decodeDraftGone(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_EraseTag = "erase";

export function decodeEraseTag(raw: unknown): T_EraseTag | Refusal {
  return raw === "erase" ? raw : refusal;
}

export type T_TrashItem = { readonly session: T_Id; readonly version: T_Count; readonly content: T_Count };

export function decodeTrashItem(raw: unknown): T_TrashItem | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "version", "content"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "version")) return new Refusal("version", "required");
  const v_version = decodeCount(raw["version"]);
  if (v_version instanceof Refusal) return v_version.at("version");
  if (!Object.hasOwn(raw, "content")) return new Refusal("content", "required");
  const v_content = decodeCount(raw["content"]);
  if (v_content instanceof Refusal) return v_content.at("content");
  return { session: v_session, version: v_version, content: v_content };
}

export type T_TrashItems = readonly T_TrashItem[];

export function decodeTrashItems(raw: unknown): T_TrashItems | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 1000) return new Refusal("", "length <= 1000", raw.length);
  const values = new Array<T_TrashItem>();
  for (const item of raw) {
    const value = decodeTrashItem(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_TrashDraft = { readonly id: T_Id; readonly revision: T_Count; readonly trashed_ms: T_Count };

export function decodeTrashDraft(raw: unknown): T_TrashDraft | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "revision", "trashed_ms"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  if (!Object.hasOwn(raw, "trashed_ms")) return new Refusal("trashed_ms", "required");
  const v_trashed_ms = decodeCount(raw["trashed_ms"]);
  if (v_trashed_ms instanceof Refusal) return v_trashed_ms.at("trashed_ms");
  return { id: v_id, revision: v_revision, trashed_ms: v_trashed_ms };
}

export type T_TrashDrafts = readonly T_TrashDraft[];

export function decodeTrashDrafts(raw: unknown): T_TrashDrafts | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 500) return new Refusal("", "length <= 500", raw.length);
  const values = new Array<T_TrashDraft>();
  for (const item of raw) {
    const value = decodeTrashDraft(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_TrashFolder = { readonly id: T_Id; readonly batch: T_Id; readonly trashed_ms: T_Count };

export function decodeTrashFolder(raw: unknown): T_TrashFolder | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "batch", "trashed_ms"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "batch")) return new Refusal("batch", "required");
  const v_batch = decodeId(raw["batch"]);
  if (v_batch instanceof Refusal) return v_batch.at("batch");
  if (!Object.hasOwn(raw, "trashed_ms")) return new Refusal("trashed_ms", "required");
  const v_trashed_ms = decodeCount(raw["trashed_ms"]);
  if (v_trashed_ms instanceof Refusal) return v_trashed_ms.at("trashed_ms");
  return { id: v_id, batch: v_batch, trashed_ms: v_trashed_ms };
}

export type T_TrashFolders = readonly T_TrashFolder[];

export function decodeTrashFolders(raw: unknown): T_TrashFolders | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 256) return new Refusal("", "length <= 256", raw.length);
  const values = new Array<T_TrashFolder>();
  for (const item of raw) {
    const value = decodeTrashFolder(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_FolderPlan = { readonly revision: T_Count; readonly items: T_TrashFolders };

export function decodeFolderPlan(raw: unknown): T_FolderPlan | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["revision", "items"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  if (!Object.hasOwn(raw, "items")) return new Refusal("items", "required");
  const v_items = decodeTrashFolders(raw["items"]);
  if (v_items instanceof Refusal) return v_items.at("items");
  return { revision: v_revision, items: v_items };
}

export type T_Erase = { readonly tag: T_EraseTag; readonly operation: T_Id; readonly sessions: T_TrashItems; readonly drafts?: T_TrashDrafts; readonly folders?: T_FolderPlan };

export function decodeErase(raw: unknown): T_Erase | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "sessions", "drafts", "folders"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeEraseTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "sessions")) return new Refusal("sessions", "required");
  const v_sessions = decodeTrashItems(raw["sessions"]);
  if (v_sessions instanceof Refusal) return v_sessions.at("sessions");
  const v_drafts = Object.hasOwn(raw, "drafts") ? decodeTrashDrafts(raw["drafts"]) : undefined;
  if (v_drafts instanceof Refusal) return v_drafts.at("drafts");
  const v_folders = Object.hasOwn(raw, "folders") ? decodeFolderPlan(raw["folders"]) : undefined;
  if (v_folders instanceof Refusal) return v_folders.at("folders");
  return { tag: v_tag, operation: v_operation, sessions: v_sessions, ...(v_drafts === undefined ? {} : { drafts: v_drafts }), ...(v_folders === undefined ? {} : { folders: v_folders }) };
}

export type T_ErasedTag = "erased";

export function decodeErasedTag(raw: unknown): T_ErasedTag | Refusal {
  return raw === "erased" ? raw : refusal;
}

export type T_Erased = { readonly tag: T_ErasedTag; readonly operation: T_Id };

export function decodeErased(raw: unknown): T_Erased | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeErasedTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  return { tag: v_tag, operation: v_operation };
}

export type T_Event = { readonly card?: T_PinMeta; readonly position: T_Count; readonly prompt?: T_Id; readonly answer?: T_AnswerInput; readonly frame: T_FrameText };

export function decodeEvent(raw: unknown): T_Event | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["card", "position", "prompt", "answer", "frame"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_card = Object.hasOwn(raw, "card") ? decodePinMeta(raw["card"]) : undefined;
  if (v_card instanceof Refusal) return v_card.at("card");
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
  return { ...(v_card === undefined ? {} : { card: v_card }), position: v_position, ...(v_prompt === undefined ? {} : { prompt: v_prompt }), ...(v_answer === undefined ? {} : { answer: v_answer }), frame: v_frame };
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
