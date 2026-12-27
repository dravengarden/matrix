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

export type T_ActorInput = { readonly now_ms: T_Number; readonly input_id: T_Id; readonly state: T_Data; readonly input: T_Input };

export function decodeActorInput(raw: unknown): T_ActorInput | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["now_ms", "input_id", "state", "input"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "now_ms")) return refusal;
  const v_now_ms = decodeNumber(raw["now_ms"]);
  if (v_now_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "input_id")) return refusal;
  const v_input_id = decodeId(raw["input_id"]);
  if (v_input_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeData(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "input")) return refusal;
  const v_input = decodeInput(raw["input"]);
  if (v_input instanceof Refusal) return refusal;
  return { now_ms: v_now_ms, input_id: v_input_id, state: v_state, input: v_input };
}

export type T_AnswerPermission = { readonly tag: T_AnswerPermissionTag; readonly attempt: T_Attempt; readonly answer_id: T_Id; readonly request_id: T_Id; readonly option_id: T_Id };

export function decodeAnswerPermission(raw: unknown): T_AnswerPermission | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "attempt", "answer_id", "request_id", "option_id"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeAnswerPermissionTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "attempt")) return refusal;
  const v_attempt = decodeAttempt(raw["attempt"]);
  if (v_attempt instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "answer_id")) return refusal;
  const v_answer_id = decodeId(raw["answer_id"]);
  if (v_answer_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "request_id")) return refusal;
  const v_request_id = decodeId(raw["request_id"]);
  if (v_request_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "option_id")) return refusal;
  const v_option_id = decodeId(raw["option_id"]);
  if (v_option_id instanceof Refusal) return refusal;
  return { tag: v_tag, attempt: v_attempt, answer_id: v_answer_id, request_id: v_request_id, option_id: v_option_id };
}

export type T_AnswerPermissionTag = "answer_permission";

export function decodeAnswerPermissionTag(raw: unknown): T_AnswerPermissionTag | Refusal {
  return raw === "answer_permission" ? raw : refusal;
}

export type T_Attempt = { readonly attempt_id: T_Id; readonly session: T_Id; readonly epoch: T_Number };

export function decodeAttempt(raw: unknown): T_Attempt | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["attempt_id", "session", "epoch"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "attempt_id")) return refusal;
  const v_attempt_id = decodeId(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "session")) return refusal;
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "epoch")) return refusal;
  const v_epoch = decodeNumber(raw["epoch"]);
  if (v_epoch instanceof Refusal) return refusal;
  return { attempt_id: v_attempt_id, session: v_session, epoch: v_epoch };
}

export type T_Commit = "committed" | "already_applied" | "stale";

export function decodeCommit(raw: unknown): T_Commit | Refusal {
  return raw === "committed" || raw === "already_applied" || raw === "stale" ? raw : refusal;
}

export type T_Contract = { readonly state: T_Data; readonly command: T_ActorInput; readonly effects: T_Effects };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["state", "command", "effects"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeData(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "command")) return refusal;
  const v_command = decodeActorInput(raw["command"]);
  if (v_command instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "effects")) return refusal;
  const v_effects = decodeEffects(raw["effects"]);
  if (v_effects instanceof Refusal) return refusal;
  return { state: v_state, command: v_command, effects: v_effects };
}

export type T_Data = string & { readonly [brand]: "Actor.Data" };

export function isData(raw: unknown): raw is T_Data {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 1048576;
}
export function makeData(raw: unknown): T_Data | Refusal {
  return isData(raw) ? raw : refusal;
}

export function decodeData(raw: unknown): T_Data | Refusal {
  return makeData(raw);
}

export type T_Effect = T_StartWorker | T_WritePrompt | T_Stop | T_AnswerPermission | T_Notify;

export function decodeEffect(raw: unknown): T_Effect | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "start_worker": return decodeStartWorker(raw);
    case "write_prompt": return decodeWritePrompt(raw);
    case "stop": return decodeStop(raw);
    case "answer_permission": return decodeAnswerPermission(raw);
    case "notify": return decodeNotify(raw);
    default: return refusal;
  }
}

export type T_EffectResult = { readonly tag: T_EffectResultTag; readonly attempt_id: T_Id; readonly outcome: T_Outcome };

