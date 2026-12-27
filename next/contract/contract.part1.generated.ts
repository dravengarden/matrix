// Generated from contract.tsp. Do not edit.
export class Refusal {
  readonly refused: true = true;
  readonly field: string;
  readonly rule: string;
  readonly value: unknown;
  constructor(field: string = "", rule: string = "invalid type", value?: unknown) {
    this.field = field;
    this.rule = rule;
    this.value = value;
  }
  at(field: string): Refusal {
    return new Refusal(field + (this.field === "" ? "" : "." + this.field), this.rule, this.value);
  }
}
export const refusal: Refusal = new Refusal();
export function record(raw: unknown): raw is Readonly<Record<string, unknown>> {
  return typeof raw === "object" && raw !== null && !Array.isArray(raw)
    && (Object.getPrototypeOf(raw) === Object.prototype || Object.getPrototypeOf(raw) === null);
}

export function array(raw: unknown): raw is readonly unknown[] { return Array.isArray(raw); }

export declare const brand: unique symbol;

export type T_AcceptedTag = "accepted";

export function decodeAcceptedTag(raw: unknown): T_AcceptedTag | Refusal {
  return raw === "accepted" ? raw : refusal;
}

export type T_Accepted = { readonly tag: T_AcceptedTag };

export function decodeAccepted(raw: unknown): T_Accepted | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeAcceptedTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  return { tag: v_tag };
}

export type T_Number = number & { readonly [brand]: "Actor.Number" };

export function isNumber(raw: unknown): raw is T_Number {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeNumber(raw: unknown): T_Number | Refusal {
  return isNumber(raw) ? raw : new Refusal("", "Number", raw);
}

export function decodeNumber(raw: unknown): T_Number | Refusal {
  return makeNumber(raw);
}

export type T_Id = string & { readonly [brand]: "Actor.Id" };

export function isId(raw: unknown): raw is T_Id {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 256 && "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".includes(c));
}
export function makeId(raw: unknown): T_Id | Refusal {
  return isId(raw) ? raw : new Refusal("", "Id", raw);
}

export function decodeId(raw: unknown): T_Id | Refusal {
  return makeId(raw);
}

export type T_State = string & { readonly [brand]: "Actor.State" };

export function isState(raw: unknown): raw is T_State {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 106496;
}
export function makeState(raw: unknown): T_State | Refusal {
  return isState(raw) ? raw : new Refusal("", "State", raw);
}

export function decodeState(raw: unknown): T_State | Refusal {
  return makeState(raw);
}

export type T_MessageTag = "message";

export function decodeMessageTag(raw: unknown): T_MessageTag | Refusal {
  return raw === "message" ? raw : refusal;
}

export type T_Payload = string & { readonly [brand]: "Actor.Payload" };

export function isPayload(raw: unknown): raw is T_Payload {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 65536;
}
export function makePayload(raw: unknown): T_Payload | Refusal {
  return isPayload(raw) ? raw : new Refusal("", "Payload", raw);
}

export function decodePayload(raw: unknown): T_Payload | Refusal {
  return makePayload(raw);
}

export type T_Message = { readonly tag: T_MessageTag; readonly payload: T_Payload };

export function decodeMessage(raw: unknown): T_Message | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "payload"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeMessageTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "payload")) return new Refusal("payload", "required");
  const v_payload = decodePayload(raw["payload"]);
  if (v_payload instanceof Refusal) return v_payload.at("payload");
  return { tag: v_tag, payload: v_payload };
}

export type T_WorkerEventTag = "worker_event";

export function decodeWorkerEventTag(raw: unknown): T_WorkerEventTag | Refusal {
  return raw === "worker_event" ? raw : refusal;
}

export type T_WorkerEvent = { readonly tag: T_WorkerEventTag; readonly payload: T_Payload };

