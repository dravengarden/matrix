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

export type T_Key = string & { readonly [brand]: "Session.Key" };

export function isKey(raw: unknown): raw is T_Key {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 256 && "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".includes(c));
}
export function makeKey(raw: unknown): T_Key | Refusal {
  return isKey(raw) ? raw : new Refusal("", "Key", raw);
}

export function decodeKey(raw: unknown): T_Key | Refusal {
  return makeKey(raw);
}

export type T_Body = string & { readonly [brand]: "Session.Body" };

export function isBody(raw: unknown): raw is T_Body {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 8192;
}
export function makeBody(raw: unknown): T_Body | Refusal {
  return isBody(raw) ? raw : new Refusal("", "Body", raw);
}

export function decodeBody(raw: unknown): T_Body | Refusal {
  return makeBody(raw);
}

export type T_PromptState = "waiting" | "being_sent" | "running" | "answered" | "ended_without_reply" | "not_sent" | "unknown";

export function decodePromptState(raw: unknown): T_PromptState | Refusal {
  return raw === "waiting" || raw === "being_sent" || raw === "running" || raw === "answered" || raw === "ended_without_reply" || raw === "not_sent" || raw === "unknown" ? raw : new Refusal("", "waiting | being_sent | running | answered | ended_without_reply | not_sent | unknown", raw);
}

export type T_ReplyRef = { readonly prompt: T_Key; readonly reply_id: T_Key };

export function decodeReplyRef(raw: unknown): T_ReplyRef | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["prompt", "reply_id"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeKey(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  if (!Object.hasOwn(raw, "reply_id")) return new Refusal("reply_id", "required");
  const v_reply_id = decodeKey(raw["reply_id"]);
  if (v_reply_id instanceof Refusal) return v_reply_id.at("reply_id");
  return { prompt: v_prompt, reply_id: v_reply_id };
}

export type T_Accepted = { readonly id: T_Key; readonly text: T_Body; readonly status: T_PromptState; readonly reason: T_Body; readonly attempt_id?: T_Key; readonly reply?: T_ReplyRef };

export function decodeAccepted(raw: unknown): T_Accepted | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "text", "status", "reason", "attempt_id", "reply"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeKey(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodeBody(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  if (!Object.hasOwn(raw, "status")) return new Refusal("status", "required");
  const v_status = decodePromptState(raw["status"]);
  if (v_status instanceof Refusal) return v_status.at("status");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeBody(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  const v_attempt_id = Object.hasOwn(raw, "attempt_id") ? decodeKey(raw["attempt_id"]) : undefined;
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  const v_reply = Object.hasOwn(raw, "reply") ? decodeReplyRef(raw["reply"]) : undefined;
  if (v_reply instanceof Refusal) return v_reply.at("reply");
  return { id: v_id, text: v_text, status: v_status, reason: v_reason, ...(v_attempt_id === undefined ? {} : { attempt_id: v_attempt_id }), ...(v_reply === undefined ? {} : { reply: v_reply }) };
}

export type T_Action = "start_worker" | "write_prompt" | "stop";

export function decodeAction(raw: unknown): T_Action | Refusal {
  return raw === "start_worker" || raw === "write_prompt" || raw === "stop" ? raw : new Refusal("", "start_worker | write_prompt | stop", raw);
}

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_Admission = { readonly held: T_Flag; readonly spaced: T_Flag; readonly brake: T_Flag };

export function decodeAdmission(raw: unknown): T_Admission | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["held", "spaced", "brake"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "held")) return new Refusal("held", "required");
  const v_held = decodeFlag(raw["held"]);
  if (v_held instanceof Refusal) return v_held.at("held");
  if (!Object.hasOwn(raw, "spaced")) return new Refusal("spaced", "required");
  const v_spaced = decodeFlag(raw["spaced"]);
  if (v_spaced instanceof Refusal) return v_spaced.at("spaced");
  if (!Object.hasOwn(raw, "brake")) return new Refusal("brake", "required");
  const v_brake = decodeFlag(raw["brake"]);
  if (v_brake instanceof Refusal) return v_brake.at("brake");
  return { held: v_held, spaced: v_spaced, brake: v_brake };
}

export type T_AnswerTag = "approve";

export function decodeAnswerTag(raw: unknown): T_AnswerTag | Refusal {
  return raw === "approve" ? raw : refusal;
}

export type T_Sender = "person" | "agent";

export function decodeSender(raw: unknown): T_Sender | Refusal {
  return raw === "person" || raw === "agent" ? raw : new Refusal("", "person | agent", raw);
}

export type T_Count = number & { readonly [brand]: "Session.Count" };

export function isCount(raw: unknown): raw is T_Count {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeCount(raw: unknown): T_Count | Refusal {
  return isCount(raw) ? raw : new Refusal("", "Count", raw);
}

export function decodeCount(raw: unknown): T_Count | Refusal {
  return makeCount(raw);
}

export type T_Approve = { readonly tag: T_AnswerTag; readonly by: T_Sender; readonly epoch: T_Count; readonly sequence: T_Count; readonly request: T_Key; readonly option: T_Key };

export function decodeApprove(raw: unknown): T_Approve | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "by", "epoch", "sequence", "request", "option"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeAnswerTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "by")) return new Refusal("by", "required");
  const v_by = decodeSender(raw["by"]);
  if (v_by instanceof Refusal) return v_by.at("by");
  if (!Object.hasOwn(raw, "epoch")) return new Refusal("epoch", "required");
  const v_epoch = decodeCount(raw["epoch"]);
  if (v_epoch instanceof Refusal) return v_epoch.at("epoch");
  if (!Object.hasOwn(raw, "sequence")) return new Refusal("sequence", "required");
  const v_sequence = decodeCount(raw["sequence"]);
  if (v_sequence instanceof Refusal) return v_sequence.at("sequence");
  if (!Object.hasOwn(raw, "request")) return new Refusal("request", "required");
  const v_request = decodeKey(raw["request"]);
  if (v_request instanceof Refusal) return v_request.at("request");
  if (!Object.hasOwn(raw, "option")) return new Refusal("option", "required");
  const v_option = decodeKey(raw["option"]);
  if (v_option instanceof Refusal) return v_option.at("option");
  return { tag: v_tag, by: v_by, epoch: v_epoch, sequence: v_sequence, request: v_request, option: v_option };
}

