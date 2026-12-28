// Generated from contract.tsp. Do not edit.
export * from "./contract.part2.generated.ts";
import { Refusal, record, refusal, newer, type T_ReevaluateTag, decodeReevaluateTag, type T_Id, decodeId, type T_Detail, decodeDetail, type T_Count, decodeCount, type T_PromptText, decodePromptText, type T_StoppedQueue, decodeStoppedQueue, type T_Attachments, decodeAttachments, type T_CallFlag, decodeCallFlag, type T_DraftMark, decodeDraftMark, type T_Body, decodeBody, type T_PageCursor, decodePageCursor, type T_Fork, decodeFork, type T_ClearConversation, decodeClearConversation, type T_SaveDraft, decodeSaveDraft, type T_DropDraft, decodeDropDraft, type T_Drafts, decodeDrafts, type T_SendNow, decodeSendNow, type T_Clear, decodeClear, type T_Pause, decodePause, type T_Mute, decodeMute, type T_Hibernate, decodeHibernate, type T_Info, decodeInfo, type T_Trash, decodeTrash, type T_Restore, decodeRestore, type T_Rename, decodeRename, type T_SetOption, decodeSetOption, type T_Steer, decodeSteer, type T_EndAnyway, decodeEndAnyway, type T_EndWorker, decodeEndWorker, type T_Dismiss, decodeDismiss, type T_Approve, decodeApprove, type T_InfoTag, decodeInfoTag, array, type T_DraftsTag, decodeDraftsTag, type T_HeldReason, decodeHeldReason, type T_CallView, decodeCallView, type T_FileName, decodeFileName, type T_Again, decodeAgain, type T_Activity, decodeActivity, type T_Start, decodeStart } from "./contract.part2.generated.ts";


export type T_Reevaluate = { readonly tag: T_ReevaluateTag; readonly operation: T_Id; readonly session: T_Id; readonly input_id: T_Detail };

export function decodeReevaluate(raw: unknown): T_Reevaluate | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "input_id"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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

export type T_Create = { readonly tag: T_CreateTag; readonly operation: T_Id; readonly session: T_Id; readonly provider: T_Id; readonly project?: T_Id; readonly first?: T_PromptText; readonly model?: T_Detail; readonly effort?: T_Detail; readonly mode?: T_Id };

export function decodeCreate(raw: unknown): T_Create | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "provider", "project", "first", "model", "effort", "mode"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  const v_first = Object.hasOwn(raw, "first") ? decodePromptText(raw["first"]) : undefined;
  if (v_first instanceof Refusal) return v_first.at("first");
  const v_model = Object.hasOwn(raw, "model") ? decodeDetail(raw["model"]) : undefined;
  if (v_model instanceof Refusal) return v_model.at("model");
  const v_effort = Object.hasOwn(raw, "effort") ? decodeDetail(raw["effort"]) : undefined;
  if (v_effort instanceof Refusal) return v_effort.at("effort");
  const v_mode = Object.hasOwn(raw, "mode") ? decodeId(raw["mode"]) : undefined;
  if (v_mode instanceof Refusal) return v_mode.at("mode");
  return { tag: v_tag, operation: v_operation, session: v_session, provider: v_provider, ...(v_project === undefined ? {} : { project: v_project }), ...(v_first === undefined ? {} : { first: v_first }), ...(v_model === undefined ? {} : { model: v_model }), ...(v_effort === undefined ? {} : { effort: v_effort }), ...(v_mode === undefined ? {} : { mode: v_mode }) };
}

export type T_PromptTag = "prompt";

export function decodePromptTag(raw: unknown): T_PromptTag | Refusal {
  return raw === "prompt" ? raw : refusal;
}

export type T_QueueAction = "send_all" | "drop";

export function decodeQueueAction(raw: unknown): T_QueueAction | Refusal {
  return raw === "send_all" || raw === "drop" ? raw : new Refusal("", "send_all | drop", raw);
}

export type T_QueueChoice = { readonly action: T_QueueAction; readonly prompts: T_StoppedQueue };