export function decodeWorkerEvent(raw: unknown): T_WorkerEvent | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "payload"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeWorkerEventTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "payload")) return new Refusal("payload", "required");
  const v_payload = decodePayload(raw["payload"]);
  if (v_payload instanceof Refusal) return v_payload.at("payload");
  return { tag: v_tag, payload: v_payload };
}

export type T_EffectResultTag = "effect_result";

export function decodeEffectResultTag(raw: unknown): T_EffectResultTag | Refusal {
  return raw === "effect_result" ? raw : refusal;
}

export type T_WrittenTag = "written";

export function decodeWrittenTag(raw: unknown): T_WrittenTag | Refusal {
  return raw === "written" ? raw : refusal;
}

export type T_Written = { readonly tag: T_WrittenTag };

export function decodeWritten(raw: unknown): T_Written | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeWrittenTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  return { tag: v_tag };
}

export type T_NotWrittenTag = "not_written";

export function decodeNotWrittenTag(raw: unknown): T_NotWrittenTag | Refusal {
  return raw === "not_written" ? raw : refusal;
}

export type T_NotWritten = { readonly tag: T_NotWrittenTag; readonly proof: T_Id };

export function decodeNotWritten(raw: unknown): T_NotWritten | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "proof"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeNotWrittenTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "proof")) return new Refusal("proof", "required");
  const v_proof = decodeId(raw["proof"]);
  if (v_proof instanceof Refusal) return v_proof.at("proof");
  return { tag: v_tag, proof: v_proof };
}

export type T_UnknownTag = "unknown";

export function decodeUnknownTag(raw: unknown): T_UnknownTag | Refusal {
  return raw === "unknown" ? raw : refusal;
}

export type T_Unknown = { readonly tag: T_UnknownTag };

export function decodeUnknown(raw: unknown): T_Unknown | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeUnknownTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  return { tag: v_tag };
}

export type T_Outcome = T_Written | T_NotWritten | T_Unknown;

export function decodeOutcome(raw: unknown): T_Outcome | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "written": return decodeWritten(raw);
    case "not_written": return decodeNotWritten(raw);
    case "unknown": return decodeUnknown(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_EffectResult = { readonly tag: T_EffectResultTag; readonly attempt_id: T_Id; readonly outcome: T_Outcome };

export function decodeEffectResult(raw: unknown): T_EffectResult | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "attempt_id", "outcome"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeEffectResultTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeId(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  if (!Object.hasOwn(raw, "outcome")) return new Refusal("outcome", "required");
  const v_outcome = decodeOutcome(raw["outcome"]);
  if (v_outcome instanceof Refusal) return v_outcome.at("outcome");
  return { tag: v_tag, attempt_id: v_attempt_id, outcome: v_outcome };
}

export type T_TimerTag = "timer";

export function decodeTimerTag(raw: unknown): T_TimerTag | Refusal {
  return raw === "timer" ? raw : refusal;
}

export type T_Timer = { readonly tag: T_TimerTag; readonly timer_id: T_Id; readonly payload: T_Payload };

export function decodeTimer(raw: unknown): T_Timer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "timer_id", "payload"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeTimerTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "timer_id")) return new Refusal("timer_id", "required");
  const v_timer_id = decodeId(raw["timer_id"]);
  if (v_timer_id instanceof Refusal) return v_timer_id.at("timer_id");
  if (!Object.hasOwn(raw, "payload")) return new Refusal("payload", "required");
  const v_payload = decodePayload(raw["payload"]);
  if (v_payload instanceof Refusal) return v_payload.at("payload");
  return { tag: v_tag, timer_id: v_timer_id, payload: v_payload };
}

export type T_Input = T_Message | T_WorkerEvent | T_EffectResult | T_Timer;

