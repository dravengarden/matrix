// Generated from contract.tsp. Do not edit.
export * from "./contract.part1.generated.ts";
import { Refusal, record, refusal, type T_Key, decodeKey, type T_Provider, decodeProvider, type T_Cursor, decodeCursor, type T_Prompts, decodePrompts, type T_Decisions, decodeDecisions, type T_Body, decodeBody, type T_Flag, decodeFlag, type T_Command, decodeCommand, type T_Source, decodeSource, type T_Admission, decodeAdmission, type T_Code, decodeCode, type T_Action, decodeAction, type T_ReplyRef, decodeReplyRef, brand, array, type T_Accepted, decodeAccepted, type T_Count, decodeCount, type T_Question, decodeQuestion } from "./contract.part1.generated.ts";


export type T_State = { readonly session: T_Key; readonly provider: T_Provider; readonly cursor: T_Cursor; readonly prompts: T_Prompts; readonly decisions: T_Decisions; readonly reason: T_Body; readonly restored: T_Flag; readonly normal_idle?: T_Flag; readonly paused_by_stop?: T_Flag };

export function decodeState(raw: unknown): T_State | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "provider", "cursor", "prompts", "decisions", "reason", "restored", "normal_idle", "paused_by_stop"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeKey(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "provider")) return new Refusal("provider", "required");
  const v_provider = decodeProvider(raw["provider"]);
  if (v_provider instanceof Refusal) return v_provider.at("provider");
  if (!Object.hasOwn(raw, "cursor")) return new Refusal("cursor", "required");
  const v_cursor = decodeCursor(raw["cursor"]);
  if (v_cursor instanceof Refusal) return v_cursor.at("cursor");
  if (!Object.hasOwn(raw, "prompts")) return new Refusal("prompts", "required");
  const v_prompts = decodePrompts(raw["prompts"]);
  if (v_prompts instanceof Refusal) return v_prompts.at("prompts");
  if (!Object.hasOwn(raw, "decisions")) return new Refusal("decisions", "required");
  const v_decisions = decodeDecisions(raw["decisions"]);
  if (v_decisions instanceof Refusal) return v_decisions.at("decisions");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeBody(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  if (!Object.hasOwn(raw, "restored")) return new Refusal("restored", "required");
  const v_restored = decodeFlag(raw["restored"]);
  if (v_restored instanceof Refusal) return v_restored.at("restored");
  const v_normal_idle = Object.hasOwn(raw, "normal_idle") ? decodeFlag(raw["normal_idle"]) : undefined;
  if (v_normal_idle instanceof Refusal) return v_normal_idle.at("normal_idle");
  const v_paused_by_stop = Object.hasOwn(raw, "paused_by_stop") ? decodeFlag(raw["paused_by_stop"]) : undefined;
  if (v_paused_by_stop instanceof Refusal) return v_paused_by_stop.at("paused_by_stop");
  return { session: v_session, provider: v_provider, cursor: v_cursor, prompts: v_prompts, decisions: v_decisions, reason: v_reason, restored: v_restored, ...(v_normal_idle === undefined ? {} : { normal_idle: v_normal_idle }), ...(v_paused_by_stop === undefined ? {} : { paused_by_stop: v_paused_by_stop }) };
}