export function decodeQueueChoice(raw: unknown): T_QueueChoice | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["action", "prompts"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "action")) return new Refusal("action", "required");
  const v_action = decodeQueueAction(raw["action"]);
  if (v_action instanceof Refusal) return v_action.at("action");
  if (!Object.hasOwn(raw, "prompts")) return new Refusal("prompts", "required");
  const v_prompts = decodeStoppedQueue(raw["prompts"]);
  if (v_prompts instanceof Refusal) return v_prompts.at("prompts");
  return { action: v_action, prompts: v_prompts };
}

export type T_Prompt = { readonly tag: T_PromptTag; readonly operation: T_Id; readonly session: T_Id; readonly text: T_PromptText; readonly content?: T_Attachments; readonly after_stop?: T_QueueChoice; readonly front?: T_CallFlag; readonly draft?: T_DraftMark };

export function decodePrompt(raw: unknown): T_Prompt | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "text", "content", "after_stop", "front", "draft"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodePromptTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodePromptText(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  const v_content = Object.hasOwn(raw, "content") ? decodeAttachments(raw["content"]) : undefined;
  if (v_content instanceof Refusal) return v_content.at("content");
  const v_after_stop = Object.hasOwn(raw, "after_stop") ? decodeQueueChoice(raw["after_stop"]) : undefined;
  if (v_after_stop instanceof Refusal) return v_after_stop.at("after_stop");
  const v_front = Object.hasOwn(raw, "front") ? decodeCallFlag(raw["front"]) : undefined;
  if (v_front instanceof Refusal) return v_front.at("front");
  const v_draft = Object.hasOwn(raw, "draft") ? decodeDraftMark(raw["draft"]) : undefined;
  if (v_draft instanceof Refusal) return v_draft.at("draft");
  return { tag: v_tag, operation: v_operation, session: v_session, text: v_text, ...(v_content === undefined ? {} : { content: v_content }), ...(v_after_stop === undefined ? {} : { after_stop: v_after_stop }), ...(v_front === undefined ? {} : { front: v_front }), ...(v_draft === undefined ? {} : { draft: v_draft }) };
}

export type T_WithdrawTag = "withdraw";

export function decodeWithdrawTag(raw: unknown): T_WithdrawTag | Refusal {
  return raw === "withdraw" ? raw : refusal;
}

export type T_Withdraw = { readonly tag: T_WithdrawTag; readonly operation: T_Id; readonly session: T_Id; readonly prompt: T_Id; readonly to_draft?: T_CallFlag };

export function decodeWithdraw(raw: unknown): T_Withdraw | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "prompt", "to_draft"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeWithdrawTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeId(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  const v_to_draft = Object.hasOwn(raw, "to_draft") ? decodeCallFlag(raw["to_draft"]) : undefined;
  if (v_to_draft instanceof Refusal) return v_to_draft.at("to_draft");
  return { tag: v_tag, operation: v_operation, session: v_session, prompt: v_prompt, ...(v_to_draft === undefined ? {} : { to_draft: v_to_draft }) };
}

export type T_ReplaceTag = "replace";

export function decodeReplaceTag(raw: unknown): T_ReplaceTag | Refusal {
  return raw === "replace" ? raw : refusal;
}

export type T_Replace = { readonly tag: T_ReplaceTag; readonly operation: T_Id; readonly session: T_Id; readonly prompt: T_Id; readonly text: T_Body };

export function decodeReplace(raw: unknown): T_Replace | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "prompt", "text"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeReplaceTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeId(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodeBody(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  return { tag: v_tag, operation: v_operation, session: v_session, prompt: v_prompt, text: v_text };
}

export type T_ReorderTag = "reorder";

export function decodeReorderTag(raw: unknown): T_ReorderTag | Refusal {
  return raw === "reorder" ? raw : refusal;
}

export type T_Reorder = { readonly tag: T_ReorderTag; readonly operation: T_Id; readonly session: T_Id; readonly expected: T_StoppedQueue; readonly prompts: T_StoppedQueue };

export function decodeReorder(raw: unknown): T_Reorder | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "expected", "prompts"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeReorderTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "expected")) return new Refusal("expected", "required");
  const v_expected = decodeStoppedQueue(raw["expected"]);
  if (v_expected instanceof Refusal) return v_expected.at("expected");
  if (!Object.hasOwn(raw, "prompts")) return new Refusal("prompts", "required");
  const v_prompts = decodeStoppedQueue(raw["prompts"]);
  if (v_prompts instanceof Refusal) return v_prompts.at("prompts");
  return { tag: v_tag, operation: v_operation, session: v_session, expected: v_expected, prompts: v_prompts };
}