export function decodeInput(raw: unknown): T_Input | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "message": return decodeMessage(raw);
    case "worker_event": return decodeWorkerEvent(raw);
    case "effect_result": return decodeEffectResult(raw);
    case "timer": return decodeTimer(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_ActorInput = { readonly now_ms: T_Number; readonly input_id: T_Id; readonly state: T_State; readonly input: T_Input };

export function decodeActorInput(raw: unknown): T_ActorInput | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["now_ms", "input_id", "state", "input"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "now_ms")) return new Refusal("now_ms", "required");
  const v_now_ms = decodeNumber(raw["now_ms"]);
  if (v_now_ms instanceof Refusal) return v_now_ms.at("now_ms");
  if (!Object.hasOwn(raw, "input_id")) return new Refusal("input_id", "required");
  const v_input_id = decodeId(raw["input_id"]);
  if (v_input_id instanceof Refusal) return v_input_id.at("input_id");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeState(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  if (!Object.hasOwn(raw, "input")) return new Refusal("input", "required");
  const v_input = decodeInput(raw["input"]);
  if (v_input instanceof Refusal) return v_input.at("input");
  return { now_ms: v_now_ms, input_id: v_input_id, state: v_state, input: v_input };
}

export type T_Actors = readonly T_Id[];

export function decodeActors(raw: unknown): T_Actors | Refusal {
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

export type T_AnswerPermissionTag = "answer_permission";

export function decodeAnswerPermissionTag(raw: unknown): T_AnswerPermissionTag | Refusal {
  return raw === "answer_permission" ? raw : refusal;
}

export type T_AttemptRef = { readonly attempt_id: T_Id; readonly session: T_Id; readonly epoch: T_Number };

export function decodeAttemptRef(raw: unknown): T_AttemptRef | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["attempt_id", "session", "epoch"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeId(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "epoch")) return new Refusal("epoch", "required");
  const v_epoch = decodeNumber(raw["epoch"]);
  if (v_epoch instanceof Refusal) return v_epoch.at("epoch");
  return { attempt_id: v_attempt_id, session: v_session, epoch: v_epoch };
}

export type T_AnswerIntent = { readonly tag: T_AnswerPermissionTag; readonly attempt: T_AttemptRef; readonly answer_id: T_Id; readonly request_id: T_Id; readonly option_id: T_Id };

export function decodeAnswerIntent(raw: unknown): T_AnswerIntent | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "attempt", "answer_id", "request_id", "option_id"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeAnswerPermissionTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "attempt")) return new Refusal("attempt", "required");
  const v_attempt = decodeAttemptRef(raw["attempt"]);
  if (v_attempt instanceof Refusal) return v_attempt.at("attempt");
  if (!Object.hasOwn(raw, "answer_id")) return new Refusal("answer_id", "required");
  const v_answer_id = decodeId(raw["answer_id"]);
  if (v_answer_id instanceof Refusal) return v_answer_id.at("answer_id");
  if (!Object.hasOwn(raw, "request_id")) return new Refusal("request_id", "required");
  const v_request_id = decodeId(raw["request_id"]);
  if (v_request_id instanceof Refusal) return v_request_id.at("request_id");
  if (!Object.hasOwn(raw, "option_id")) return new Refusal("option_id", "required");
  const v_option_id = decodeId(raw["option_id"]);
  if (v_option_id instanceof Refusal) return v_option_id.at("option_id");
  return { tag: v_tag, attempt: v_attempt, answer_id: v_answer_id, request_id: v_request_id, option_id: v_option_id };
}

export type T_AttemptNumber = number & { readonly [brand]: "Actor.AttemptNumber" };

export function isAttemptNumber(raw: unknown): raw is T_AttemptNumber {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 1 && raw <= 9007199254740991;
}
export function makeAttemptNumber(raw: unknown): T_AttemptNumber | Refusal {
  return isAttemptNumber(raw) ? raw : new Refusal("", "AttemptNumber", raw);
}

export function decodeAttemptNumber(raw: unknown): T_AttemptNumber | Refusal {
  return makeAttemptNumber(raw);
}