export type T_Contract = { readonly state: T_State; readonly command: T_Command };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["state", "command"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeState(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  if (!Object.hasOwn(raw, "command")) return new Refusal("command", "required");
  const v_command = decodeCommand(raw["command"]);
  if (v_command instanceof Refusal) return v_command.at("command");
  return { state: v_state, command: v_command };
}

export type T_Operation = "submit" | "start" | "stop" | "resume" | "written" | "not_written" | "uncertain" | "echo" | "finished" | "question" | "exit" | "restart" | "timeout";

export function decodeOperation(raw: unknown): T_Operation | Refusal {
  return raw === "submit" || raw === "start" || raw === "stop" || raw === "resume" || raw === "written" || raw === "not_written" || raw === "uncertain" || raw === "echo" || raw === "finished" || raw === "question" || raw === "exit" || raw === "restart" || raw === "timeout" ? raw : new Refusal("", "submit | start | stop | resume | written | not_written | uncertain | echo | finished | question | exit | restart | timeout", raw);
}

export type T_Step = { readonly operation: T_Operation; readonly attempt_id: T_Key; readonly item?: T_Key; readonly source?: T_Source };

export function decodeStep(raw: unknown): T_Step | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["operation", "attempt_id", "item", "source"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeOperation(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeKey(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  const v_item = Object.hasOwn(raw, "item") ? decodeKey(raw["item"]) : undefined;
  if (v_item instanceof Refusal) return v_item.at("item");
  const v_source = Object.hasOwn(raw, "source") ? decodeSource(raw["source"]) : undefined;
  if (v_source instanceof Refusal) return v_source.at("source");
  return { operation: v_operation, attempt_id: v_attempt_id, ...(v_item === undefined ? {} : { item: v_item }), ...(v_source === undefined ? {} : { source: v_source }) };
}

export type T_CoreCall = { readonly state: T_Cursor; readonly step: T_Step; readonly next: T_Key; readonly admission?: T_Admission };

export function decodeCoreCall(raw: unknown): T_CoreCall | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["state", "step", "next", "admission"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeCursor(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  if (!Object.hasOwn(raw, "step")) return new Refusal("step", "required");
  const v_step = decodeStep(raw["step"]);
  if (v_step instanceof Refusal) return v_step.at("step");
  if (!Object.hasOwn(raw, "next")) return new Refusal("next", "required");
  const v_next = decodeKey(raw["next"]);
  if (v_next instanceof Refusal) return v_next.at("next");
  const v_admission = Object.hasOwn(raw, "admission") ? decodeAdmission(raw["admission"]) : undefined;
  if (v_admission instanceof Refusal) return v_admission.at("admission");
  return { state: v_state, step: v_step, next: v_next, ...(v_admission === undefined ? {} : { admission: v_admission }) };
}

export type T_CoreReply = { readonly state: T_Cursor; readonly code: T_Code; readonly action?: T_Action };

export function decodeCoreReply(raw: unknown): T_CoreReply | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["state", "code", "action"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeCursor(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  if (!Object.hasOwn(raw, "code")) return new Refusal("code", "required");
  const v_code = decodeCode(raw["code"]);
  if (v_code instanceof Refusal) return v_code.at("code");
  const v_action = Object.hasOwn(raw, "action") ? decodeAction(raw["action"]) : undefined;
  if (v_action instanceof Refusal) return v_action.at("action");
  return { state: v_state, code: v_code, ...(v_action === undefined ? {} : { action: v_action }) };
}

export type T_EchoTag = "echo";

export function decodeEchoTag(raw: unknown): T_EchoTag | Refusal {
  return raw === "echo" ? raw : refusal;
}

export type T_Echo = { readonly tag: T_EchoTag; readonly source: T_Source };

export function decodeEcho(raw: unknown): T_Echo | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "source"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeEchoTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "source")) return new Refusal("source", "required");
  const v_source = decodeSource(raw["source"]);
  if (v_source instanceof Refusal) return v_source.at("source");
  return { tag: v_tag, source: v_source };
}

export type T_ExitTag = "exit";

export function decodeExitTag(raw: unknown): T_ExitTag | Refusal {
  return raw === "exit" ? raw : refusal;
}

export type T_Exit = { readonly tag: T_ExitTag; readonly source: T_Source; readonly normal_idle?: T_Flag };

export function decodeExit(raw: unknown): T_Exit | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "source", "normal_idle"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeExitTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "source")) return new Refusal("source", "required");
  const v_source = decodeSource(raw["source"]);
  if (v_source instanceof Refusal) return v_source.at("source");
  const v_normal_idle = Object.hasOwn(raw, "normal_idle") ? decodeFlag(raw["normal_idle"]) : undefined;
  if (v_normal_idle instanceof Refusal) return v_normal_idle.at("normal_idle");
  return { tag: v_tag, source: v_source, ...(v_normal_idle === undefined ? {} : { normal_idle: v_normal_idle }) };
}