export function decodeEffectResult(raw: unknown): T_EffectResult | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "attempt_id", "outcome"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeEffectResultTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "attempt_id")) return refusal;
  const v_attempt_id = decodeId(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "outcome")) return refusal;
  const v_outcome = decodeOutcome(raw["outcome"]);
  if (v_outcome instanceof Refusal) return refusal;
  return { tag: v_tag, attempt_id: v_attempt_id, outcome: v_outcome };
}

export type T_EffectResultTag = "effect_result";

export function decodeEffectResultTag(raw: unknown): T_EffectResultTag | Refusal {
  return raw === "effect_result" ? raw : refusal;
}

export type T_Effects = readonly T_Effect[];

export function decodeEffects(raw: unknown): T_Effects | Refusal {
  if (!array(raw) || raw.length > 128) return refusal;
  const values = new Array<T_Effect>();
  for (const item of raw) {
    const value = decodeEffect(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Events = readonly T_WorkerEvent[];

export function decodeEvents(raw: unknown): T_Events | Refusal {
  if (!array(raw) || raw.length > 128) return refusal;
  const values = new Array<T_WorkerEvent>();
  for (const item of raw) {
    const value = decodeWorkerEvent(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Id = string & { readonly [brand]: "Actor.Id" };

export function isId(raw: unknown): raw is T_Id {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 256 && "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".includes(c));
}
export function makeId(raw: unknown): T_Id | Refusal {
  return isId(raw) ? raw : refusal;
}

export function decodeId(raw: unknown): T_Id | Refusal {
  return makeId(raw);
}

export type T_Input = T_Message | T_WorkerEvent | T_EffectResult | T_Timer;

export function decodeInput(raw: unknown): T_Input | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "message": return decodeMessage(raw);
    case "worker_event": return decodeWorkerEvent(raw);
    case "effect_result": return decodeEffectResult(raw);
    case "timer": return decodeTimer(raw);
    default: return refusal;
  }
}

export type T_Log = readonly T_Data[];

export function decodeLog(raw: unknown): T_Log | Refusal {
  if (!array(raw) || raw.length > 128) return refusal;
  const values = new Array<T_Data>();
  for (const item of raw) {
    const value = decodeData(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Message = { readonly tag: T_MessageTag; readonly payload: T_Data };

export function decodeMessage(raw: unknown): T_Message | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "payload"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeMessageTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "payload")) return refusal;
  const v_payload = decodeData(raw["payload"]);
  if (v_payload instanceof Refusal) return refusal;
  return { tag: v_tag, payload: v_payload };
}

export type T_MessageTag = "message";

export function decodeMessageTag(raw: unknown): T_MessageTag | Refusal {
  return raw === "message" ? raw : refusal;
}

export type T_Messages = readonly T_Outgoing[];

export function decodeMessages(raw: unknown): T_Messages | Refusal {
  if (!array(raw) || raw.length > 128) return refusal;
  const values = new Array<T_Outgoing>();
  for (const item of raw) {
    const value = decodeOutgoing(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_NotWritten = { readonly tag: T_NotWrittenTag; readonly proof: T_Id };

export function decodeNotWritten(raw: unknown): T_NotWritten | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "proof"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeNotWrittenTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "proof")) return refusal;
  const v_proof = decodeId(raw["proof"]);
  if (v_proof instanceof Refusal) return refusal;
  return { tag: v_tag, proof: v_proof };
}

export type T_NotWrittenTag = "not_written";

export function decodeNotWrittenTag(raw: unknown): T_NotWrittenTag | Refusal {
  return raw === "not_written" ? raw : refusal;
}

export type T_Notify = { readonly tag: T_NotifyTag; readonly attempt: T_Attempt; readonly content: T_Data };

export function decodeNotify(raw: unknown): T_Notify | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "attempt", "content"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeNotifyTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "attempt")) return refusal;
  const v_attempt = decodeAttempt(raw["attempt"]);
  if (v_attempt instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "content")) return refusal;
  const v_content = decodeData(raw["content"]);
  if (v_content instanceof Refusal) return refusal;
  return { tag: v_tag, attempt: v_attempt, content: v_content };
}

export type T_NotifyTag = "notify";

export function decodeNotifyTag(raw: unknown): T_NotifyTag | Refusal {
  return raw === "notify" ? raw : refusal;
}

