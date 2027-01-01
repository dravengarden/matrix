// Generated from contract.tsp. Do not edit.
export * from "./contract.part3.generated.ts";
import { Refusal, record, refusal, newer, type T_WithdrawTag, decodeWithdrawTag, type T_Id, decodeId, type T_CallFlag, decodeCallFlag, type T_Body, decodeBody, type T_StoppedQueue, decodeStoppedQueue, type T_PageCursor, decodePageCursor, type T_Fork, decodeFork, type T_ClearConversation, decodeClearConversation, type T_SaveDraft, decodeSaveDraft, type T_DropDraft, decodeDropDraft, type T_Drafts, decodeDrafts, type T_SendNow, decodeSendNow, type T_Clear, decodeClear, type T_Pause, decodePause, type T_Mute, decodeMute, type T_Hibernate, decodeHibernate, type T_Info, decodeInfo, type T_Trash, decodeTrash, type T_Restore, decodeRestore, type T_RestoreShown, decodeRestoreShown, type T_Rename, decodeRename, type T_SetOption, decodeSetOption, type T_Steer, decodeSteer, type T_EndAnyway, decodeEndAnyway, type T_EndWorker, decodeEndWorker, type T_Dismiss, decodeDismiss, type T_Reevaluate, decodeReevaluate, type T_ReadReply, decodeReadReply, type T_Resume, decodeResume, type T_Create, decodeCreate, type T_Prompt, decodePrompt, type T_Approve, decodeApprove, type T_InfoTag, decodeInfoTag, type T_Count, decodeCount, type T_PromptText, decodePromptText, type T_Attachments, decodeAttachments, array, type T_DraftsTag, decodeDraftsTag, type T_ReplyTag, decodeReplyTag, type T_Detail, decodeDetail, type T_DeliveryTarget, decodeDeliveryTarget, type T_HeldReason, decodeHeldReason, type T_Broken, decodeBroken, type T_AutoPolicy, decodeAutoPolicy, type T_AgentRef, decodeAgentRef, type T_CallView, decodeCallView, type T_FileName, decodeFileName, type T_Again, decodeAgain, type T_Activity, decodeActivity, type T_Start, decodeStart } from "./contract.part3.generated.ts";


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

export type T_Stop = { readonly tag: T_StopTag; readonly operation: T_Id; readonly session: T_Id; readonly prompt: T_Id; readonly turn_only?: T_CallFlag };

export function decodeStop(raw: unknown): T_Stop | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "prompt", "turn_only"];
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
  const v_turn_only = Object.hasOwn(raw, "turn_only") ? decodeCallFlag(raw["turn_only"]) : undefined;
  if (v_turn_only instanceof Refusal) return v_turn_only.at("turn_only");
  return { tag: v_tag, operation: v_operation, session: v_session, prompt: v_prompt, ...(v_turn_only === undefined ? {} : { turn_only: v_turn_only }) };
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

export type T_Request = T_Fork | T_ClearConversation | T_SaveDraft | T_DropDraft | T_Drafts | T_SendNow | T_Clear | T_Pause | T_Mute | T_Hibernate | T_Info | T_Trash | T_Restore | T_RestoreShown | T_Rename | T_SetOption | T_Steer | T_EndAnyway | T_EndWorker | T_Dismiss | T_Reevaluate | T_ReadReply | T_Resume | T_Create | T_Prompt | T_Withdraw | T_Replace | T_Reorder | T_Stop | T_Approve | T_Lookup | T_ListSessions | T_History | T_Reasons;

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
    case "restore_shown": return decodeRestoreShown(raw);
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

export type T_DraftDelivery = "back" | "front";

export function decodeDraftDelivery(raw: unknown): T_DraftDelivery | Refusal {
  return raw === "back" || raw === "front" ? raw : new Refusal("", "back | front", raw);
}

export type T_DraftSchedule = { readonly fire_at_ms: T_Count; readonly delivery: T_DraftDelivery };