export type T_StopTag = "stop";

export function decodeStopTag(raw: unknown): T_StopTag | Refusal {
  return raw === "stop" ? raw : refusal;
}

export type T_Stop = { readonly tag: T_StopTag; readonly operation: T_Id; readonly session: T_Id; readonly prompt: T_Id };

export function decodeStop(raw: unknown): T_Stop | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "prompt"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeStopTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeId(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  return { tag: v_tag, operation: v_operation, session: v_session, prompt: v_prompt };
}

export type T_LookupTag = "lookup";

export function decodeLookupTag(raw: unknown): T_LookupTag | Refusal {
  return raw === "lookup" ? raw : refusal;
}

export type T_Lookup = { readonly tag: T_LookupTag; readonly session: T_Id; readonly operation: T_Id };

export function decodeLookup(raw: unknown): T_Lookup | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session", "operation"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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

export type T_ListSessions = { readonly tag: T_ListTag; readonly after?: T_PageCursor };

export function decodeListSessions(raw: unknown): T_ListSessions | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "after"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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

export type T_Request = T_Fork | T_ClearConversation | T_SaveDraft | T_DropDraft | T_Drafts | T_SendNow | T_Clear | T_Pause | T_Mute | T_Hibernate | T_Info | T_Trash | T_Restore | T_Rename | T_SetOption | T_Steer | T_EndAnyway | T_EndWorker | T_Dismiss | T_Reevaluate | T_ReadReply | T_Resume | T_Create | T_Prompt | T_Withdraw | T_Replace | T_Reorder | T_Stop | T_Approve | T_Lookup | T_ListSessions | T_History | T_Reasons;

export function decodeRequest(raw: unknown): T_Request | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "fork": return decodeFork(raw);
    case "clear_conversation": return decodeClearConversation(raw);
    case "save_draft": return decodeSaveDraft(raw);
    case "drop_draft": return decodeDropDraft(raw);
    case "drafts": return decodeDrafts(raw);
    case "send_now": return decodeSendNow(raw);
    case "clear": return decodeClear(raw);
    case "pause": return decodePause(raw);
    case "mute": return decodeMute(raw);
    case "hibernate": return decodeHibernate(raw);
    case "info": return decodeInfo(raw);
    case "trash": return decodeTrash(raw);
    case "restore": return decodeRestore(raw);
    case "rename": return decodeRename(raw);
    case "set_option": return decodeSetOption(raw);
    case "steer": return decodeSteer(raw);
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

export type T_SessionInfo = { readonly tag: T_InfoTag; readonly session: T_Id; readonly machine?: T_Id; readonly account: T_Id; readonly source?: T_Body; readonly directory?: T_Body };

export function decodeSessionInfo(raw: unknown): T_SessionInfo | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session", "machine", "account", "source", "directory"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeInfoTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_machine = Object.hasOwn(raw, "machine") ? decodeId(raw["machine"]) : undefined;
  if (v_machine instanceof Refusal) return v_machine.at("machine");
  if (!Object.hasOwn(raw, "account")) return new Refusal("account", "required");
  const v_account = decodeId(raw["account"]);
  if (v_account instanceof Refusal) return v_account.at("account");
  const v_source = Object.hasOwn(raw, "source") ? decodeBody(raw["source"]) : undefined;
  if (v_source instanceof Refusal) return v_source.at("source");
  const v_directory = Object.hasOwn(raw, "directory") ? decodeBody(raw["directory"]) : undefined;
  if (v_directory instanceof Refusal) return v_directory.at("directory");
  return { tag: v_tag, session: v_session, ...(v_machine === undefined ? {} : { machine: v_machine }), account: v_account, ...(v_source === undefined ? {} : { source: v_source }), ...(v_directory === undefined ? {} : { directory: v_directory }) };
}