export type T_Attempt = { readonly attempt_id: T_Id; readonly session: T_Id; readonly epoch: T_Number; readonly number: T_AttemptNumber };

export function decodeAttempt(raw: unknown): T_Attempt | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["attempt_id", "session", "epoch", "number"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeId(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "epoch")) return new Refusal("epoch", "required");
  const v_epoch = decodeNumber(raw["epoch"]);
  if (v_epoch instanceof Refusal) return v_epoch.at("epoch");
  if (!Object.hasOwn(raw, "number")) return new Refusal("number", "required");
  const v_number = decodeAttemptNumber(raw["number"]);
  if (v_number instanceof Refusal) return v_number.at("number");
  return { attempt_id: v_attempt_id, session: v_session, epoch: v_epoch, number: v_number };
}

export type T_AnswerPermission = { readonly tag: T_AnswerPermissionTag; readonly attempt: T_Attempt; readonly answer_id: T_Id; readonly request_id: T_Id; readonly option_id: T_Id };

export function decodeAnswerPermission(raw: unknown): T_AnswerPermission | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "attempt", "answer_id", "request_id", "option_id"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeAnswerPermissionTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "attempt")) return new Refusal("attempt", "required");
  const v_attempt = decodeAttempt(raw["attempt"]);
  if (v_attempt instanceof Refusal) return v_attempt.at("attempt");
  if (!Object.hasOwn(raw, "answer_id")) return new Refusal("answer_id", "required");
  const v_answer_id = decodeId(raw["answer_id"]);
  if (v_answer_id instanceof Refusal) return v_answer_id.at("answer_id");
  if (!Object.hasOwn(raw, "request_id")) return new Refusal("request_id", "required");
  const v_request_id = decodeId(raw["request_id"]);
  if (v_request_id instanceof Refusal) return v_request_id.at("request_id");
  if (!Object.hasOwn(raw, "option_id")) return new Refusal("option_id", "required");
  const v_option_id = decodeId(raw["option_id"]);
  if (v_option_id instanceof Refusal) return v_option_id.at("option_id");
  return { tag: v_tag, attempt: v_attempt, answer_id: v_answer_id, request_id: v_request_id, option_id: v_option_id };
}

export type T_NotAcceptedTag = "not_accepted";

export function decodeNotAcceptedTag(raw: unknown): T_NotAcceptedTag | Refusal {
  return raw === "not_accepted" ? raw : refusal;
}

export type T_Reason = string & { readonly [brand]: "Actor.Reason" };

export function isReason(raw: unknown): raw is T_Reason {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 512;
}
export function makeReason(raw: unknown): T_Reason | Refusal {
  return isReason(raw) ? raw : new Refusal("", "Reason", raw);
}

export function decodeReason(raw: unknown): T_Reason | Refusal {
  return makeReason(raw);
}

export type T_NotAccepted = { readonly tag: T_NotAcceptedTag; readonly reason: T_Reason };

export function decodeNotAccepted(raw: unknown): T_NotAccepted | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "reason"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeNotAcceptedTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeReason(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { tag: v_tag, reason: v_reason };
}

export type T_CommandAnswer = T_Accepted | T_NotAccepted;