export type T_Code = "accepted" | "duplicate" | "held" | "spacing" | "brake" | "stopped" | "busy" | "limit" | "stale" | "gap" | "uncertain";

export function decodeCode(raw: unknown): T_Code | Refusal {
  return raw === "accepted" || raw === "duplicate" || raw === "held" || raw === "spacing" || raw === "brake" || raw === "stopped" || raw === "busy" || raw === "limit" || raw === "stale" || raw === "gap" || raw === "uncertain" ? raw : new Refusal("", "accepted | duplicate | held | spacing | brake | stopped | busy | limit | stale | gap | uncertain", raw);
}

export type T_CreateTag = "create";

export function decodeCreateTag(raw: unknown): T_CreateTag | Refusal {
  return raw === "create" ? raw : refusal;
}

export type T_Digest = string & { readonly [brand]: "Session.Digest" };

export function isDigest(raw: unknown): raw is T_Digest {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 64 && "0123456789abcdef".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "0123456789abcdef".includes(c));
}
export function makeDigest(raw: unknown): T_Digest | Refusal {
  return isDigest(raw) ? raw : new Refusal("", "Digest", raw);
}

export function decodeDigest(raw: unknown): T_Digest | Refusal {
  return makeDigest(raw);
}

export type T_Provider = { readonly id: T_Key; readonly digest: T_Digest; readonly enabled: T_Flag; readonly idle_restart?: T_Flag };