export type T_Draft = { readonly id: T_Id; readonly revision: T_Count; readonly text: T_PromptText; readonly content?: T_Attachments };

export function decodeDraft(raw: unknown): T_Draft | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "revision", "text", "content"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodePromptText(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  const v_content = Object.hasOwn(raw, "content") ? decodeAttachments(raw["content"]) : undefined;
  if (v_content instanceof Refusal) return v_content.at("content");
  return { id: v_id, revision: v_revision, text: v_text, ...(v_content === undefined ? {} : { content: v_content }) };
}

export type T_DraftRows = readonly T_Draft[];

export function decodeDraftRows(raw: unknown): T_DraftRows | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 32) return new Refusal("", "length <= 32", raw.length);
  const values = new Array<T_Draft>();
  for (const item of raw) {
    const value = decodeDraft(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_DraftPage = { readonly tag: T_DraftsTag; readonly session: T_Id; readonly items: T_DraftRows; readonly next?: T_PageCursor };

export function decodeDraftPage(raw: unknown): T_DraftPage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session", "items", "next"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeDraftsTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "items")) return new Refusal("items", "required");
  const v_items = decodeDraftRows(raw["items"]);
  if (v_items instanceof Refusal) return v_items.at("items");
  const v_next = Object.hasOwn(raw, "next") ? decodePageCursor(raw["next"]) : undefined;
  if (v_next instanceof Refusal) return v_next.at("next");
  return { tag: v_tag, session: v_session, items: v_items, ...(v_next === undefined ? {} : { next: v_next }) };
}

export type T_StoredTag = "stored";

export function decodeStoredTag(raw: unknown): T_StoredTag | Refusal {
  return raw === "stored" ? raw : refusal;
}

export type T_Stored = { readonly tag: T_StoredTag; readonly session: T_Id; readonly operation: T_Id };

export function decodeStored(raw: unknown): T_Stored | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session", "operation"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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

export type T_SteerTarget = { readonly prompt: T_Id };

export function decodeSteerTarget(raw: unknown): T_SteerTarget | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["prompt"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeId(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  return { prompt: v_prompt };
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

export type T_Forked = { readonly session: T_Id; readonly before: T_Count };

export function decodeForked(raw: unknown): T_Forked | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "before"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "before")) return new Refusal("before", "required");
  const v_before = decodeCount(raw["before"]);
  if (v_before instanceof Refusal) return v_before.at("before");
  return { session: v_session, before: v_before };
}

export type T_HoldReasons = readonly T_Detail[];