export function decodeCommandAnswer(raw: unknown): T_CommandAnswer | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "accepted": return decodeAccepted(raw);
    case "not_accepted": return decodeNotAccepted(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_Commit = "committed" | "already_applied" | "stale";

export function decodeCommit(raw: unknown): T_Commit | Refusal {
  return raw === "committed" || raw === "already_applied" || raw === "stale" ? raw : new Refusal("", "committed | already_applied | stale", raw);
}

export type T_EffectClass = "repeatable" | "lookup" | "never_repeat";

export function decodeEffectClass(raw: unknown): T_EffectClass | Refusal {
  return raw === "repeatable" || raw === "lookup" || raw === "never_repeat" ? raw : new Refusal("", "repeatable | lookup | never_repeat", raw);
}

export type T_Effect = { readonly effect_id: T_Id; readonly kind: T_Id; readonly class: T_EffectClass; readonly payload: T_Payload };

export function decodeEffect(raw: unknown): T_Effect | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["effect_id", "kind", "class", "payload"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "effect_id")) return new Refusal("effect_id", "required");
  const v_effect_id = decodeId(raw["effect_id"]);
  if (v_effect_id instanceof Refusal) return v_effect_id.at("effect_id");
  if (!Object.hasOwn(raw, "kind")) return new Refusal("kind", "required");
  const v_kind = decodeId(raw["kind"]);
  if (v_kind instanceof Refusal) return v_kind.at("kind");
  if (!Object.hasOwn(raw, "class")) return new Refusal("class", "required");
  const v_class = decodeEffectClass(raw["class"]);
  if (v_class instanceof Refusal) return v_class.at("class");
  if (!Object.hasOwn(raw, "payload")) return new Refusal("payload", "required");
  const v_payload = decodePayload(raw["payload"]);
  if (v_payload instanceof Refusal) return v_payload.at("payload");
  return { effect_id: v_effect_id, kind: v_kind, class: v_class, payload: v_payload };
}

export type T_Effects = readonly T_Effect[];