export function decodeProvider(raw: unknown): T_Provider | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "digest", "enabled", "idle_restart"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeKey(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "digest")) return new Refusal("digest", "required");
  const v_digest = decodeDigest(raw["digest"]);
  if (v_digest instanceof Refusal) return v_digest.at("digest");
  if (!Object.hasOwn(raw, "enabled")) return new Refusal("enabled", "required");
  const v_enabled = decodeFlag(raw["enabled"]);
  if (v_enabled instanceof Refusal) return v_enabled.at("enabled");
  const v_idle_restart = Object.hasOwn(raw, "idle_restart") ? decodeFlag(raw["idle_restart"]) : undefined;
  if (v_idle_restart instanceof Refusal) return v_idle_restart.at("idle_restart");
  return { id: v_id, digest: v_digest, enabled: v_enabled, ...(v_idle_restart === undefined ? {} : { idle_restart: v_idle_restart }) };
}

export type T_Submission = { readonly id: T_Key; readonly text: T_Body; readonly by: T_Sender; readonly notify?: T_Key };

export function decodeSubmission(raw: unknown): T_Submission | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "text", "by", "notify"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeKey(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodeBody(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  if (!Object.hasOwn(raw, "by")) return new Refusal("by", "required");
  const v_by = decodeSender(raw["by"]);
  if (v_by instanceof Refusal) return v_by.at("by");
  const v_notify = Object.hasOwn(raw, "notify") ? decodeKey(raw["notify"]) : undefined;
  if (v_notify instanceof Refusal) return v_notify.at("notify");
  return { id: v_id, text: v_text, by: v_by, ...(v_notify === undefined ? {} : { notify: v_notify }) };
}

export type T_Create = { readonly tag: T_CreateTag; readonly session: T_Key; readonly provider: T_Provider; readonly admission: T_Admission; readonly first?: T_Submission };

export function decodeCreate(raw: unknown): T_Create | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session", "provider", "admission", "first"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeCreateTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeKey(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "provider")) return new Refusal("provider", "required");
  const v_provider = decodeProvider(raw["provider"]);
  if (v_provider instanceof Refusal) return v_provider.at("provider");
  if (!Object.hasOwn(raw, "admission")) return new Refusal("admission", "required");
  const v_admission = decodeAdmission(raw["admission"]);
  if (v_admission instanceof Refusal) return v_admission.at("admission");
  const v_first = Object.hasOwn(raw, "first") ? decodeSubmission(raw["first"]) : undefined;
  if (v_first instanceof Refusal) return v_first.at("first");
  return { tag: v_tag, session: v_session, provider: v_provider, admission: v_admission, ...(v_first === undefined ? {} : { first: v_first }) };
}

export type T_SubmitTag = "submit";

export function decodeSubmitTag(raw: unknown): T_SubmitTag | Refusal {
  return raw === "submit" ? raw : refusal;
}

export type T_RestartGate = { readonly provider: T_Provider; readonly admission: T_Admission };

export function decodeRestartGate(raw: unknown): T_RestartGate | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["provider", "admission"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "provider")) return new Refusal("provider", "required");
  const v_provider = decodeProvider(raw["provider"]);
  if (v_provider instanceof Refusal) return v_provider.at("provider");
  if (!Object.hasOwn(raw, "admission")) return new Refusal("admission", "required");
  const v_admission = decodeAdmission(raw["admission"]);
  if (v_admission instanceof Refusal) return v_admission.at("admission");
  return { provider: v_provider, admission: v_admission };
}

export type T_QueueAction = "send_all" | "drop";

export function decodeQueueAction(raw: unknown): T_QueueAction | Refusal {
  return raw === "send_all" || raw === "drop" ? raw : new Refusal("", "send_all | drop", raw);
}

export type T_Keys = readonly T_Key[];

export function decodeKeys(raw: unknown): T_Keys | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 128) return new Refusal("", "length <= 128", raw.length);
  const values = new Array<T_Key>();
  for (const item of raw) {
    const value = decodeKey(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_QueueChoice = { readonly action: T_QueueAction; readonly prompts: T_Keys };

export function decodeQueueChoice(raw: unknown): T_QueueChoice | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["action", "prompts"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "action")) return new Refusal("action", "required");
  const v_action = decodeQueueAction(raw["action"]);
  if (v_action instanceof Refusal) return v_action.at("action");
  if (!Object.hasOwn(raw, "prompts")) return new Refusal("prompts", "required");
  const v_prompts = decodeKeys(raw["prompts"]);
  if (v_prompts instanceof Refusal) return v_prompts.at("prompts");
  return { action: v_action, prompts: v_prompts };
}

