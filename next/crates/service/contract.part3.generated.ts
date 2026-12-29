// Generated from contract.tsp. Do not edit.
export * from "./contract.part2.generated.ts";
import { Refusal, record, refusal, newer, type T_RestoreShownTag, decodeRestoreShownTag, type T_Id, decodeId, brand, array, type T_Count, decodeCount, type T_Detail, decodeDetail, type T_Body, decodeBody, type T_CallFlag, decodeCallFlag, type T_AgentRef, decodeAgentRef, type T_PromptText, decodePromptText, type T_StoppedQueue, decodeStoppedQueue, type T_Attachments, decodeAttachments, type T_DraftMark, decodeDraftMark, type T_PageCursor, decodePageCursor, type T_Fork, decodeFork, type T_ClearConversation, decodeClearConversation, type T_SaveDraft, decodeSaveDraft, type T_DropDraft, decodeDropDraft, type T_Drafts, decodeDrafts, type T_SendNow, decodeSendNow, type T_Clear, decodeClear, type T_Pause, decodePause, type T_Mute, decodeMute, type T_Hibernate, decodeHibernate, type T_Info, decodeInfo, type T_Trash, decodeTrash, type T_Restore, decodeRestore, type T_Approve, decodeApprove, type T_InfoTag, decodeInfoTag } from "./contract.part2.generated.ts";


export type T_RestoreShown = { readonly tag: T_RestoreShownTag; readonly operation: T_Id; readonly session: T_Id };

export function decodeRestoreShown(raw: unknown): T_RestoreShown | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeRestoreShownTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  return { tag: v_tag, operation: v_operation, session: v_session };
}

export type T_RenameTag = "rename";

export function decodeRenameTag(raw: unknown): T_RenameTag | Refusal {
  return raw === "rename" ? raw : refusal;
}

export type T_Title = string & { readonly [brand]: "Service.Title" };

export function isTitle(raw: unknown): raw is T_Title {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 160;
}
export function makeTitle(raw: unknown): T_Title | Refusal {
  return isTitle(raw) ? raw : new Refusal("", "Title", raw);
}

export function decodeTitle(raw: unknown): T_Title | Refusal {
  return makeTitle(raw);
}

export type T_Rename = { readonly tag: T_RenameTag; readonly operation: T_Id; readonly session: T_Id; readonly title: T_Title };

export function decodeRename(raw: unknown): T_Rename | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "title"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeRenameTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "title")) return new Refusal("title", "required");
  const v_title = decodeTitle(raw["title"]);
  if (v_title instanceof Refusal) return v_title.at("title");
  return { tag: v_tag, operation: v_operation, session: v_session, title: v_title };
}

export type T_SetOptionTag = "set_option";

export function decodeSetOptionTag(raw: unknown): T_SetOptionTag | Refusal {
  return raw === "set_option" ? raw : refusal;
}

export type T_OptionValue = null | boolean | number | string | readonly T_OptionValue[] | { readonly [key: string]: T_OptionValue };

export function decodeOptionValue(raw: unknown): T_OptionValue | Refusal {
  let remaining = 512;
  function valid(value: unknown, depth: number): value is T_OptionValue {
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
  return valid(raw, 0) && new TextEncoder().encode(JSON.stringify(raw)).length <= 512 ? raw : refusal;
}

export type T_SetOption = { readonly tag: T_SetOptionTag; readonly operation: T_Id; readonly session: T_Id; readonly option: T_Id; readonly value: T_OptionValue };

export function decodeSetOption(raw: unknown): T_SetOption | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "option", "value"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeSetOptionTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "option")) return new Refusal("option", "required");
  const v_option = decodeId(raw["option"]);
  if (v_option instanceof Refusal) return v_option.at("option");
  if (!Object.hasOwn(raw, "value")) return new Refusal("value", "required");
  const v_value = decodeOptionValue(raw["value"]);
  if (v_value instanceof Refusal) return v_value.at("value");
  return { tag: v_tag, operation: v_operation, session: v_session, option: v_option, value: v_value };
}

export type T_SteerTag = "steer";

export function decodeSteerTag(raw: unknown): T_SteerTag | Refusal {
  return raw === "steer" ? raw : refusal;
}

export type T_SourceKind = "queued" | "draft";

export function decodeSourceKind(raw: unknown): T_SourceKind | Refusal {
  return raw === "queued" || raw === "draft" ? raw : new Refusal("", "queued | draft", raw);
}

export type T_SteerSource = { readonly kind: T_SourceKind; readonly id: T_Id; readonly revision?: T_Count };

export function decodeSteerSource(raw: unknown): T_SteerSource | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["kind", "id", "revision"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "kind")) return new Refusal("kind", "required");
  const v_kind = decodeSourceKind(raw["kind"]);
  if (v_kind instanceof Refusal) return v_kind.at("kind");
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  const v_revision = Object.hasOwn(raw, "revision") ? decodeCount(raw["revision"]) : undefined;
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  return { kind: v_kind, id: v_id, ...(v_revision === undefined ? {} : { revision: v_revision }) };
}

export type T_DeliveryTarget = { readonly worker_epoch: T_Detail; readonly turn_id: T_Detail };