export type T_Number = number & { readonly [brand]: "Actor.Number" };

export function isNumber(raw: unknown): raw is T_Number {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeNumber(raw: unknown): T_Number | Refusal {
  return isNumber(raw) ? raw : refusal;
}

export function decodeNumber(raw: unknown): T_Number | Refusal {
  return makeNumber(raw);
}

export type T_Outcome = T_Written | T_NotWritten | T_Unknown;

export function decodeOutcome(raw: unknown): T_Outcome | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "written": return decodeWritten(raw);
    case "not_written": return decodeNotWritten(raw);
    case "unknown": return decodeUnknown(raw);
    default: return refusal;
  }
}

export type T_Outgoing = { readonly actor: T_Id; readonly input_id: T_Id; readonly input: T_Input };

export function decodeOutgoing(raw: unknown): T_Outgoing | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["actor", "input_id", "input"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "actor")) return refusal;
  const v_actor = decodeId(raw["actor"]);
  if (v_actor instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "input_id")) return refusal;
  const v_input_id = decodeId(raw["input_id"]);
  if (v_input_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "input")) return refusal;
  const v_input = decodeInput(raw["input"]);
  if (v_input instanceof Refusal) return refusal;
  return { actor: v_actor, input_id: v_input_id, input: v_input };
}

export type T_Page = { readonly cursor: T_Data; readonly events: T_Events };

export function decodePage(raw: unknown): T_Page | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["cursor", "events"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "cursor")) return refusal;
  const v_cursor = decodeData(raw["cursor"]);
  if (v_cursor instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "events")) return refusal;
  const v_events = decodeEvents(raw["events"]);
  if (v_events instanceof Refusal) return refusal;
  return { cursor: v_cursor, events: v_events };
}

export type T_Proposal = { readonly state: T_Data; readonly log: T_Log; readonly messages: T_Messages; readonly timers: T_Timers; readonly effects: T_Effects };

export function decodeProposal(raw: unknown): T_Proposal | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["state", "log", "messages", "timers", "effects"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeData(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "log")) return refusal;
  const v_log = decodeLog(raw["log"]);
  if (v_log instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "messages")) return refusal;
  const v_messages = decodeMessages(raw["messages"]);
  if (v_messages instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "timers")) return refusal;
  const v_timers = decodeTimers(raw["timers"]);
  if (v_timers instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "effects")) return refusal;
  const v_effects = decodeEffects(raw["effects"]);
  if (v_effects instanceof Refusal) return refusal;
  return { state: v_state, log: v_log, messages: v_messages, timers: v_timers, effects: v_effects };
}

export type T_Schedule = { readonly due_ms: T_Number; readonly timer: T_Timer };

export function decodeSchedule(raw: unknown): T_Schedule | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["due_ms", "timer"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "due_ms")) return refusal;
  const v_due_ms = decodeNumber(raw["due_ms"]);
  if (v_due_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "timer")) return refusal;
  const v_timer = decodeTimer(raw["timer"]);
  if (v_timer instanceof Refusal) return refusal;
  return { due_ms: v_due_ms, timer: v_timer };
}

export type T_StartWorker = { readonly tag: T_StartWorkerTag; readonly attempt: T_Attempt };

export function decodeStartWorker(raw: unknown): T_StartWorker | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "attempt"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeStartWorkerTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "attempt")) return refusal;
  const v_attempt = decodeAttempt(raw["attempt"]);
  if (v_attempt instanceof Refusal) return refusal;
  return { tag: v_tag, attempt: v_attempt };
}

export type T_StartWorkerTag = "start_worker";

export function decodeStartWorkerTag(raw: unknown): T_StartWorkerTag | Refusal {
  return raw === "start_worker" ? raw : refusal;
}

export type T_Stop = { readonly tag: T_StopTag; readonly attempt: T_Attempt };

export function decodeStop(raw: unknown): T_Stop | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "attempt"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeStopTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "attempt")) return refusal;
  const v_attempt = decodeAttempt(raw["attempt"]);
  if (v_attempt instanceof Refusal) return refusal;
  return { tag: v_tag, attempt: v_attempt };
}

export type T_StopTag = "stop";

export function decodeStopTag(raw: unknown): T_StopTag | Refusal {
  return raw === "stop" ? raw : refusal;
}