export type T_Submit = { readonly tag: T_SubmitTag; readonly prompt: T_Submission; readonly start?: T_RestartGate; readonly after_stop?: T_QueueChoice };

export function decodeSubmit(raw: unknown): T_Submit | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "prompt", "start", "after_stop"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeSubmitTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeSubmission(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  const v_start = Object.hasOwn(raw, "start") ? decodeRestartGate(raw["start"]) : undefined;
  if (v_start instanceof Refusal) return v_start.at("start");
  const v_after_stop = Object.hasOwn(raw, "after_stop") ? decodeQueueChoice(raw["after_stop"]) : undefined;
  if (v_after_stop instanceof Refusal) return v_after_stop.at("after_stop");
  return { tag: v_tag, prompt: v_prompt, ...(v_start === undefined ? {} : { start: v_start }), ...(v_after_stop === undefined ? {} : { after_stop: v_after_stop }) };
}

export type T_StartTag = "start";

export function decodeStartTag(raw: unknown): T_StartTag | Refusal {
  return raw === "start" ? raw : refusal;
}

export type T_Start = { readonly tag: T_StartTag; readonly admission: T_Admission; readonly provider: T_Provider };

export function decodeStart(raw: unknown): T_Start | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "admission", "provider"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeStartTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "admission")) return new Refusal("admission", "required");
  const v_admission = decodeAdmission(raw["admission"]);
  if (v_admission instanceof Refusal) return v_admission.at("admission");
  if (!Object.hasOwn(raw, "provider")) return new Refusal("provider", "required");
  const v_provider = decodeProvider(raw["provider"]);
  if (v_provider instanceof Refusal) return v_provider.at("provider");
  return { tag: v_tag, admission: v_admission, provider: v_provider };
}

export type T_StopTag = "stop";

export function decodeStopTag(raw: unknown): T_StopTag | Refusal {
  return raw === "stop" ? raw : refusal;
}

export type T_Stop = { readonly tag: T_StopTag; readonly prompt: T_Key };

export function decodeStop(raw: unknown): T_Stop | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "prompt"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeStopTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeKey(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  return { tag: v_tag, prompt: v_prompt };
}

export type T_ResumeTag = "resume";

export function decodeResumeTag(raw: unknown): T_ResumeTag | Refusal {
  return raw === "resume" ? raw : refusal;
}

export type T_Resume = { readonly tag: T_ResumeTag; readonly by: T_Sender };

export function decodeResume(raw: unknown): T_Resume | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "by"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeResumeTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "by")) return new Refusal("by", "required");
  const v_by = decodeSender(raw["by"]);
  if (v_by instanceof Refusal) return v_by.at("by");
  return { tag: v_tag, by: v_by };
}

export type T_RestartTag = "restart";

export function decodeRestartTag(raw: unknown): T_RestartTag | Refusal {
  return raw === "restart" ? raw : refusal;
}

export type T_Restart = { readonly tag: T_RestartTag; readonly restored: T_Flag };

export function decodeRestart(raw: unknown): T_Restart | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "restored"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeRestartTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "restored")) return new Refusal("restored", "required");
  const v_restored = decodeFlag(raw["restored"]);
  if (v_restored instanceof Refusal) return v_restored.at("restored");
  return { tag: v_tag, restored: v_restored };
}

export type T_Command = T_Create | T_Submit | T_Start | T_Stop | T_Resume | T_Approve | T_Restart;