export function decodeDraftSchedule(raw: unknown): T_DraftSchedule | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["fire_at_ms", "delivery"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "fire_at_ms")) return new Refusal("fire_at_ms", "required");
  const v_fire_at_ms = decodeCount(raw["fire_at_ms"]);
  if (v_fire_at_ms instanceof Refusal) return v_fire_at_ms.at("fire_at_ms");
  if (!Object.hasOwn(raw, "delivery")) return new Refusal("delivery", "required");
  const v_delivery = decodeDraftDelivery(raw["delivery"]);
  if (v_delivery instanceof Refusal) return v_delivery.at("delivery");
  return { fire_at_ms: v_fire_at_ms, delivery: v_delivery };
}

export type T_Draft = { readonly id: T_Id; readonly revision: T_Count; readonly text: T_PromptText; readonly content?: T_Attachments; readonly schedule?: T_DraftSchedule; readonly missed_in_trash?: T_CallFlag };

export function decodeDraft(raw: unknown): T_Draft | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "revision", "text", "content", "schedule", "missed_in_trash"];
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
  const v_schedule = Object.hasOwn(raw, "schedule") ? decodeDraftSchedule(raw["schedule"]) : undefined;
  if (v_schedule instanceof Refusal) return v_schedule.at("schedule");
  const v_missed_in_trash = Object.hasOwn(raw, "missed_in_trash") ? decodeCallFlag(raw["missed_in_trash"]) : undefined;
  if (v_missed_in_trash instanceof Refusal) return v_missed_in_trash.at("missed_in_trash");
  return { id: v_id, revision: v_revision, text: v_text, ...(v_content === undefined ? {} : { content: v_content }), ...(v_schedule === undefined ? {} : { schedule: v_schedule }), ...(v_missed_in_trash === undefined ? {} : { missed_in_trash: v_missed_in_trash }) };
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

export type T_Stored = { readonly tag: T_StoredTag; readonly session: T_Id; readonly operation: T_Id; readonly trash_version?: T_Count };

export function decodeStored(raw: unknown): T_Stored | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session", "operation", "trash_version"];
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
  const v_trash_version = Object.hasOwn(raw, "trash_version") ? decodeCount(raw["trash_version"]) : undefined;
  if (v_trash_version instanceof Refusal) return v_trash_version.at("trash_version");
  return { tag: v_tag, session: v_session, operation: v_operation, ...(v_trash_version === undefined ? {} : { trash_version: v_trash_version }) };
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

export type T_Updating = { readonly source: T_Detail; readonly target: T_Detail; readonly automatic: T_CallFlag; readonly since: T_Count };

export function decodeUpdating(raw: unknown): T_Updating | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["source", "target", "automatic", "since"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "source")) return new Refusal("source", "required");
  const v_source = decodeDetail(raw["source"]);
  if (v_source instanceof Refusal) return v_source.at("source");
  if (!Object.hasOwn(raw, "target")) return new Refusal("target", "required");
  const v_target = decodeDetail(raw["target"]);
  if (v_target instanceof Refusal) return v_target.at("target");
  if (!Object.hasOwn(raw, "automatic")) return new Refusal("automatic", "required");
  const v_automatic = decodeCallFlag(raw["automatic"]);
  if (v_automatic instanceof Refusal) return v_automatic.at("automatic");
  if (!Object.hasOwn(raw, "since")) return new Refusal("since", "required");
  const v_since = decodeCount(raw["since"]);
  if (v_since instanceof Refusal) return v_since.at("since");
  return { source: v_source, target: v_target, automatic: v_automatic, since: v_since };
}

export type T_SplitPlace = { readonly runtime: T_Id; readonly files: T_Id };