export function decodeDeliveryTarget(raw: unknown): T_DeliveryTarget | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["worker_epoch", "turn_id"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "worker_epoch")) return new Refusal("worker_epoch", "required");
  const v_worker_epoch = decodeDetail(raw["worker_epoch"]);
  if (v_worker_epoch instanceof Refusal) return v_worker_epoch.at("worker_epoch");
  if (!Object.hasOwn(raw, "turn_id")) return new Refusal("turn_id", "required");
  const v_turn_id = decodeDetail(raw["turn_id"]);
  if (v_turn_id instanceof Refusal) return v_turn_id.at("turn_id");
  return { worker_epoch: v_worker_epoch, turn_id: v_turn_id };
}

export type T_Steer = { readonly tag: T_SteerTag; readonly consume_source?: T_SteerSource; readonly operation: T_Id; readonly session: T_Id; readonly prompt: T_Id; readonly text: T_Body; readonly checkpoint?: T_CallFlag; readonly target?: T_DeliveryTarget };

export function decodeSteer(raw: unknown): T_Steer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "consume_source", "operation", "session", "prompt", "text", "checkpoint", "target"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeSteerTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  const v_consume_source = Object.hasOwn(raw, "consume_source") ? decodeSteerSource(raw["consume_source"]) : undefined;
  if (v_consume_source instanceof Refusal) return v_consume_source.at("consume_source");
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
  const v_checkpoint = Object.hasOwn(raw, "checkpoint") ? decodeCallFlag(raw["checkpoint"]) : undefined;
  if (v_checkpoint instanceof Refusal) return v_checkpoint.at("checkpoint");
  const v_target = Object.hasOwn(raw, "target") ? decodeDeliveryTarget(raw["target"]) : undefined;
  if (v_target instanceof Refusal) return v_target.at("target");
  return { tag: v_tag, ...(v_consume_source === undefined ? {} : { consume_source: v_consume_source }), operation: v_operation, session: v_session, prompt: v_prompt, text: v_text, ...(v_checkpoint === undefined ? {} : { checkpoint: v_checkpoint }), ...(v_target === undefined ? {} : { target: v_target }) };
}

export type T_EndAnywayTag = "end_anyway";

export function decodeEndAnywayTag(raw: unknown): T_EndAnywayTag | Refusal {
  return raw === "end_anyway" ? raw : refusal;
}

export type T_EndAnyway = { readonly tag: T_EndAnywayTag; readonly operation: T_Id; readonly session: T_Id; readonly end_id: T_Id };

export function decodeEndAnyway(raw: unknown): T_EndAnyway | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "end_id"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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

export type T_LinkedSources = readonly T_Id[];

export function decodeLinkedSources(raw: unknown): T_LinkedSources | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 32) return new Refusal("", "length <= 32", raw.length);
  const values = new Array<T_Id>();
  for (const item of raw) {
    const value = decodeId(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Create = { readonly tag: T_CreateTag; readonly title?: T_Title; readonly agent?: T_AgentRef; readonly sources?: T_LinkedSources; readonly operation: T_Id; readonly session: T_Id; readonly provider: T_Id; readonly project?: T_Id; readonly first?: T_PromptText; readonly model?: T_Detail; readonly effort?: T_Detail; readonly mode?: T_Id };

export function decodeCreate(raw: unknown): T_Create | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "title", "agent", "sources", "operation", "session", "provider", "project", "first", "model", "effort", "mode"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeCreateTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  const v_title = Object.hasOwn(raw, "title") ? decodeTitle(raw["title"]) : undefined;
  if (v_title instanceof Refusal) return v_title.at("title");
  const v_agent = Object.hasOwn(raw, "agent") ? decodeAgentRef(raw["agent"]) : undefined;
  if (v_agent instanceof Refusal) return v_agent.at("agent");
  const v_sources = Object.hasOwn(raw, "sources") ? decodeLinkedSources(raw["sources"]) : undefined;
  if (v_sources instanceof Refusal) return v_sources.at("sources");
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
  return { tag: v_tag, ...(v_title === undefined ? {} : { title: v_title }), ...(v_agent === undefined ? {} : { agent: v_agent }), ...(v_sources === undefined ? {} : { sources: v_sources }), operation: v_operation, session: v_session, provider: v_provider, ...(v_project === undefined ? {} : { project: v_project }), ...(v_first === undefined ? {} : { first: v_first }), ...(v_model === undefined ? {} : { model: v_model }), ...(v_effort === undefined ? {} : { effort: v_effort }), ...(v_mode === undefined ? {} : { mode: v_mode }) };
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

export type T_Prompt = { readonly tag: T_PromptTag; readonly operation: T_Id; readonly session: T_Id; readonly text: T_PromptText; readonly content?: T_Attachments; readonly after_stop?: T_QueueChoice; readonly front?: T_CallFlag; readonly wrap?: T_DeliveryTarget; readonly draft?: T_DraftMark };

export function decodePrompt(raw: unknown): T_Prompt | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "text", "content", "after_stop", "front", "wrap", "draft"];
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
  const v_wrap = Object.hasOwn(raw, "wrap") ? decodeDeliveryTarget(raw["wrap"]) : undefined;
  if (v_wrap instanceof Refusal) return v_wrap.at("wrap");
  const v_draft = Object.hasOwn(raw, "draft") ? decodeDraftMark(raw["draft"]) : undefined;
  if (v_draft instanceof Refusal) return v_draft.at("draft");
  return { tag: v_tag, operation: v_operation, session: v_session, text: v_text, ...(v_content === undefined ? {} : { content: v_content }), ...(v_after_stop === undefined ? {} : { after_stop: v_after_stop }), ...(v_front === undefined ? {} : { front: v_front }), ...(v_wrap === undefined ? {} : { wrap: v_wrap }), ...(v_draft === undefined ? {} : { draft: v_draft }) };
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