export function decodeHoldReasons(raw: unknown): T_HoldReasons | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 16) return new Refusal("", "length <= 16", raw.length);
  const values = new Array<T_Detail>();
  for (const item of raw) {
    const value = decodeDetail(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_UsageContext = { readonly used: T_Count; readonly size: T_Count };

export function decodeUsageContext(raw: unknown): T_UsageContext | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["used", "size"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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

export type T_Summary = { readonly parent?: T_Id; readonly call?: T_CallView; readonly calls_open?: T_Count; readonly steer?: T_SteerTarget; readonly options?: T_SessionOptions; readonly mode?: T_Id; readonly trashed_ms?: T_Count; readonly files?: T_CallFlag; readonly tree?: T_CallFlag; readonly folder?: T_FileName; readonly changes?: T_CallFlag; readonly repository?: T_CallFlag; readonly extensions?: T_CallFlag; readonly pulls?: T_CallFlag; readonly worktree?: T_FileName; readonly calls?: T_CallFlag; readonly commands?: T_Count; readonly muted?: T_CallFlag; readonly forked?: T_Forked; readonly paused?: T_CallFlag; readonly drafts?: T_Count; readonly clear?: T_CallFlag; readonly again?: T_Again; readonly holds?: T_HoldReasons; readonly title: T_Detail; readonly created_ms: T_Count; readonly changed_ms: T_Count; readonly last: T_Count; readonly activity: T_Activity; readonly approvals: T_Count; readonly questions: T_Count; readonly queued: T_Count; readonly context?: T_UsageContext; readonly session: T_Id; readonly provider: T_Id; readonly project?: T_Id; readonly start: T_Start; readonly issue?: T_InputIssue; readonly worker?: T_WorkerView };

export function decodeSummary(raw: unknown): T_Summary | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["parent", "call", "calls_open", "steer", "options", "mode", "trashed_ms", "files", "tree", "folder", "changes", "repository", "extensions", "pulls", "worktree", "calls", "commands", "muted", "forked", "paused", "drafts", "clear", "again", "holds", "title", "created_ms", "changed_ms", "last", "activity", "approvals", "questions", "queued", "context", "session", "provider", "project", "start", "issue", "worker"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_parent = Object.hasOwn(raw, "parent") ? decodeId(raw["parent"]) : undefined;
  if (v_parent instanceof Refusal) return v_parent.at("parent");
  const v_call = Object.hasOwn(raw, "call") ? decodeCallView(raw["call"]) : undefined;
  if (v_call instanceof Refusal) return v_call.at("call");
  const v_calls_open = Object.hasOwn(raw, "calls_open") ? decodeCount(raw["calls_open"]) : undefined;
  if (v_calls_open instanceof Refusal) return v_calls_open.at("calls_open");
  const v_steer = Object.hasOwn(raw, "steer") ? decodeSteerTarget(raw["steer"]) : undefined;
  if (v_steer instanceof Refusal) return v_steer.at("steer");
  const v_options = Object.hasOwn(raw, "options") ? decodeSessionOptions(raw["options"]) : undefined;
  if (v_options instanceof Refusal) return v_options.at("options");
  const v_mode = Object.hasOwn(raw, "mode") ? decodeId(raw["mode"]) : undefined;
  if (v_mode instanceof Refusal) return v_mode.at("mode");
  const v_trashed_ms = Object.hasOwn(raw, "trashed_ms") ? decodeCount(raw["trashed_ms"]) : undefined;
  if (v_trashed_ms instanceof Refusal) return v_trashed_ms.at("trashed_ms");
  const v_files = Object.hasOwn(raw, "files") ? decodeCallFlag(raw["files"]) : undefined;
  if (v_files instanceof Refusal) return v_files.at("files");
  const v_tree = Object.hasOwn(raw, "tree") ? decodeCallFlag(raw["tree"]) : undefined;
  if (v_tree instanceof Refusal) return v_tree.at("tree");
  const v_folder = Object.hasOwn(raw, "folder") ? decodeFileName(raw["folder"]) : undefined;
  if (v_folder instanceof Refusal) return v_folder.at("folder");
  const v_changes = Object.hasOwn(raw, "changes") ? decodeCallFlag(raw["changes"]) : undefined;
  if (v_changes instanceof Refusal) return v_changes.at("changes");
  const v_repository = Object.hasOwn(raw, "repository") ? decodeCallFlag(raw["repository"]) : undefined;
  if (v_repository instanceof Refusal) return v_repository.at("repository");
  const v_extensions = Object.hasOwn(raw, "extensions") ? decodeCallFlag(raw["extensions"]) : undefined;
  if (v_extensions instanceof Refusal) return v_extensions.at("extensions");
  const v_pulls = Object.hasOwn(raw, "pulls") ? decodeCallFlag(raw["pulls"]) : undefined;
  if (v_pulls instanceof Refusal) return v_pulls.at("pulls");
  const v_worktree = Object.hasOwn(raw, "worktree") ? decodeFileName(raw["worktree"]) : undefined;
  if (v_worktree instanceof Refusal) return v_worktree.at("worktree");
  const v_calls = Object.hasOwn(raw, "calls") ? decodeCallFlag(raw["calls"]) : undefined;
  if (v_calls instanceof Refusal) return v_calls.at("calls");
  const v_commands = Object.hasOwn(raw, "commands") ? decodeCount(raw["commands"]) : undefined;
  if (v_commands instanceof Refusal) return v_commands.at("commands");
  const v_muted = Object.hasOwn(raw, "muted") ? decodeCallFlag(raw["muted"]) : undefined;
  if (v_muted instanceof Refusal) return v_muted.at("muted");
  const v_forked = Object.hasOwn(raw, "forked") ? decodeForked(raw["forked"]) : undefined;
  if (v_forked instanceof Refusal) return v_forked.at("forked");
  const v_paused = Object.hasOwn(raw, "paused") ? decodeCallFlag(raw["paused"]) : undefined;
  if (v_paused instanceof Refusal) return v_paused.at("paused");
  const v_drafts = Object.hasOwn(raw, "drafts") ? decodeCount(raw["drafts"]) : undefined;
  if (v_drafts instanceof Refusal) return v_drafts.at("drafts");
  const v_clear = Object.hasOwn(raw, "clear") ? decodeCallFlag(raw["clear"]) : undefined;
  if (v_clear instanceof Refusal) return v_clear.at("clear");
  const v_again = Object.hasOwn(raw, "again") ? decodeAgain(raw["again"]) : undefined;
  if (v_again instanceof Refusal) return v_again.at("again");
  const v_holds = Object.hasOwn(raw, "holds") ? decodeHoldReasons(raw["holds"]) : undefined;
  if (v_holds instanceof Refusal) return v_holds.at("holds");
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
  return { ...(v_parent === undefined ? {} : { parent: v_parent }), ...(v_call === undefined ? {} : { call: v_call }), ...(v_calls_open === undefined ? {} : { calls_open: v_calls_open }), ...(v_steer === undefined ? {} : { steer: v_steer }), ...(v_options === undefined ? {} : { options: v_options }), ...(v_mode === undefined ? {} : { mode: v_mode }), ...(v_trashed_ms === undefined ? {} : { trashed_ms: v_trashed_ms }), ...(v_files === undefined ? {} : { files: v_files }), ...(v_tree === undefined ? {} : { tree: v_tree }), ...(v_folder === undefined ? {} : { folder: v_folder }), ...(v_changes === undefined ? {} : { changes: v_changes }), ...(v_repository === undefined ? {} : { repository: v_repository }), ...(v_extensions === undefined ? {} : { extensions: v_extensions }), ...(v_pulls === undefined ? {} : { pulls: v_pulls }), ...(v_worktree === undefined ? {} : { worktree: v_worktree }), ...(v_calls === undefined ? {} : { calls: v_calls }), ...(v_commands === undefined ? {} : { commands: v_commands }), ...(v_muted === undefined ? {} : { muted: v_muted }), ...(v_forked === undefined ? {} : { forked: v_forked }), ...(v_paused === undefined ? {} : { paused: v_paused }), ...(v_drafts === undefined ? {} : { drafts: v_drafts }), ...(v_clear === undefined ? {} : { clear: v_clear }), ...(v_again === undefined ? {} : { again: v_again }), ...(v_holds === undefined ? {} : { holds: v_holds }), title: v_title, created_ms: v_created_ms, changed_ms: v_changed_ms, last: v_last, activity: v_activity, approvals: v_approvals, questions: v_questions, queued: v_queued, ...(v_context === undefined ? {} : { context: v_context }), session: v_session, provider: v_provider, ...(v_project === undefined ? {} : { project: v_project }), start: v_start, ...(v_issue === undefined ? {} : { issue: v_issue }), ...(v_worker === undefined ? {} : { worker: v_worker }) };
}

export type T_SteerState = "waiting" | "sending" | "taken" | "not_delivered" | "unclear";

export function decodeSteerState(raw: unknown): T_SteerState | Refusal {
  return raw === "waiting" || raw === "sending" || raw === "taken" || raw === "not_delivered" || raw === "unclear" ? raw : new Refusal("", "waiting | sending | taken | not_delivered | unclear", raw);
}