export function decodeSplitPlace(raw: unknown): T_SplitPlace | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["runtime", "files"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "runtime")) return new Refusal("runtime", "required");
  const v_runtime = decodeId(raw["runtime"]);
  if (v_runtime instanceof Refusal) return v_runtime.at("runtime");
  if (!Object.hasOwn(raw, "files")) return new Refusal("files", "required");
  const v_files = decodeId(raw["files"]);
  if (v_files instanceof Refusal) return v_files.at("files");
  return { runtime: v_runtime, files: v_files };
}

export type T_Watching = { readonly count: T_Count; readonly oldest: T_Count; readonly inputs?: T_Count };

export function decodeWatching(raw: unknown): T_Watching | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["count", "oldest", "inputs"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "count")) return new Refusal("count", "required");
  const v_count = decodeCount(raw["count"]);
  if (v_count instanceof Refusal) return v_count.at("count");
  if (!Object.hasOwn(raw, "oldest")) return new Refusal("oldest", "required");
  const v_oldest = decodeCount(raw["oldest"]);
  if (v_oldest instanceof Refusal) return v_oldest.at("oldest");
  const v_inputs = Object.hasOwn(raw, "inputs") ? decodeCount(raw["inputs"]) : undefined;
  if (v_inputs instanceof Refusal) return v_inputs.at("inputs");
  return { count: v_count, oldest: v_oldest, ...(v_inputs === undefined ? {} : { inputs: v_inputs }) };
}

export type T_UpdatePlan = { readonly source: T_Detail; readonly target: T_Detail; readonly epoch: T_Count; readonly current: T_Detail; readonly version: T_Detail; readonly scheduled: T_CallFlag };

export function decodeUpdatePlan(raw: unknown): T_UpdatePlan | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["source", "target", "epoch", "current", "version", "scheduled"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "source")) return new Refusal("source", "required");
  const v_source = decodeDetail(raw["source"]);
  if (v_source instanceof Refusal) return v_source.at("source");
  if (!Object.hasOwn(raw, "target")) return new Refusal("target", "required");
  const v_target = decodeDetail(raw["target"]);
  if (v_target instanceof Refusal) return v_target.at("target");
  if (!Object.hasOwn(raw, "epoch")) return new Refusal("epoch", "required");
  const v_epoch = decodeCount(raw["epoch"]);
  if (v_epoch instanceof Refusal) return v_epoch.at("epoch");
  if (!Object.hasOwn(raw, "current")) return new Refusal("current", "required");
  const v_current = decodeDetail(raw["current"]);
  if (v_current instanceof Refusal) return v_current.at("current");
  if (!Object.hasOwn(raw, "version")) return new Refusal("version", "required");
  const v_version = decodeDetail(raw["version"]);
  if (v_version instanceof Refusal) return v_version.at("version");
  if (!Object.hasOwn(raw, "scheduled")) return new Refusal("scheduled", "required");
  const v_scheduled = decodeCallFlag(raw["scheduled"]);
  if (v_scheduled instanceof Refusal) return v_scheduled.at("scheduled");
  return { source: v_source, target: v_target, epoch: v_epoch, current: v_current, version: v_version, scheduled: v_scheduled };
}

export type T_SteerTarget = { readonly prompt: T_Id; readonly checkpoint?: T_CallFlag; readonly target?: T_DeliveryTarget };