export function decodeEffects(raw: unknown): T_Effects | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 128) return new Refusal("", "length <= 128", raw.length);
  const values = new Array<T_Effect>();
  for (const item of raw) {
    const value = decodeEffect(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Contract = { readonly state: T_State; readonly command: T_ActorInput; readonly effects: T_Effects };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["state", "command", "effects"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeState(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  if (!Object.hasOwn(raw, "command")) return new Refusal("command", "required");
  const v_command = decodeActorInput(raw["command"]);
  if (v_command instanceof Refusal) return v_command.at("command");
  if (!Object.hasOwn(raw, "effects")) return new Refusal("effects", "required");
  const v_effects = decodeEffects(raw["effects"]);
  if (v_effects instanceof Refusal) return v_effects.at("effects");
  return { state: v_state, command: v_command, effects: v_effects };
}

export type T_Data = string & { readonly [brand]: "Actor.Data" };

export function isData(raw: unknown): raw is T_Data {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 1048576;
}
export function makeData(raw: unknown): T_Data | Refusal {
  return isData(raw) ? raw : new Refusal("", "Data", raw);
}

export function decodeData(raw: unknown): T_Data | Refusal {
  return makeData(raw);
}

export type T_Events = readonly T_WorkerEvent[];

export function decodeEvents(raw: unknown): T_Events | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 128) return new Refusal("", "length <= 128", raw.length);
  const values = new Array<T_WorkerEvent>();
  for (const item of raw) {
    const value = decodeWorkerEvent(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_LogText = string & { readonly [brand]: "Actor.LogText" };

export function isLogText(raw: unknown): raw is T_LogText {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 8192;
}
export function makeLogText(raw: unknown): T_LogText | Refusal {
  return isLogText(raw) ? raw : new Refusal("", "LogText", raw);
}

export function decodeLogText(raw: unknown): T_LogText | Refusal {
  return makeLogText(raw);
}

export type T_Log = readonly T_LogText[];

export function decodeLog(raw: unknown): T_Log | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 128) return new Refusal("", "length <= 128", raw.length);
  const values = new Array<T_LogText>();
  for (const item of raw) {
    const value = decodeLogText(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Rights = readonly T_Id[];

export function decodeRights(raw: unknown): T_Rights | Refusal {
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

export type T_Manifest = { readonly id: T_Id; readonly version: T_Id; readonly actors: T_Actors; readonly contract_version: T_Id; readonly requested_rights: T_Rights; readonly settings_schema: T_Data; readonly machine_program?: T_Id };

export function decodeManifest(raw: unknown): T_Manifest | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "version", "actors", "contract_version", "requested_rights", "settings_schema", "machine_program"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "version")) return new Refusal("version", "required");
  const v_version = decodeId(raw["version"]);
  if (v_version instanceof Refusal) return v_version.at("version");
  if (!Object.hasOwn(raw, "actors")) return new Refusal("actors", "required");
  const v_actors = decodeActors(raw["actors"]);
  if (v_actors instanceof Refusal) return v_actors.at("actors");
  if (!Object.hasOwn(raw, "contract_version")) return new Refusal("contract_version", "required");
  const v_contract_version = decodeId(raw["contract_version"]);
  if (v_contract_version instanceof Refusal) return v_contract_version.at("contract_version");
  if (!Object.hasOwn(raw, "requested_rights")) return new Refusal("requested_rights", "required");
  const v_requested_rights = decodeRights(raw["requested_rights"]);
  if (v_requested_rights instanceof Refusal) return v_requested_rights.at("requested_rights");
  if (!Object.hasOwn(raw, "settings_schema")) return new Refusal("settings_schema", "required");
  const v_settings_schema = decodeData(raw["settings_schema"]);
  if (v_settings_schema instanceof Refusal) return v_settings_schema.at("settings_schema");
  const v_machine_program = Object.hasOwn(raw, "machine_program") ? decodeId(raw["machine_program"]) : undefined;
  if (v_machine_program instanceof Refusal) return v_machine_program.at("machine_program");
  return { id: v_id, version: v_version, actors: v_actors, contract_version: v_contract_version, requested_rights: v_requested_rights, settings_schema: v_settings_schema, ...(v_machine_program === undefined ? {} : { machine_program: v_machine_program }) };
}

export type T_Outgoing = { readonly actor: T_Id; readonly input_id: T_Id; readonly input: T_Message };

export function decodeOutgoing(raw: unknown): T_Outgoing | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["actor", "input_id", "input"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "actor")) return new Refusal("actor", "required");
  const v_actor = decodeId(raw["actor"]);
  if (v_actor instanceof Refusal) return v_actor.at("actor");
  if (!Object.hasOwn(raw, "input_id")) return new Refusal("input_id", "required");
  const v_input_id = decodeId(raw["input_id"]);
  if (v_input_id instanceof Refusal) return v_input_id.at("input_id");
  if (!Object.hasOwn(raw, "input")) return new Refusal("input", "required");
  const v_input = decodeMessage(raw["input"]);
  if (v_input instanceof Refusal) return v_input.at("input");
  return { actor: v_actor, input_id: v_input_id, input: v_input };
}

export type T_Messages = readonly T_Outgoing[];

export function decodeMessages(raw: unknown): T_Messages | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 128) return new Refusal("", "length <= 128", raw.length);
  const values = new Array<T_Outgoing>();
  for (const item of raw) {
    const value = decodeOutgoing(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Page = { readonly cursor: T_Data; readonly events: T_Events };

export function decodePage(raw: unknown): T_Page | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["cursor", "events"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "cursor")) return new Refusal("cursor", "required");
  const v_cursor = decodeData(raw["cursor"]);
  if (v_cursor instanceof Refusal) return v_cursor.at("cursor");
  if (!Object.hasOwn(raw, "events")) return new Refusal("events", "required");
  const v_events = decodeEvents(raw["events"]);
  if (v_events instanceof Refusal) return v_events.at("events");
  return { cursor: v_cursor, events: v_events };
}

export type T_PromptRef = { readonly prompt: T_Id; readonly text_id: T_Id };