export type T_Timer = { readonly tag: T_TimerTag; readonly timer_id: T_Id; readonly payload: T_Data };

export function decodeTimer(raw: unknown): T_Timer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "timer_id", "payload"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeTimerTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "timer_id")) return refusal;
  const v_timer_id = decodeId(raw["timer_id"]);
  if (v_timer_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "payload")) return refusal;
  const v_payload = decodeData(raw["payload"]);
  if (v_payload instanceof Refusal) return refusal;
  return { tag: v_tag, timer_id: v_timer_id, payload: v_payload };
}

export type T_TimerTag = "timer";

export function decodeTimerTag(raw: unknown): T_TimerTag | Refusal {
  return raw === "timer" ? raw : refusal;
}

export type T_Timers = readonly T_Schedule[];

export function decodeTimers(raw: unknown): T_Timers | Refusal {
  if (!array(raw) || raw.length > 128) return refusal;
  const values = new Array<T_Schedule>();
  for (const item of raw) {
    const value = decodeSchedule(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Turn = { readonly actor: T_Id; readonly input_id: T_Id; readonly source_pos: T_Number; readonly expected_rev: T_Number; readonly proposal: T_Proposal };

export function decodeTurn(raw: unknown): T_Turn | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["actor", "input_id", "source_pos", "expected_rev", "proposal"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "actor")) return refusal;
  const v_actor = decodeId(raw["actor"]);
  if (v_actor instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "input_id")) return refusal;
  const v_input_id = decodeId(raw["input_id"]);
  if (v_input_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "source_pos")) return refusal;
  const v_source_pos = decodeNumber(raw["source_pos"]);
  if (v_source_pos instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "expected_rev")) return refusal;
  const v_expected_rev = decodeNumber(raw["expected_rev"]);
  if (v_expected_rev instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "proposal")) return refusal;
  const v_proposal = decodeProposal(raw["proposal"]);
  if (v_proposal instanceof Refusal) return refusal;
  return { actor: v_actor, input_id: v_input_id, source_pos: v_source_pos, expected_rev: v_expected_rev, proposal: v_proposal };
}

export type T_Unknown = { readonly tag: T_UnknownTag };

export function decodeUnknown(raw: unknown): T_Unknown | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeUnknownTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  return { tag: v_tag };
}

export type T_UnknownTag = "unknown";

export function decodeUnknownTag(raw: unknown): T_UnknownTag | Refusal {
  return raw === "unknown" ? raw : refusal;
}

export type T_WorkerEvent = { readonly tag: T_WorkerEventTag; readonly payload: T_Data };

export function decodeWorkerEvent(raw: unknown): T_WorkerEvent | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "payload"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeWorkerEventTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "payload")) return refusal;
  const v_payload = decodeData(raw["payload"]);
  if (v_payload instanceof Refusal) return refusal;
  return { tag: v_tag, payload: v_payload };
}

export type T_WorkerEventTag = "worker_event";

export function decodeWorkerEventTag(raw: unknown): T_WorkerEventTag | Refusal {
  return raw === "worker_event" ? raw : refusal;
}

export type T_WritePrompt = { readonly tag: T_WritePromptTag; readonly attempt: T_Attempt; readonly content: T_Data };

export function decodeWritePrompt(raw: unknown): T_WritePrompt | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "attempt", "content"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeWritePromptTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "attempt")) return refusal;
  const v_attempt = decodeAttempt(raw["attempt"]);
  if (v_attempt instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "content")) return refusal;
  const v_content = decodeData(raw["content"]);
  if (v_content instanceof Refusal) return refusal;
  return { tag: v_tag, attempt: v_attempt, content: v_content };
}

export type T_WritePromptTag = "write_prompt";

export function decodeWritePromptTag(raw: unknown): T_WritePromptTag | Refusal {
  return raw === "write_prompt" ? raw : refusal;
}

export type T_Written = { readonly tag: T_WrittenTag };

export function decodeWritten(raw: unknown): T_Written | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeWrittenTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  return { tag: v_tag };
}

export type T_WrittenTag = "written";

export function decodeWrittenTag(raw: unknown): T_WrittenTag | Refusal {
  return raw === "written" ? raw : refusal;
}