export function decodeCommand(raw: unknown): T_Command | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "create": return decodeCreate(raw);
    case "submit": return decodeSubmit(raw);
    case "start": return decodeStart(raw);
    case "stop": return decodeStop(raw);
    case "resume": return decodeResume(raw);
    case "approve": return decodeApprove(raw);
    case "restart": return decodeRestart(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_Phase = "cold" | "starting" | "ready" | "writing" | "running" | "uncertain";

export function decodePhase(raw: unknown): T_Phase | Refusal {
  return raw === "cold" || raw === "starting" || raw === "ready" || raw === "writing" || raw === "running" || raw === "uncertain" ? raw : new Refusal("", "cold | starting | ready | writing | running | uncertain", raw);
}

export type T_Cursor = { readonly phase: T_Phase; readonly queue: T_Keys; readonly stopped: T_Flag; readonly epoch: T_Count; readonly through: T_Count; readonly missing_until: T_Count; readonly attempt_id?: T_Key; readonly current?: T_Key; readonly stop_id?: T_Key; readonly starts: T_Count };

export function decodeCursor(raw: unknown): T_Cursor | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["phase", "queue", "stopped", "epoch", "through", "missing_until", "attempt_id", "current", "stop_id", "starts"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "phase")) return new Refusal("phase", "required");
  const v_phase = decodePhase(raw["phase"]);
  if (v_phase instanceof Refusal) return v_phase.at("phase");
  if (!Object.hasOwn(raw, "queue")) return new Refusal("queue", "required");
  const v_queue = decodeKeys(raw["queue"]);
  if (v_queue instanceof Refusal) return v_queue.at("queue");
  if (!Object.hasOwn(raw, "stopped")) return new Refusal("stopped", "required");
  const v_stopped = decodeFlag(raw["stopped"]);
  if (v_stopped instanceof Refusal) return v_stopped.at("stopped");
  if (!Object.hasOwn(raw, "epoch")) return new Refusal("epoch", "required");
  const v_epoch = decodeCount(raw["epoch"]);
  if (v_epoch instanceof Refusal) return v_epoch.at("epoch");
  if (!Object.hasOwn(raw, "through")) return new Refusal("through", "required");
  const v_through = decodeCount(raw["through"]);
  if (v_through instanceof Refusal) return v_through.at("through");
  if (!Object.hasOwn(raw, "missing_until")) return new Refusal("missing_until", "required");
  const v_missing_until = decodeCount(raw["missing_until"]);
  if (v_missing_until instanceof Refusal) return v_missing_until.at("missing_until");
  const v_attempt_id = Object.hasOwn(raw, "attempt_id") ? decodeKey(raw["attempt_id"]) : undefined;
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  const v_current = Object.hasOwn(raw, "current") ? decodeKey(raw["current"]) : undefined;
  if (v_current instanceof Refusal) return v_current.at("current");
  const v_stop_id = Object.hasOwn(raw, "stop_id") ? decodeKey(raw["stop_id"]) : undefined;
  if (v_stop_id instanceof Refusal) return v_stop_id.at("stop_id");
  if (!Object.hasOwn(raw, "starts")) return new Refusal("starts", "required");
  const v_starts = decodeCount(raw["starts"]);
  if (v_starts instanceof Refusal) return v_starts.at("starts");
  return { phase: v_phase, queue: v_queue, stopped: v_stopped, epoch: v_epoch, through: v_through, missing_until: v_missing_until, ...(v_attempt_id === undefined ? {} : { attempt_id: v_attempt_id }), ...(v_current === undefined ? {} : { current: v_current }), ...(v_stop_id === undefined ? {} : { stop_id: v_stop_id }), starts: v_starts };
}

export type T_Prompt = { readonly id: T_Key; readonly notify?: T_Key; readonly attempt_id?: T_Key };

export function decodePrompt(raw: unknown): T_Prompt | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "notify", "attempt_id"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeKey(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  const v_notify = Object.hasOwn(raw, "notify") ? decodeKey(raw["notify"]) : undefined;
  if (v_notify instanceof Refusal) return v_notify.at("notify");
  const v_attempt_id = Object.hasOwn(raw, "attempt_id") ? decodeKey(raw["attempt_id"]) : undefined;
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  return { id: v_id, ...(v_notify === undefined ? {} : { notify: v_notify }), ...(v_attempt_id === undefined ? {} : { attempt_id: v_attempt_id }) };
}