export function decodePromptRef(raw: unknown): T_PromptRef | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["prompt", "text_id"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeId(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  if (!Object.hasOwn(raw, "text_id")) return new Refusal("text_id", "required");
  const v_text_id = decodeId(raw["text_id"]);
  if (v_text_id instanceof Refusal) return v_text_id.at("text_id");
  return { prompt: v_prompt, text_id: v_text_id };
}

export type T_PromptState = "waiting" | "being_sent" | "running" | "answered" | "ended_without_reply" | "not_sent" | "unknown";

export function decodePromptState(raw: unknown): T_PromptState | Refusal {
  return raw === "waiting" || raw === "being_sent" || raw === "running" || raw === "answered" || raw === "ended_without_reply" || raw === "not_sent" || raw === "unknown" ? raw : new Refusal("", "waiting | being_sent | running | answered | ended_without_reply | not_sent | unknown", raw);
}

export type T_Schedule = { readonly due_ms: T_Number; readonly timer: T_Timer };

export function decodeSchedule(raw: unknown): T_Schedule | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["due_ms", "timer"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "due_ms")) return new Refusal("due_ms", "required");
  const v_due_ms = decodeNumber(raw["due_ms"]);
  if (v_due_ms instanceof Refusal) return v_due_ms.at("due_ms");
  if (!Object.hasOwn(raw, "timer")) return new Refusal("timer", "required");
  const v_timer = decodeTimer(raw["timer"]);
  if (v_timer instanceof Refusal) return v_timer.at("timer");
  return { due_ms: v_due_ms, timer: v_timer };
}

export type T_Timers = readonly T_Schedule[];

export function decodeTimers(raw: unknown): T_Timers | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 128) return new Refusal("", "length <= 128", raw.length);
  const values = new Array<T_Schedule>();
  for (const item of raw) {
    const value = decodeSchedule(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Proposal = { readonly answer?: T_CommandAnswer; readonly state: T_State; readonly log: T_Log; readonly messages: T_Messages; readonly timers: T_Timers; readonly effects: T_Effects };

export function decodeProposal(raw: unknown): T_Proposal | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["answer", "state", "log", "messages", "timers", "effects"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_answer = Object.hasOwn(raw, "answer") ? decodeCommandAnswer(raw["answer"]) : undefined;
  if (v_answer instanceof Refusal) return v_answer.at("answer");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeState(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  if (!Object.hasOwn(raw, "log")) return new Refusal("log", "required");
  const v_log = decodeLog(raw["log"]);
  if (v_log instanceof Refusal) return v_log.at("log");
  if (!Object.hasOwn(raw, "messages")) return new Refusal("messages", "required");
  const v_messages = decodeMessages(raw["messages"]);
  if (v_messages instanceof Refusal) return v_messages.at("messages");
  if (!Object.hasOwn(raw, "timers")) return new Refusal("timers", "required");
  const v_timers = decodeTimers(raw["timers"]);
  if (v_timers instanceof Refusal) return v_timers.at("timers");
  if (!Object.hasOwn(raw, "effects")) return new Refusal("effects", "required");
  const v_effects = decodeEffects(raw["effects"]);
  if (v_effects instanceof Refusal) return v_effects.at("effects");
  return { ...(v_answer === undefined ? {} : { answer: v_answer }), state: v_state, log: v_log, messages: v_messages, timers: v_timers, effects: v_effects };
}

export type T_ReplyRef = { readonly prompt: T_Id; readonly reply_id: T_Id };

export function decodeReplyRef(raw: unknown): T_ReplyRef | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["prompt", "reply_id"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeId(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  if (!Object.hasOwn(raw, "reply_id")) return new Refusal("reply_id", "required");
  const v_reply_id = decodeId(raw["reply_id"]);
  if (v_reply_id instanceof Refusal) return v_reply_id.at("reply_id");
  return { prompt: v_prompt, reply_id: v_reply_id };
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

export type T_StartState = "held" | "waiting" | "starting" | "ready" | "refused" | "unknown";

export function decodeStartState(raw: unknown): T_StartState | Refusal {
  return raw === "held" || raw === "waiting" || raw === "starting" || raw === "ready" || raw === "refused" || raw === "unknown" ? raw : new Refusal("", "held | waiting | starting | ready | refused | unknown", raw);
}