export type T_FinishedTag = "finished";

export function decodeFinishedTag(raw: unknown): T_FinishedTag | Refusal {
  return raw === "finished" ? raw : refusal;
}

export type T_Finished = { readonly tag: T_FinishedTag; readonly source: T_Source; readonly reply?: T_ReplyRef };

export function decodeFinished(raw: unknown): T_Finished | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "source", "reply"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeFinishedTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "source")) return new Refusal("source", "required");
  const v_source = decodeSource(raw["source"]);
  if (v_source instanceof Refusal) return v_source.at("source");
  const v_reply = Object.hasOwn(raw, "reply") ? decodeReplyRef(raw["reply"]) : undefined;
  if (v_reply instanceof Refusal) return v_reply.at("reply");
  return { tag: v_tag, source: v_source, ...(v_reply === undefined ? {} : { reply: v_reply }) };
}

export type T_QuestionText = string & { readonly [brand]: "Session.QuestionText" };

export function isQuestionText(raw: unknown): raw is T_QuestionText {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 1048576;
}
export function makeQuestionText(raw: unknown): T_QuestionText | Refusal {
  return isQuestionText(raw) ? raw : new Refusal("", "QuestionText", raw);
}

export function decodeQuestionText(raw: unknown): T_QuestionText | Refusal {
  return makeQuestionText(raw);
}

export type T_NativeQuestion = { readonly source: T_Source; readonly request: T_Key; readonly text: T_QuestionText };

export function decodeNativeQuestion(raw: unknown): T_NativeQuestion | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["source", "request", "text"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "source")) return new Refusal("source", "required");
  const v_source = decodeSource(raw["source"]);
  if (v_source instanceof Refusal) return v_source.at("source");
  if (!Object.hasOwn(raw, "request")) return new Refusal("request", "required");
  const v_request = decodeKey(raw["request"]);
  if (v_request instanceof Refusal) return v_request.at("request");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodeQuestionText(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  return { source: v_source, request: v_request, text: v_text };
}

export type T_Questions = readonly T_NativeQuestion[];

