// Generated from contract.tsp. Do not edit.
export * from "./contract.part1.generated.ts";
import { Refusal, record, refusal, type T_SteerTag, decodeSteerTag, type T_Id, decodeId, type T_Body, decodeBody, type T_Detail, decodeDetail, type T_Count, decodeCount, brand, array, type T_Attachments, decodeAttachments, type T_Rename, decodeRename, type T_SetOption, decodeSetOption, type T_Approve, decodeApprove, type T_HeldReason, decodeHeldReason, type T_CallView, decodeCallView, type T_Activity, decodeActivity, type T_Start, decodeStart } from "./contract.part1.generated.ts";


export type T_Steer = { readonly tag: T_SteerTag; readonly operation: T_Id; readonly session: T_Id; readonly prompt: T_Id; readonly text: T_Body };

export function decodeSteer(raw: unknown): T_Steer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "prompt", "text"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeSteerTag(raw["tag"]);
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

export type T_PromptText = string & { readonly [brand]: "Service.PromptText" };

export function isPromptText(raw: unknown): raw is T_PromptText {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 262144;
}
export function makePromptText(raw: unknown): T_PromptText | Refusal {
  return isPromptText(raw) ? raw : new Refusal("", "PromptText", raw);
}

export function decodePromptText(raw: unknown): T_PromptText | Refusal {
  return makePromptText(raw);
}

export type T_Create = { readonly tag: T_CreateTag; readonly operation: T_Id; readonly session: T_Id; readonly provider: T_Id; readonly project?: T_Id; readonly first?: T_PromptText; readonly model?: T_Detail; readonly effort?: T_Detail; readonly mode?: T_Id };

export function decodeCreate(raw: unknown): T_Create | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "provider", "project", "first", "model", "effort", "mode"];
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

export type T_StoppedQueue = readonly T_Id[];

export function decodeStoppedQueue(raw: unknown): T_StoppedQueue | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 128) return new Refusal("", "length <= 128", raw.length);
  const values = new Array<T_Id>();
  for (const item of raw) {
    const value = decodeId(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_QueueChoice = { readonly action: T_QueueAction; readonly prompts: T_StoppedQueue };

export function decodeQueueChoice(raw: unknown): T_QueueChoice | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["action", "prompts"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "action")) return new Refusal("action", "required");
  const v_action = decodeQueueAction(raw["action"]);
  if (v_action instanceof Refusal) return v_action.at("action");
  if (!Object.hasOwn(raw, "prompts")) return new Refusal("prompts", "required");
  const v_prompts = decodeStoppedQueue(raw["prompts"]);
  if (v_prompts instanceof Refusal) return v_prompts.at("prompts");
  return { action: v_action, prompts: v_prompts };
}

export type T_Prompt = { readonly tag: T_PromptTag; readonly operation: T_Id; readonly session: T_Id; readonly text: T_PromptText; readonly content?: T_Attachments; readonly after_stop?: T_QueueChoice };

export function decodePrompt(raw: unknown): T_Prompt | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "text", "content", "after_stop"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  return { tag: v_tag, operation: v_operation, session: v_session, text: v_text, ...(v_content === undefined ? {} : { content: v_content }), ...(v_after_stop === undefined ? {} : { after_stop: v_after_stop }) };
}

export type T_WithdrawTag = "withdraw";

export function decodeWithdrawTag(raw: unknown): T_WithdrawTag | Refusal {
  return raw === "withdraw" ? raw : refusal;
}

export type T_Withdraw = { readonly tag: T_WithdrawTag; readonly operation: T_Id; readonly session: T_Id; readonly prompt: T_Id };

export function decodeWithdraw(raw: unknown): T_Withdraw | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "prompt"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  return { tag: v_tag, operation: v_operation, session: v_session, prompt: v_prompt };
}

export type T_ReplaceTag = "replace";

export function decodeReplaceTag(raw: unknown): T_ReplaceTag | Refusal {
  return raw === "replace" ? raw : refusal;
}

export type T_Replace = { readonly tag: T_ReplaceTag; readonly operation: T_Id; readonly session: T_Id; readonly prompt: T_Id; readonly text: T_Body };

export function decodeReplace(raw: unknown): T_Replace | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "prompt", "text"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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

export type T_Request = T_Rename | T_SetOption | T_Steer | T_EndAnyway | T_EndWorker | T_Dismiss | T_Reevaluate | T_ReadReply | T_Resume | T_Create | T_Prompt | T_Withdraw | T_Replace | T_Reorder | T_Stop | T_Approve | T_Lookup | T_ListSessions | T_History | T_Reasons;

export function decodeRequest(raw: unknown): T_Request | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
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

export type T_SteerTarget = { readonly prompt: T_Id };

export function decodeSteerTarget(raw: unknown): T_SteerTarget | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["prompt"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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

export type T_Summary = { readonly parent?: T_Id; readonly call?: T_CallView; readonly calls_open?: T_Count; readonly steer?: T_SteerTarget; readonly options?: T_SessionOptions; readonly mode?: T_Id; readonly title: T_Detail; readonly created_ms: T_Count; readonly changed_ms: T_Count; readonly last: T_Count; readonly activity: T_Activity; readonly approvals: T_Count; readonly questions: T_Count; readonly queued: T_Count; readonly context?: T_UsageContext; readonly session: T_Id; readonly provider: T_Id; readonly project?: T_Id; readonly start: T_Start; readonly issue?: T_InputIssue; readonly worker?: T_WorkerView };

export function decodeSummary(raw: unknown): T_Summary | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["parent", "call", "calls_open", "steer", "options", "mode", "title", "created_ms", "changed_ms", "last", "activity", "approvals", "questions", "queued", "context", "session", "provider", "project", "start", "issue", "worker"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  return { ...(v_parent === undefined ? {} : { parent: v_parent }), ...(v_call === undefined ? {} : { call: v_call }), ...(v_calls_open === undefined ? {} : { calls_open: v_calls_open }), ...(v_steer === undefined ? {} : { steer: v_steer }), ...(v_options === undefined ? {} : { options: v_options }), ...(v_mode === undefined ? {} : { mode: v_mode }), title: v_title, created_ms: v_created_ms, changed_ms: v_changed_ms, last: v_last, activity: v_activity, approvals: v_approvals, questions: v_questions, queued: v_queued, ...(v_context === undefined ? {} : { context: v_context }), session: v_session, provider: v_provider, ...(v_project === undefined ? {} : { project: v_project }), start: v_start, ...(v_issue === undefined ? {} : { issue: v_issue }), ...(v_worker === undefined ? {} : { worker: v_worker }) };
}

export type T_SteerState = "waiting" | "sending" | "taken" | "not_delivered" | "unclear";

export function decodeSteerState(raw: unknown): T_SteerState | Refusal {
  return raw === "waiting" || raw === "sending" || raw === "taken" || raw === "not_delivered" || raw === "unclear" ? raw : new Refusal("", "waiting | sending | taken | not_delivered | unclear", raw);
}