export type T_Prompts = readonly T_Prompt[];

export function decodePrompts(raw: unknown): T_Prompts | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 128) return new Refusal("", "length <= 128", raw.length);
  const values = new Array<T_Prompt>();
  for (const item of raw) {
    const value = decodePrompt(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_QuestionTag = "question";

export function decodeQuestionTag(raw: unknown): T_QuestionTag | Refusal {
  return raw === "question" ? raw : refusal;
}

export type T_Source = { readonly session: T_Key; readonly epoch: T_Count; readonly sequence: T_Count; readonly attempt_id?: T_Key };

export function decodeSource(raw: unknown): T_Source | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "epoch", "sequence", "attempt_id"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeKey(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "epoch")) return new Refusal("epoch", "required");
  const v_epoch = decodeCount(raw["epoch"]);
  if (v_epoch instanceof Refusal) return v_epoch.at("epoch");
  if (!Object.hasOwn(raw, "sequence")) return new Refusal("sequence", "required");
  const v_sequence = decodeCount(raw["sequence"]);
  if (v_sequence instanceof Refusal) return v_sequence.at("sequence");
  const v_attempt_id = Object.hasOwn(raw, "attempt_id") ? decodeKey(raw["attempt_id"]) : undefined;
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  return { session: v_session, epoch: v_epoch, sequence: v_sequence, ...(v_attempt_id === undefined ? {} : { attempt_id: v_attempt_id }) };
}

export type T_Options = readonly T_Key[];

export function decodeOptions(raw: unknown): T_Options | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 16) return new Refusal("", "length <= 16", raw.length);
  const values = new Array<T_Key>();
  for (const item of raw) {
    const value = decodeKey(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Question = { readonly tag: T_QuestionTag; readonly source: T_Source; readonly request: T_Key; readonly options: T_Options };

export function decodeQuestion(raw: unknown): T_Question | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "source", "request", "options"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeQuestionTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "source")) return new Refusal("source", "required");
  const v_source = decodeSource(raw["source"]);
  if (v_source instanceof Refusal) return v_source.at("source");
  if (!Object.hasOwn(raw, "request")) return new Refusal("request", "required");
  const v_request = decodeKey(raw["request"]);
  if (v_request instanceof Refusal) return v_request.at("request");
  if (!Object.hasOwn(raw, "options")) return new Refusal("options", "required");
  const v_options = decodeOptions(raw["options"]);
  if (v_options instanceof Refusal) return v_options.at("options");
  return { tag: v_tag, source: v_source, request: v_request, options: v_options };
}

export type T_Decision = { readonly question: T_Question; readonly answer_id?: T_Key; readonly option?: T_Key; readonly retry_after?: T_Key };

export function decodeDecision(raw: unknown): T_Decision | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["question", "answer_id", "option", "retry_after"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "question")) return new Refusal("question", "required");
  const v_question = decodeQuestion(raw["question"]);
  if (v_question instanceof Refusal) return v_question.at("question");
  const v_answer_id = Object.hasOwn(raw, "answer_id") ? decodeKey(raw["answer_id"]) : undefined;
  if (v_answer_id instanceof Refusal) return v_answer_id.at("answer_id");
  const v_option = Object.hasOwn(raw, "option") ? decodeKey(raw["option"]) : undefined;
  if (v_option instanceof Refusal) return v_option.at("option");
  const v_retry_after = Object.hasOwn(raw, "retry_after") ? decodeKey(raw["retry_after"]) : undefined;
  if (v_retry_after instanceof Refusal) return v_retry_after.at("retry_after");
  return { question: v_question, ...(v_answer_id === undefined ? {} : { answer_id: v_answer_id }), ...(v_option === undefined ? {} : { option: v_option }), ...(v_retry_after === undefined ? {} : { retry_after: v_retry_after }) };
}

export type T_Decisions = readonly T_Decision[];

export function decodeDecisions(raw: unknown): T_Decisions | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 128) return new Refusal("", "length <= 128", raw.length);
  const values = new Array<T_Decision>();
  for (const item of raw) {
    const value = decodeDecision(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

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