export function decodeQuestions(raw: unknown): T_Questions | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 128) return new Refusal("", "length <= 128", raw.length);
  const values = new Array<T_NativeQuestion>();
  for (const item of raw) {
    const value = decodeNativeQuestion(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_StartState = "held" | "waiting" | "starting" | "ready" | "refused" | "unknown";

export function decodeStartState(raw: unknown): T_StartState | Refusal {
  return raw === "held" || raw === "waiting" || raw === "starting" || raw === "ready" || raw === "refused" || raw === "unknown" ? raw : new Refusal("", "held | waiting | starting | ready | refused | unknown", raw);
}

export type T_StartView = { readonly status: T_StartState; readonly reason: T_Body; readonly id?: T_Key };

export function decodeStartView(raw: unknown): T_StartView | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["status", "reason", "id"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "status")) return new Refusal("status", "required");
  const v_status = decodeStartState(raw["status"]);
  if (v_status instanceof Refusal) return v_status.at("status");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeBody(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  const v_id = Object.hasOwn(raw, "id") ? decodeKey(raw["id"]) : undefined;
  if (v_id instanceof Refusal) return v_id.at("id");
  return { status: v_status, reason: v_reason, ...(v_id === undefined ? {} : { id: v_id }) };
}

export type T_Items = readonly T_Accepted[];

export function decodeItems(raw: unknown): T_Items | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 128) return new Refusal("", "length <= 128", raw.length);
  const values = new Array<T_Accepted>();
  for (const item of raw) {
    const value = decodeAccepted(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Status = "pending" | "written" | "not_written" | "unknown" | "held_as_draft";

export function decodeStatus(raw: unknown): T_Status | Refusal {
  return raw === "pending" || raw === "written" || raw === "not_written" || raw === "unknown" || raw === "held_as_draft" ? raw : new Refusal("", "pending | written | not_written | unknown | held_as_draft", raw);
}

export type T_Receipt = { readonly attempt_id: T_Key; readonly status: T_Status };

export function decodeReceipt(raw: unknown): T_Receipt | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["attempt_id", "status"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeKey(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  if (!Object.hasOwn(raw, "status")) return new Refusal("status", "required");
  const v_status = decodeStatus(raw["status"]);
  if (v_status instanceof Refusal) return v_status.at("status");
  return { attempt_id: v_attempt_id, status: v_status };
}

export type T_Receipts = readonly T_Receipt[];

export function decodeReceipts(raw: unknown): T_Receipts | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 512) return new Refusal("", "length <= 512", raw.length);
  const values = new Array<T_Receipt>();
  for (const item of raw) {
    const value = decodeReceipt(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Notice = { readonly id: T_Key; readonly target: T_Key; readonly prompt: T_Key; readonly reply?: T_ReplyRef };

export function decodeNotice(raw: unknown): T_Notice | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "target", "prompt", "reply"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeKey(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "target")) return new Refusal("target", "required");
  const v_target = decodeKey(raw["target"]);
  if (v_target instanceof Refusal) return v_target.at("target");
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeKey(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  const v_reply = Object.hasOwn(raw, "reply") ? decodeReplyRef(raw["reply"]) : undefined;
  if (v_reply instanceof Refusal) return v_reply.at("reply");
  return { id: v_id, target: v_target, prompt: v_prompt, ...(v_reply === undefined ? {} : { reply: v_reply }) };
}

export type T_Notices = readonly T_Notice[];

export function decodeNotices(raw: unknown): T_Notices | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 128) return new Refusal("", "length <= 128", raw.length);
  const values = new Array<T_Notice>();
  for (const item of raw) {
    const value = decodeNotice(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_History = { readonly questions?: T_Questions; readonly answers?: T_Decisions; readonly session: T_Key; readonly start: T_StartView; readonly items: T_Items; readonly attempts: T_Receipts; readonly notices: T_Notices };

export function decodeHistory(raw: unknown): T_History | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["questions", "answers", "session", "start", "items", "attempts", "notices"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_questions = Object.hasOwn(raw, "questions") ? decodeQuestions(raw["questions"]) : undefined;
  if (v_questions instanceof Refusal) return v_questions.at("questions");
  const v_answers = Object.hasOwn(raw, "answers") ? decodeDecisions(raw["answers"]) : undefined;
  if (v_answers instanceof Refusal) return v_answers.at("answers");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeKey(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "start")) return new Refusal("start", "required");
  const v_start = decodeStartView(raw["start"]);
  if (v_start instanceof Refusal) return v_start.at("start");
  if (!Object.hasOwn(raw, "items")) return new Refusal("items", "required");
  const v_items = decodeItems(raw["items"]);
  if (v_items instanceof Refusal) return v_items.at("items");
  if (!Object.hasOwn(raw, "attempts")) return new Refusal("attempts", "required");
  const v_attempts = decodeReceipts(raw["attempts"]);
  if (v_attempts instanceof Refusal) return v_attempts.at("attempts");
  if (!Object.hasOwn(raw, "notices")) return new Refusal("notices", "required");
  const v_notices = decodeNotices(raw["notices"]);
  if (v_notices instanceof Refusal) return v_notices.at("notices");
  return { ...(v_questions === undefined ? {} : { questions: v_questions }), ...(v_answers === undefined ? {} : { answers: v_answers }), session: v_session, start: v_start, items: v_items, attempts: v_attempts, notices: v_notices };
}

export type T_NotifyPayload = { readonly session: T_Key; readonly target: T_Key; readonly prompt: T_Key; readonly reply?: T_ReplyRef };

export function decodeNotifyPayload(raw: unknown): T_NotifyPayload | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "target", "prompt", "reply"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeKey(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "target")) return new Refusal("target", "required");
  const v_target = decodeKey(raw["target"]);
  if (v_target instanceof Refusal) return v_target.at("target");
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeKey(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  const v_reply = Object.hasOwn(raw, "reply") ? decodeReplyRef(raw["reply"]) : undefined;
  if (v_reply instanceof Refusal) return v_reply.at("reply");
  return { session: v_session, target: v_target, prompt: v_prompt, ...(v_reply === undefined ? {} : { reply: v_reply }) };
}

export type T_PromptRef = { readonly prompt: T_Key; readonly text_id: T_Key };

export function decodePromptRef(raw: unknown): T_PromptRef | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["prompt", "text_id"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeKey(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  if (!Object.hasOwn(raw, "text_id")) return new Refusal("text_id", "required");
  const v_text_id = decodeKey(raw["text_id"]);
  if (v_text_id instanceof Refusal) return v_text_id.at("text_id");
  return { prompt: v_prompt, text_id: v_text_id };
}

export type T_StartPayload = { readonly session: T_Key; readonly epoch: T_Count; readonly attempt_id: T_Key; readonly provider: T_Provider };

export function decodeStartPayload(raw: unknown): T_StartPayload | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "epoch", "attempt_id", "provider"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeKey(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "epoch")) return new Refusal("epoch", "required");
  const v_epoch = decodeCount(raw["epoch"]);
  if (v_epoch instanceof Refusal) return v_epoch.at("epoch");
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeKey(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  if (!Object.hasOwn(raw, "provider")) return new Refusal("provider", "required");
  const v_provider = decodeProvider(raw["provider"]);
  if (v_provider instanceof Refusal) return v_provider.at("provider");
  return { session: v_session, epoch: v_epoch, attempt_id: v_attempt_id, provider: v_provider };
}

export type T_StopPayload = { readonly session: T_Key; readonly epoch: T_Count; readonly attempt_id: T_Key; readonly running: T_Key };

export function decodeStopPayload(raw: unknown): T_StopPayload | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "epoch", "attempt_id", "running"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeKey(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "epoch")) return new Refusal("epoch", "required");
  const v_epoch = decodeCount(raw["epoch"]);
  if (v_epoch instanceof Refusal) return v_epoch.at("epoch");
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeKey(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  if (!Object.hasOwn(raw, "running")) return new Refusal("running", "required");
  const v_running = decodeKey(raw["running"]);
  if (v_running instanceof Refusal) return v_running.at("running");
  return { session: v_session, epoch: v_epoch, attempt_id: v_attempt_id, running: v_running };
}

export type T_Worker = T_Echo | T_Finished | T_Question | T_Exit;

export function decodeWorker(raw: unknown): T_Worker | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "echo": return decodeEcho(raw);
    case "finished": return decodeFinished(raw);
    case "question": return decodeQuestion(raw);
    case "exit": return decodeExit(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_WritePayload = { readonly session: T_Key; readonly epoch: T_Count; readonly attempt_id: T_Key; readonly prompt: T_PromptRef };

export function decodeWritePayload(raw: unknown): T_WritePayload | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "epoch", "attempt_id", "prompt"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeKey(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "epoch")) return new Refusal("epoch", "required");
  const v_epoch = decodeCount(raw["epoch"]);
  if (v_epoch instanceof Refusal) return v_epoch.at("epoch");
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeKey(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodePromptRef(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  return { session: v_session, epoch: v_epoch, attempt_id: v_attempt_id, prompt: v_prompt };
}