export function decodeSteerTarget(raw: unknown): T_SteerTarget | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["prompt", "checkpoint", "target"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeId(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  const v_checkpoint = Object.hasOwn(raw, "checkpoint") ? decodeCallFlag(raw["checkpoint"]) : undefined;
  if (v_checkpoint instanceof Refusal) return v_checkpoint.at("checkpoint");
  const v_target = Object.hasOwn(raw, "target") ? decodeDeliveryTarget(raw["target"]) : undefined;
  if (v_target instanceof Refusal) return v_target.at("target");
  return { prompt: v_prompt, ...(v_checkpoint === undefined ? {} : { checkpoint: v_checkpoint }), ...(v_target === undefined ? {} : { target: v_target }) };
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

export type T_UsageContext = { readonly used: T_Count; readonly size: T_Count; readonly observed_at_ms?: T_Count };

export function decodeUsageContext(raw: unknown): T_UsageContext | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["used", "size", "observed_at_ms"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "used")) return new Refusal("used", "required");
  const v_used = decodeCount(raw["used"]);
  if (v_used instanceof Refusal) return v_used.at("used");
  if (!Object.hasOwn(raw, "size")) return new Refusal("size", "required");
  const v_size = decodeCount(raw["size"]);
  if (v_size instanceof Refusal) return v_size.at("size");
  const v_observed_at_ms = Object.hasOwn(raw, "observed_at_ms") ? decodeCount(raw["observed_at_ms"]) : undefined;
  if (v_observed_at_ms instanceof Refusal) return v_observed_at_ms.at("observed_at_ms");
  return { used: v_used, size: v_size, ...(v_observed_at_ms === undefined ? {} : { observed_at_ms: v_observed_at_ms }) };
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

export type T_Summary = { readonly task?: T_Id; readonly passive?: T_Count; readonly broken?: T_Broken; readonly updating?: T_Updating; readonly split_place?: T_SplitPlace; readonly background?: T_Count; readonly watching?: T_Watching; readonly review_model?: T_Id; readonly order?: T_Count; readonly automation?: T_Detail; readonly automation_state?: T_Id; readonly trash_root?: T_Count; readonly trash_kept?: T_CallFlag; readonly trash_kept_reason?: T_Detail; readonly trash_version?: T_Count; readonly trash_content?: T_Count; readonly trash_waited_ms?: T_Count; readonly policy_revision?: T_Count; readonly memory_notice?: T_Detail; readonly automatic?: T_AutoPolicy; readonly agent?: T_AgentRef; readonly update?: T_UpdatePlan; readonly login_scope?: T_Id; readonly handoff_version?: T_Count; readonly fork_account?: T_Id; readonly continued_from?: T_Id; readonly handoff_resumed?: T_CallFlag; readonly parent?: T_Id; readonly call?: T_CallView; readonly calls_open?: T_Count; readonly steer?: T_SteerTarget; readonly wrap?: T_DeliveryTarget; readonly options?: T_SessionOptions; readonly mode?: T_Id; readonly trashed_ms?: T_Count; readonly files?: T_CallFlag; readonly tree?: T_CallFlag; readonly folder?: T_FileName; readonly changes?: T_CallFlag; readonly repository?: T_CallFlag; readonly extensions?: T_CallFlag; readonly pulls?: T_CallFlag; readonly worktree?: T_FileName; readonly calls?: T_CallFlag; readonly commands?: T_Count; readonly muted?: T_CallFlag; readonly forked?: T_Forked; readonly paused?: T_CallFlag; readonly drafts?: T_Count; readonly clear?: T_CallFlag; readonly again?: T_Again; readonly holds?: T_HoldReasons; readonly title: T_Detail; readonly created_ms: T_Count; readonly changed_ms: T_Count; readonly last: T_Count; readonly activity: T_Activity; readonly approvals: T_Count; readonly questions: T_Count; readonly queued: T_Count; readonly context?: T_UsageContext; readonly session: T_Id; readonly provider: T_Id; readonly project?: T_Id; readonly start: T_Start; readonly issue?: T_InputIssue; readonly worker?: T_WorkerView };

export function decodeSummary(raw: unknown): T_Summary | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["task", "passive", "broken", "updating", "split_place", "background", "watching", "review_model", "order", "automation", "automation_state", "trash_root", "trash_kept", "trash_kept_reason", "trash_version", "trash_content", "trash_waited_ms", "policy_revision", "memory_notice", "automatic", "agent", "update", "login_scope", "handoff_version", "fork_account", "continued_from", "handoff_resumed", "parent", "call", "calls_open", "steer", "wrap", "options", "mode", "trashed_ms", "files", "tree", "folder", "changes", "repository", "extensions", "pulls", "worktree", "calls", "commands", "muted", "forked", "paused", "drafts", "clear", "again", "holds", "title", "created_ms", "changed_ms", "last", "activity", "approvals", "questions", "queued", "context", "session", "provider", "project", "start", "issue", "worker"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_task = Object.hasOwn(raw, "task") ? decodeId(raw["task"]) : undefined;
  if (v_task instanceof Refusal) return v_task.at("task");
  const v_passive = Object.hasOwn(raw, "passive") ? decodeCount(raw["passive"]) : undefined;
  if (v_passive instanceof Refusal) return v_passive.at("passive");
  const v_broken = Object.hasOwn(raw, "broken") ? decodeBroken(raw["broken"]) : undefined;
  if (v_broken instanceof Refusal) return v_broken.at("broken");
  const v_updating = Object.hasOwn(raw, "updating") ? decodeUpdating(raw["updating"]) : undefined;
  if (v_updating instanceof Refusal) return v_updating.at("updating");
  const v_split_place = Object.hasOwn(raw, "split_place") ? decodeSplitPlace(raw["split_place"]) : undefined;
  if (v_split_place instanceof Refusal) return v_split_place.at("split_place");
  const v_background = Object.hasOwn(raw, "background") ? decodeCount(raw["background"]) : undefined;
  if (v_background instanceof Refusal) return v_background.at("background");
  const v_watching = Object.hasOwn(raw, "watching") ? decodeWatching(raw["watching"]) : undefined;
  if (v_watching instanceof Refusal) return v_watching.at("watching");
  const v_review_model = Object.hasOwn(raw, "review_model") ? decodeId(raw["review_model"]) : undefined;
  if (v_review_model instanceof Refusal) return v_review_model.at("review_model");
  const v_order = Object.hasOwn(raw, "order") ? decodeCount(raw["order"]) : undefined;
  if (v_order instanceof Refusal) return v_order.at("order");
  const v_automation = Object.hasOwn(raw, "automation") ? decodeDetail(raw["automation"]) : undefined;
  if (v_automation instanceof Refusal) return v_automation.at("automation");
  const v_automation_state = Object.hasOwn(raw, "automation_state") ? decodeId(raw["automation_state"]) : undefined;
  if (v_automation_state instanceof Refusal) return v_automation_state.at("automation_state");
  const v_trash_root = Object.hasOwn(raw, "trash_root") ? decodeCount(raw["trash_root"]) : undefined;
  if (v_trash_root instanceof Refusal) return v_trash_root.at("trash_root");
  const v_trash_kept = Object.hasOwn(raw, "trash_kept") ? decodeCallFlag(raw["trash_kept"]) : undefined;
  if (v_trash_kept instanceof Refusal) return v_trash_kept.at("trash_kept");
  const v_trash_kept_reason = Object.hasOwn(raw, "trash_kept_reason") ? decodeDetail(raw["trash_kept_reason"]) : undefined;
  if (v_trash_kept_reason instanceof Refusal) return v_trash_kept_reason.at("trash_kept_reason");
  const v_trash_version = Object.hasOwn(raw, "trash_version") ? decodeCount(raw["trash_version"]) : undefined;
  if (v_trash_version instanceof Refusal) return v_trash_version.at("trash_version");
  const v_trash_content = Object.hasOwn(raw, "trash_content") ? decodeCount(raw["trash_content"]) : undefined;
  if (v_trash_content instanceof Refusal) return v_trash_content.at("trash_content");
  const v_trash_waited_ms = Object.hasOwn(raw, "trash_waited_ms") ? decodeCount(raw["trash_waited_ms"]) : undefined;
  if (v_trash_waited_ms instanceof Refusal) return v_trash_waited_ms.at("trash_waited_ms");
  const v_policy_revision = Object.hasOwn(raw, "policy_revision") ? decodeCount(raw["policy_revision"]) : undefined;
  if (v_policy_revision instanceof Refusal) return v_policy_revision.at("policy_revision");
  const v_memory_notice = Object.hasOwn(raw, "memory_notice") ? decodeDetail(raw["memory_notice"]) : undefined;
  if (v_memory_notice instanceof Refusal) return v_memory_notice.at("memory_notice");
  const v_automatic = Object.hasOwn(raw, "automatic") ? decodeAutoPolicy(raw["automatic"]) : undefined;
  if (v_automatic instanceof Refusal) return v_automatic.at("automatic");
  const v_agent = Object.hasOwn(raw, "agent") ? decodeAgentRef(raw["agent"]) : undefined;
  if (v_agent instanceof Refusal) return v_agent.at("agent");
  const v_update = Object.hasOwn(raw, "update") ? decodeUpdatePlan(raw["update"]) : undefined;
  if (v_update instanceof Refusal) return v_update.at("update");
  const v_login_scope = Object.hasOwn(raw, "login_scope") ? decodeId(raw["login_scope"]) : undefined;
  if (v_login_scope instanceof Refusal) return v_login_scope.at("login_scope");
  const v_handoff_version = Object.hasOwn(raw, "handoff_version") ? decodeCount(raw["handoff_version"]) : undefined;
  if (v_handoff_version instanceof Refusal) return v_handoff_version.at("handoff_version");
  const v_fork_account = Object.hasOwn(raw, "fork_account") ? decodeId(raw["fork_account"]) : undefined;
  if (v_fork_account instanceof Refusal) return v_fork_account.at("fork_account");
  const v_continued_from = Object.hasOwn(raw, "continued_from") ? decodeId(raw["continued_from"]) : undefined;
  if (v_continued_from instanceof Refusal) return v_continued_from.at("continued_from");
  const v_handoff_resumed = Object.hasOwn(raw, "handoff_resumed") ? decodeCallFlag(raw["handoff_resumed"]) : undefined;
  if (v_handoff_resumed instanceof Refusal) return v_handoff_resumed.at("handoff_resumed");
  const v_parent = Object.hasOwn(raw, "parent") ? decodeId(raw["parent"]) : undefined;
  if (v_parent instanceof Refusal) return v_parent.at("parent");
  const v_call = Object.hasOwn(raw, "call") ? decodeCallView(raw["call"]) : undefined;
  if (v_call instanceof Refusal) return v_call.at("call");
  const v_calls_open = Object.hasOwn(raw, "calls_open") ? decodeCount(raw["calls_open"]) : undefined;
  if (v_calls_open instanceof Refusal) return v_calls_open.at("calls_open");
  const v_steer = Object.hasOwn(raw, "steer") ? decodeSteerTarget(raw["steer"]) : undefined;
  if (v_steer instanceof Refusal) return v_steer.at("steer");
  const v_wrap = Object.hasOwn(raw, "wrap") ? decodeDeliveryTarget(raw["wrap"]) : undefined;
  if (v_wrap instanceof Refusal) return v_wrap.at("wrap");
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
  return { ...(v_task === undefined ? {} : { task: v_task }), ...(v_passive === undefined ? {} : { passive: v_passive }), ...(v_broken === undefined ? {} : { broken: v_broken }), ...(v_updating === undefined ? {} : { updating: v_updating }), ...(v_split_place === undefined ? {} : { split_place: v_split_place }), ...(v_background === undefined ? {} : { background: v_background }), ...(v_watching === undefined ? {} : { watching: v_watching }), ...(v_review_model === undefined ? {} : { review_model: v_review_model }), ...(v_order === undefined ? {} : { order: v_order }), ...(v_automation === undefined ? {} : { automation: v_automation }), ...(v_automation_state === undefined ? {} : { automation_state: v_automation_state }), ...(v_trash_root === undefined ? {} : { trash_root: v_trash_root }), ...(v_trash_kept === undefined ? {} : { trash_kept: v_trash_kept }), ...(v_trash_kept_reason === undefined ? {} : { trash_kept_reason: v_trash_kept_reason }), ...(v_trash_version === undefined ? {} : { trash_version: v_trash_version }), ...(v_trash_content === undefined ? {} : { trash_content: v_trash_content }), ...(v_trash_waited_ms === undefined ? {} : { trash_waited_ms: v_trash_waited_ms }), ...(v_policy_revision === undefined ? {} : { policy_revision: v_policy_revision }), ...(v_memory_notice === undefined ? {} : { memory_notice: v_memory_notice }), ...(v_automatic === undefined ? {} : { automatic: v_automatic }), ...(v_agent === undefined ? {} : { agent: v_agent }), ...(v_update === undefined ? {} : { update: v_update }), ...(v_login_scope === undefined ? {} : { login_scope: v_login_scope }), ...(v_handoff_version === undefined ? {} : { handoff_version: v_handoff_version }), ...(v_fork_account === undefined ? {} : { fork_account: v_fork_account }), ...(v_continued_from === undefined ? {} : { continued_from: v_continued_from }), ...(v_handoff_resumed === undefined ? {} : { handoff_resumed: v_handoff_resumed }), ...(v_parent === undefined ? {} : { parent: v_parent }), ...(v_call === undefined ? {} : { call: v_call }), ...(v_calls_open === undefined ? {} : { calls_open: v_calls_open }), ...(v_steer === undefined ? {} : { steer: v_steer }), ...(v_wrap === undefined ? {} : { wrap: v_wrap }), ...(v_options === undefined ? {} : { options: v_options }), ...(v_mode === undefined ? {} : { mode: v_mode }), ...(v_trashed_ms === undefined ? {} : { trashed_ms: v_trashed_ms }), ...(v_files === undefined ? {} : { files: v_files }), ...(v_tree === undefined ? {} : { tree: v_tree }), ...(v_folder === undefined ? {} : { folder: v_folder }), ...(v_changes === undefined ? {} : { changes: v_changes }), ...(v_repository === undefined ? {} : { repository: v_repository }), ...(v_extensions === undefined ? {} : { extensions: v_extensions }), ...(v_pulls === undefined ? {} : { pulls: v_pulls }), ...(v_worktree === undefined ? {} : { worktree: v_worktree }), ...(v_calls === undefined ? {} : { calls: v_calls }), ...(v_commands === undefined ? {} : { commands: v_commands }), ...(v_muted === undefined ? {} : { muted: v_muted }), ...(v_forked === undefined ? {} : { forked: v_forked }), ...(v_paused === undefined ? {} : { paused: v_paused }), ...(v_drafts === undefined ? {} : { drafts: v_drafts }), ...(v_clear === undefined ? {} : { clear: v_clear }), ...(v_again === undefined ? {} : { again: v_again }), ...(v_holds === undefined ? {} : { holds: v_holds }), title: v_title, created_ms: v_created_ms, changed_ms: v_changed_ms, last: v_last, activity: v_activity, approvals: v_approvals, questions: v_questions, queued: v_queued, ...(v_context === undefined ? {} : { context: v_context }), session: v_session, provider: v_provider, ...(v_project === undefined ? {} : { project: v_project }), start: v_start, ...(v_issue === undefined ? {} : { issue: v_issue }), ...(v_worker === undefined ? {} : { worker: v_worker }) };
}

export type T_SteerState = "waiting" | "sending" | "taken" | "not_delivered" | "unclear";

export function decodeSteerState(raw: unknown): T_SteerState | Refusal {
  return raw === "waiting" || raw === "sending" || raw === "taken" || raw === "not_delivered" || raw === "unclear" ? raw : new Refusal("", "waiting | sending | taken | not_delivered | unclear", raw);
}
