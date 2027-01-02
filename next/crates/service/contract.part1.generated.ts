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

export let newer = false;
/** Reads an answer of a service that can be newer than this page. A field that
 * only the newer one knows is left out; everything else is checked as always. */
export function fromService<T>(read: () => T): T {
  newer = true;
  try {
    return read();
  } finally {
    newer = false;
  }
}

export function array(raw: unknown): raw is readonly unknown[] { return Array.isArray(raw); }

export declare const brand: unique symbol;

export type T_AcceptedTag = "accepted";

export function decodeAcceptedTag(raw: unknown): T_AcceptedTag | Refusal {
  return raw === "accepted" ? raw : refusal;
}

export type T_Id = string & { readonly [brand]: "Service.Id" };

export function isId(raw: unknown): raw is T_Id {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 128 && "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".includes(c));
}
export function makeId(raw: unknown): T_Id | Refusal {
  return isId(raw) ? raw : new Refusal("", "Id", raw);
}

export function decodeId(raw: unknown): T_Id | Refusal {
  return makeId(raw);
}

export type T_ReadyTag = "ready";

export function decodeReadyTag(raw: unknown): T_ReadyTag | Refusal {
  return raw === "ready" ? raw : refusal;
}

export type T_Ready = { readonly tag: T_ReadyTag };

export function decodeReady(raw: unknown): T_Ready | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeReadyTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  return { tag: v_tag };
}

export type T_UnknownTag = "unknown";

export function decodeUnknownTag(raw: unknown): T_UnknownTag | Refusal {
  return raw === "unknown" ? raw : refusal;
}

export type T_Detail = string & { readonly [brand]: "Service.Detail" };

export function isDetail(raw: unknown): raw is T_Detail {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 512;
}
export function makeDetail(raw: unknown): T_Detail | Refusal {
  return isDetail(raw) ? raw : new Refusal("", "Detail", raw);
}

export function decodeDetail(raw: unknown): T_Detail | Refusal {
  return makeDetail(raw);
}

export type T_Unknown = { readonly tag: T_UnknownTag; readonly attempt_id: T_Id; readonly link: T_Detail; readonly reason?: T_Detail };

export function decodeUnknown(raw: unknown): T_Unknown | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "attempt_id", "link", "reason"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeUnknownTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeId(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  if (!Object.hasOwn(raw, "link")) return new Refusal("link", "required");
  const v_link = decodeDetail(raw["link"]);
  if (v_link instanceof Refusal) return v_link.at("link");
  const v_reason = Object.hasOwn(raw, "reason") ? decodeDetail(raw["reason"]) : undefined;
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { tag: v_tag, attempt_id: v_attempt_id, link: v_link, ...(v_reason === undefined ? {} : { reason: v_reason }) };
}

export type T_HeldTag = "held";

export function decodeHeldTag(raw: unknown): T_HeldTag | Refusal {
  return raw === "held" ? raw : refusal;
}

export type T_HeldReason = string & { readonly [brand]: "Service.HeldReason" };

export function isHeldReason(raw: unknown): raw is T_HeldReason {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 512;
}
export function makeHeldReason(raw: unknown): T_HeldReason | Refusal {
  return isHeldReason(raw) ? raw : new Refusal("", "HeldReason", raw);
}

export function decodeHeldReason(raw: unknown): T_HeldReason | Refusal {
  return makeHeldReason(raw);
}

export type T_Held = { readonly tag: T_HeldTag; readonly reason: T_HeldReason };

export function decodeHeld(raw: unknown): T_Held | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "reason"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeHeldTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeHeldReason(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { tag: v_tag, reason: v_reason };
}

export type T_PendingTag = "waiting";

export function decodePendingTag(raw: unknown): T_PendingTag | Refusal {
  return raw === "waiting" ? raw : refusal;
}

export type T_Pending = { readonly tag: T_PendingTag; readonly reason: T_HeldReason };

export function decodePending(raw: unknown): T_Pending | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "reason"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodePendingTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeHeldReason(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { tag: v_tag, reason: v_reason };
}

export type T_StartingTag = "starting";

export function decodeStartingTag(raw: unknown): T_StartingTag | Refusal {
  return raw === "starting" ? raw : refusal;
}

export type T_Starting = { readonly tag: T_StartingTag; readonly attempt_id: T_Id; readonly reason: T_HeldReason };

export function decodeStarting(raw: unknown): T_Starting | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "attempt_id", "reason"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeStartingTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeId(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeHeldReason(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { tag: v_tag, attempt_id: v_attempt_id, reason: v_reason };
}

export type T_RefusedTag = "refused";

export function decodeRefusedTag(raw: unknown): T_RefusedTag | Refusal {
  return raw === "refused" ? raw : refusal;
}

export type T_Refused = { readonly tag: T_RefusedTag; readonly reason: T_HeldReason };

export function decodeRefused(raw: unknown): T_Refused | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "reason"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeRefusedTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeHeldReason(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { tag: v_tag, reason: v_reason };
}

export type T_Start = T_Ready | T_Unknown | T_Held | T_Pending | T_Starting | T_Refused;

export function decodeStart(raw: unknown): T_Start | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "ready": return decodeReady(raw);
    case "unknown": return decodeUnknown(raw);
    case "held": return decodeHeld(raw);
    case "waiting": return decodePending(raw);
    case "starting": return decodeStarting(raw);
    case "refused": return decodeRefused(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_Accepted = { readonly tag: T_AcceptedTag; readonly session: T_Id; readonly operation: T_Id; readonly start?: T_Start; readonly stopping?: T_Detail };

export function decodeAccepted(raw: unknown): T_Accepted | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session", "operation", "start", "stopping"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeAcceptedTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  const v_start = Object.hasOwn(raw, "start") ? decodeStart(raw["start"]) : undefined;
  if (v_start instanceof Refusal) return v_start.at("start");
  const v_stopping = Object.hasOwn(raw, "stopping") ? decodeDetail(raw["stopping"]) : undefined;
  if (v_stopping instanceof Refusal) return v_stopping.at("stopping");
  return { tag: v_tag, session: v_session, operation: v_operation, ...(v_start === undefined ? {} : { start: v_start }), ...(v_stopping === undefined ? {} : { stopping: v_stopping }) };
}

export type T_Activity = "idle" | "busy" | "starting" | "stopping";

export function decodeActivity(raw: unknown): T_Activity | Refusal {
  return raw === "idle" || raw === "busy" || raw === "starting" || raw === "stopping" ? raw : new Refusal("", "idle | busy | starting | stopping", raw);
}

export type T_Again = "offered" | "held" | "going";

export function decodeAgain(raw: unknown): T_Again | Refusal {
  return raw === "offered" || raw === "held" || raw === "going" ? raw : new Refusal("", "offered | held | going", raw);
}

export type T_Count = number & { readonly [brand]: "Service.Count" };

export function isCount(raw: unknown): raw is T_Count {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeCount(raw: unknown): T_Count | Refusal {
  return isCount(raw) ? raw : new Refusal("", "Count", raw);
}

export function decodeCount(raw: unknown): T_Count | Refusal {
  return makeCount(raw);
}

export type T_AgentRef = { readonly id: T_Id; readonly revision: T_Count };

export function decodeAgentRef(raw: unknown): T_AgentRef | Refusal {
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

export type T_AnswerInput = string & { readonly [brand]: "Service.AnswerInput" };

export function isAnswerInput(raw: unknown): raw is T_AnswerInput {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 65536;
}
export function makeAnswerInput(raw: unknown): T_AnswerInput | Refusal {
  return isAnswerInput(raw) ? raw : new Refusal("", "AnswerInput", raw);
}

export function decodeAnswerInput(raw: unknown): T_AnswerInput | Refusal {
  return makeAnswerInput(raw);
}

export type T_ApprovalTag = "approval";

export function decodeApprovalTag(raw: unknown): T_ApprovalTag | Refusal {
  return raw === "approval" ? raw : refusal;
}

export type T_Body = string & { readonly [brand]: "Service.Body" };

export function isBody(raw: unknown): raw is T_Body {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 8192;
}
export function makeBody(raw: unknown): T_Body | Refusal {
  return isBody(raw) ? raw : new Refusal("", "Body", raw);
}

export function decodeBody(raw: unknown): T_Body | Refusal {
  return makeBody(raw);
}

export type T_Options = readonly T_Id[];

export function decodeOptions(raw: unknown): T_Options | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 16) return new Refusal("", "length <= 16", raw.length);
  const values = new Array<T_Id>();
  for (const item of raw) {
    const value = decodeId(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Approval = { readonly tag: T_ApprovalTag; readonly epoch: T_Count; readonly sequence: T_Count; readonly request: T_Id; readonly question: T_Body; readonly reference?: T_Detail; readonly options: T_Options };

export function decodeApproval(raw: unknown): T_Approval | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "epoch", "sequence", "request", "question", "reference", "options"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeApprovalTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "epoch")) return new Refusal("epoch", "required");
  const v_epoch = decodeCount(raw["epoch"]);
  if (v_epoch instanceof Refusal) return v_epoch.at("epoch");
  if (!Object.hasOwn(raw, "sequence")) return new Refusal("sequence", "required");
  const v_sequence = decodeCount(raw["sequence"]);
  if (v_sequence instanceof Refusal) return v_sequence.at("sequence");
  if (!Object.hasOwn(raw, "request")) return new Refusal("request", "required");
  const v_request = decodeId(raw["request"]);
  if (v_request instanceof Refusal) return v_request.at("request");
  if (!Object.hasOwn(raw, "question")) return new Refusal("question", "required");
  const v_question = decodeBody(raw["question"]);
  if (v_question instanceof Refusal) return v_question.at("question");
  const v_reference = Object.hasOwn(raw, "reference") ? decodeDetail(raw["reference"]) : undefined;
  if (v_reference instanceof Refusal) return v_reference.at("reference");
  if (!Object.hasOwn(raw, "options")) return new Refusal("options", "required");
  const v_options = decodeOptions(raw["options"]);
  if (v_options instanceof Refusal) return v_options.at("options");
  return { tag: v_tag, epoch: v_epoch, sequence: v_sequence, request: v_request, question: v_question, ...(v_reference === undefined ? {} : { reference: v_reference }), options: v_options };
}

export type T_ApproveTag = "approve";

export function decodeApproveTag(raw: unknown): T_ApproveTag | Refusal {
  return raw === "approve" ? raw : refusal;
}

export type T_Approve = { readonly tag: T_ApproveTag; readonly operation: T_Id; readonly session: T_Id; readonly epoch: T_Count; readonly sequence: T_Count; readonly request: T_Id; readonly option: T_Id; readonly answer?: T_AnswerInput; readonly position?: T_Count };

export function decodeApprove(raw: unknown): T_Approve | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "epoch", "sequence", "request", "option", "answer", "position"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeApproveTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "epoch")) return new Refusal("epoch", "required");
  const v_epoch = decodeCount(raw["epoch"]);
  if (v_epoch instanceof Refusal) return v_epoch.at("epoch");
  if (!Object.hasOwn(raw, "sequence")) return new Refusal("sequence", "required");
  const v_sequence = decodeCount(raw["sequence"]);
  if (v_sequence instanceof Refusal) return v_sequence.at("sequence");
  if (!Object.hasOwn(raw, "request")) return new Refusal("request", "required");
  const v_request = decodeId(raw["request"]);
  if (v_request instanceof Refusal) return v_request.at("request");
  if (!Object.hasOwn(raw, "option")) return new Refusal("option", "required");
  const v_option = decodeId(raw["option"]);
  if (v_option instanceof Refusal) return v_option.at("option");
  const v_answer = Object.hasOwn(raw, "answer") ? decodeAnswerInput(raw["answer"]) : undefined;
  if (v_answer instanceof Refusal) return v_answer.at("answer");
  const v_position = Object.hasOwn(raw, "position") ? decodeCount(raw["position"]) : undefined;
  if (v_position instanceof Refusal) return v_position.at("position");
  return { tag: v_tag, operation: v_operation, session: v_session, epoch: v_epoch, sequence: v_sequence, request: v_request, option: v_option, ...(v_answer === undefined ? {} : { answer: v_answer }), ...(v_position === undefined ? {} : { position: v_position }) };
}

export type T_AskedSessions = readonly T_Id[];

export function decodeAskedSessions(raw: unknown): T_AskedSessions | Refusal {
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

export type T_UploadKind = "image" | "file";

export function decodeUploadKind(raw: unknown): T_UploadKind | Refusal {
  return raw === "image" || raw === "file" ? raw : new Refusal("", "image | file", raw);
}

export type T_UploadDigest = string & { readonly [brand]: "Service.UploadDigest" };

export function isUploadDigest(raw: unknown): raw is T_UploadDigest {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 64 && "0123456789abcdef".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "0123456789abcdef".includes(c));
}
export function makeUploadDigest(raw: unknown): T_UploadDigest | Refusal {
  return isUploadDigest(raw) ? raw : new Refusal("", "UploadDigest", raw);
}

export function decodeUploadDigest(raw: unknown): T_UploadDigest | Refusal {
  return makeUploadDigest(raw);
}

export type T_UploadName = string & { readonly [brand]: "Service.UploadName" };

export function isUploadName(raw: unknown): raw is T_UploadName {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 255;
}
export function makeUploadName(raw: unknown): T_UploadName | Refusal {
  return isUploadName(raw) ? raw : new Refusal("", "UploadName", raw);
}

export function decodeUploadName(raw: unknown): T_UploadName | Refusal {
  return makeUploadName(raw);
}

export type T_UploadPart = { readonly type: T_UploadKind; readonly digest: T_UploadDigest; readonly name: T_UploadName };

export function decodeUploadPart(raw: unknown): T_UploadPart | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["type", "digest", "name"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "type")) return new Refusal("type", "required");
  const v_type = decodeUploadKind(raw["type"]);
  if (v_type instanceof Refusal) return v_type.at("type");
  if (!Object.hasOwn(raw, "digest")) return new Refusal("digest", "required");
  const v_digest = decodeUploadDigest(raw["digest"]);
  if (v_digest instanceof Refusal) return v_digest.at("digest");
  if (!Object.hasOwn(raw, "name")) return new Refusal("name", "required");
  const v_name = decodeUploadName(raw["name"]);
  if (v_name instanceof Refusal) return v_name.at("name");
  return { type: v_type, digest: v_digest, name: v_name };
}

export type T_Attachments = readonly T_UploadPart[];

export function decodeAttachments(raw: unknown): T_Attachments | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 8) return new Refusal("", "length <= 8", raw.length);
  const values = new Array<T_UploadPart>();
  for (const item of raw) {
    const value = decodeUploadPart(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_CallFlag = boolean;

export function decodeCallFlag(raw: unknown): T_CallFlag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_AutoPolicy = { readonly enabled: T_CallFlag; readonly revision: T_Count };

export function decodeAutoPolicy(raw: unknown): T_AutoPolicy | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["enabled", "revision"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "enabled")) return new Refusal("enabled", "required");
  const v_enabled = decodeCallFlag(raw["enabled"]);
  if (v_enabled instanceof Refusal) return v_enabled.at("enabled");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  return { enabled: v_enabled, revision: v_revision };
}

export type T_AutomationAction = "list" | "show" | "stage" | "challenge" | "challenge_reject" | "challenge_resume" | "challenge_archive" | "approve" | "reject" | "archive" | "pause" | "resume" | "run" | "seen";

export function decodeAutomationAction(raw: unknown): T_AutomationAction | Refusal {
  return raw === "list" || raw === "show" || raw === "stage" || raw === "challenge" || raw === "challenge_reject" || raw === "challenge_resume" || raw === "challenge_archive" || raw === "approve" || raw === "reject" || raw === "archive" || raw === "pause" || raw === "resume" || raw === "run" || raw === "seen" ? raw : new Refusal("", "list | show | stage | challenge | challenge_reject | challenge_resume | challenge_archive | approve | reject | archive | pause | resume | run | seen", raw);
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

export type T_AutomationPlan = { readonly title: T_Detail; readonly account: T_Id; readonly machine: T_Id; readonly project: T_Id; readonly text: T_PromptText; readonly every_ms: T_Count; readonly window_ms: T_Count; readonly cron?: T_Detail; readonly timezone?: T_Detail };

export function decodeAutomationPlan(raw: unknown): T_AutomationPlan | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["title", "account", "machine", "project", "text", "every_ms", "window_ms", "cron", "timezone"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "title")) return new Refusal("title", "required");
  const v_title = decodeDetail(raw["title"]);
  if (v_title instanceof Refusal) return v_title.at("title");
  if (!Object.hasOwn(raw, "account")) return new Refusal("account", "required");
  const v_account = decodeId(raw["account"]);
  if (v_account instanceof Refusal) return v_account.at("account");
  if (!Object.hasOwn(raw, "machine")) return new Refusal("machine", "required");
  const v_machine = decodeId(raw["machine"]);
  if (v_machine instanceof Refusal) return v_machine.at("machine");
  if (!Object.hasOwn(raw, "project")) return new Refusal("project", "required");
  const v_project = decodeId(raw["project"]);
  if (v_project instanceof Refusal) return v_project.at("project");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodePromptText(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  if (!Object.hasOwn(raw, "every_ms")) return new Refusal("every_ms", "required");
  const v_every_ms = decodeCount(raw["every_ms"]);
  if (v_every_ms instanceof Refusal) return v_every_ms.at("every_ms");
  if (!Object.hasOwn(raw, "window_ms")) return new Refusal("window_ms", "required");
  const v_window_ms = decodeCount(raw["window_ms"]);
  if (v_window_ms instanceof Refusal) return v_window_ms.at("window_ms");
  const v_cron = Object.hasOwn(raw, "cron") ? decodeDetail(raw["cron"]) : undefined;
  if (v_cron instanceof Refusal) return v_cron.at("cron");
  const v_timezone = Object.hasOwn(raw, "timezone") ? decodeDetail(raw["timezone"]) : undefined;
  if (v_timezone instanceof Refusal) return v_timezone.at("timezone");
  return { title: v_title, account: v_account, machine: v_machine, project: v_project, text: v_text, every_ms: v_every_ms, window_ms: v_window_ms, ...(v_cron === undefined ? {} : { cron: v_cron }), ...(v_timezone === undefined ? {} : { timezone: v_timezone }) };
}

export type T_AutomationCommand = { readonly action: T_AutomationAction; readonly id?: T_Id; readonly operation?: T_Id; readonly expected?: T_Count; readonly plan?: T_AutomationPlan; readonly run?: T_Id; readonly token?: T_Id; readonly before?: T_Count };

export function decodeAutomationCommand(raw: unknown): T_AutomationCommand | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["action", "id", "operation", "expected", "plan", "run", "token", "before"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "action")) return new Refusal("action", "required");
  const v_action = decodeAutomationAction(raw["action"]);
  if (v_action instanceof Refusal) return v_action.at("action");
  const v_id = Object.hasOwn(raw, "id") ? decodeId(raw["id"]) : undefined;
  if (v_id instanceof Refusal) return v_id.at("id");
  const v_operation = Object.hasOwn(raw, "operation") ? decodeId(raw["operation"]) : undefined;
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  const v_expected = Object.hasOwn(raw, "expected") ? decodeCount(raw["expected"]) : undefined;
  if (v_expected instanceof Refusal) return v_expected.at("expected");
  const v_plan = Object.hasOwn(raw, "plan") ? decodeAutomationPlan(raw["plan"]) : undefined;
  if (v_plan instanceof Refusal) return v_plan.at("plan");
  const v_run = Object.hasOwn(raw, "run") ? decodeId(raw["run"]) : undefined;
  if (v_run instanceof Refusal) return v_run.at("run");
  const v_token = Object.hasOwn(raw, "token") ? decodeId(raw["token"]) : undefined;
  if (v_token instanceof Refusal) return v_token.at("token");
  const v_before = Object.hasOwn(raw, "before") ? decodeCount(raw["before"]) : undefined;
  if (v_before instanceof Refusal) return v_before.at("before");
  return { action: v_action, ...(v_id === undefined ? {} : { id: v_id }), ...(v_operation === undefined ? {} : { operation: v_operation }), ...(v_expected === undefined ? {} : { expected: v_expected }), ...(v_plan === undefined ? {} : { plan: v_plan }), ...(v_run === undefined ? {} : { run: v_run }), ...(v_token === undefined ? {} : { token: v_token }), ...(v_before === undefined ? {} : { before: v_before }) };
}

export type T_AutomationInfo = { readonly proposal?: T_Count; readonly id: T_Id; readonly title: T_Detail; readonly revision: T_Count; readonly state: T_Id; readonly due?: T_Count };

export function decodeAutomationInfo(raw: unknown): T_AutomationInfo | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["proposal", "id", "title", "revision", "state", "due"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_proposal = Object.hasOwn(raw, "proposal") ? decodeCount(raw["proposal"]) : undefined;
  if (v_proposal instanceof Refusal) return v_proposal.at("proposal");
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "title")) return new Refusal("title", "required");
  const v_title = decodeDetail(raw["title"]);
  if (v_title instanceof Refusal) return v_title.at("title");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeId(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  const v_due = Object.hasOwn(raw, "due") ? decodeCount(raw["due"]) : undefined;
  if (v_due instanceof Refusal) return v_due.at("due");
  return { ...(v_proposal === undefined ? {} : { proposal: v_proposal }), id: v_id, title: v_title, revision: v_revision, state: v_state, ...(v_due === undefined ? {} : { due: v_due }) };
}

export type T_AutomationRows = readonly T_AutomationInfo[];

export function decodeAutomationRows(raw: unknown): T_AutomationRows | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 64) return new Refusal("", "length <= 64", raw.length);
  const values = new Array<T_AutomationInfo>();
  for (const item of raw) {
    const value = decodeAutomationInfo(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_AutomationRun = { readonly session: T_Id; readonly title: T_Detail; readonly revision: T_Count; readonly created: T_Count; readonly due?: T_Count; readonly state: T_Id; readonly seen?: T_Count; readonly position: T_Count; readonly error?: T_Id };

export function decodeAutomationRun(raw: unknown): T_AutomationRun | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "title", "revision", "created", "due", "state", "seen", "position", "error"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "title")) return new Refusal("title", "required");
  const v_title = decodeDetail(raw["title"]);
  if (v_title instanceof Refusal) return v_title.at("title");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  if (!Object.hasOwn(raw, "created")) return new Refusal("created", "required");
  const v_created = decodeCount(raw["created"]);
  if (v_created instanceof Refusal) return v_created.at("created");
  const v_due = Object.hasOwn(raw, "due") ? decodeCount(raw["due"]) : undefined;
  if (v_due instanceof Refusal) return v_due.at("due");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeId(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  const v_seen = Object.hasOwn(raw, "seen") ? decodeCount(raw["seen"]) : undefined;
  if (v_seen instanceof Refusal) return v_seen.at("seen");
  if (!Object.hasOwn(raw, "position")) return new Refusal("position", "required");
  const v_position = decodeCount(raw["position"]);
  if (v_position instanceof Refusal) return v_position.at("position");
  const v_error = Object.hasOwn(raw, "error") ? decodeId(raw["error"]) : undefined;
  if (v_error instanceof Refusal) return v_error.at("error");
  return { session: v_session, title: v_title, revision: v_revision, created: v_created, ...(v_due === undefined ? {} : { due: v_due }), state: v_state, ...(v_seen === undefined ? {} : { seen: v_seen }), position: v_position, ...(v_error === undefined ? {} : { error: v_error }) };
}

export type T_AutomationRuns = readonly T_AutomationRun[];

export function decodeAutomationRuns(raw: unknown): T_AutomationRuns | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 32) return new Refusal("", "length <= 32", raw.length);
  const values = new Array<T_AutomationRun>();
  for (const item of raw) {
    const value = decodeAutomationRun(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_AutomationResult = { readonly proposed_plan?: T_AutomationPlan; readonly proposed_digest?: T_UploadDigest; readonly rows: T_AutomationRows; readonly runs: T_AutomationRuns; readonly plan?: T_AutomationPlan; readonly token?: T_Id; readonly digest?: T_UploadDigest; readonly fresh: T_CallFlag };

export function decodeAutomationResult(raw: unknown): T_AutomationResult | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["proposed_plan", "proposed_digest", "rows", "runs", "plan", "token", "digest", "fresh"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_proposed_plan = Object.hasOwn(raw, "proposed_plan") ? decodeAutomationPlan(raw["proposed_plan"]) : undefined;
  if (v_proposed_plan instanceof Refusal) return v_proposed_plan.at("proposed_plan");
  const v_proposed_digest = Object.hasOwn(raw, "proposed_digest") ? decodeUploadDigest(raw["proposed_digest"]) : undefined;
  if (v_proposed_digest instanceof Refusal) return v_proposed_digest.at("proposed_digest");
  if (!Object.hasOwn(raw, "rows")) return new Refusal("rows", "required");
  const v_rows = decodeAutomationRows(raw["rows"]);
  if (v_rows instanceof Refusal) return v_rows.at("rows");
  if (!Object.hasOwn(raw, "runs")) return new Refusal("runs", "required");
  const v_runs = decodeAutomationRuns(raw["runs"]);
  if (v_runs instanceof Refusal) return v_runs.at("runs");
  const v_plan = Object.hasOwn(raw, "plan") ? decodeAutomationPlan(raw["plan"]) : undefined;
  if (v_plan instanceof Refusal) return v_plan.at("plan");
  const v_token = Object.hasOwn(raw, "token") ? decodeId(raw["token"]) : undefined;
  if (v_token instanceof Refusal) return v_token.at("token");
  const v_digest = Object.hasOwn(raw, "digest") ? decodeUploadDigest(raw["digest"]) : undefined;
  if (v_digest instanceof Refusal) return v_digest.at("digest");
  if (!Object.hasOwn(raw, "fresh")) return new Refusal("fresh", "required");
  const v_fresh = decodeCallFlag(raw["fresh"]);
  if (v_fresh instanceof Refusal) return v_fresh.at("fresh");
  return { ...(v_proposed_plan === undefined ? {} : { proposed_plan: v_proposed_plan }), ...(v_proposed_digest === undefined ? {} : { proposed_digest: v_proposed_digest }), rows: v_rows, runs: v_runs, ...(v_plan === undefined ? {} : { plan: v_plan }), ...(v_token === undefined ? {} : { token: v_token }), ...(v_digest === undefined ? {} : { digest: v_digest }), fresh: v_fresh };
}

export type T_Broken = "interrupted" | "failed_start";

export function decodeBroken(raw: unknown): T_Broken | Refusal {
  return raw === "interrupted" || raw === "failed_start" ? raw : new Refusal("", "interrupted | failed_start", raw);
}

export type T_CallPurpose = "task" | "review";

export function decodeCallPurpose(raw: unknown): T_CallPurpose | Refusal {
  return raw === "task" || raw === "review" ? raw : new Refusal("", "task | review", raw);
}

export type T_CallState = "open" | "finished" | "failed" | "stopped" | "unclear" | "needs_person";

export function decodeCallState(raw: unknown): T_CallState | Refusal {
  return raw === "open" || raw === "finished" || raw === "failed" || raw === "stopped" || raw === "unclear" || raw === "needs_person" ? raw : new Refusal("", "open | finished | failed | stopped | unclear | needs_person", raw);
}

export type T_Call = { readonly call: T_Id; readonly child: T_Id; readonly purpose: T_CallPurpose; readonly state: T_CallState; readonly reason?: T_Detail; readonly approval_waiting: T_CallFlag; readonly created_ms?: T_Count; readonly ended_ms?: T_Count; readonly error?: T_Id };

export function decodeCall(raw: unknown): T_Call | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["call", "child", "purpose", "state", "reason", "approval_waiting", "created_ms", "ended_ms", "error"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "call")) return new Refusal("call", "required");
  const v_call = decodeId(raw["call"]);
  if (v_call instanceof Refusal) return v_call.at("call");
  if (!Object.hasOwn(raw, "child")) return new Refusal("child", "required");
  const v_child = decodeId(raw["child"]);
  if (v_child instanceof Refusal) return v_child.at("child");
  if (!Object.hasOwn(raw, "purpose")) return new Refusal("purpose", "required");
  const v_purpose = decodeCallPurpose(raw["purpose"]);
  if (v_purpose instanceof Refusal) return v_purpose.at("purpose");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeCallState(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  const v_reason = Object.hasOwn(raw, "reason") ? decodeDetail(raw["reason"]) : undefined;
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  if (!Object.hasOwn(raw, "approval_waiting")) return new Refusal("approval_waiting", "required");
  const v_approval_waiting = decodeCallFlag(raw["approval_waiting"]);
  if (v_approval_waiting instanceof Refusal) return v_approval_waiting.at("approval_waiting");
  const v_created_ms = Object.hasOwn(raw, "created_ms") ? decodeCount(raw["created_ms"]) : undefined;
  if (v_created_ms instanceof Refusal) return v_created_ms.at("created_ms");
  const v_ended_ms = Object.hasOwn(raw, "ended_ms") ? decodeCount(raw["ended_ms"]) : undefined;
  if (v_ended_ms instanceof Refusal) return v_ended_ms.at("ended_ms");
  const v_error = Object.hasOwn(raw, "error") ? decodeId(raw["error"]) : undefined;
  if (v_error instanceof Refusal) return v_error.at("error");
  return { call: v_call, child: v_child, purpose: v_purpose, state: v_state, ...(v_reason === undefined ? {} : { reason: v_reason }), approval_waiting: v_approval_waiting, ...(v_created_ms === undefined ? {} : { created_ms: v_created_ms }), ...(v_ended_ms === undefined ? {} : { ended_ms: v_ended_ms }), ...(v_error === undefined ? {} : { error: v_error }) };
}

export type T_CallCancel = { readonly call: T_Id };

export function decodeCallCancel(raw: unknown): T_CallCancel | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["call"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "call")) return new Refusal("call", "required");
  const v_call = decodeId(raw["call"]);
  if (v_call instanceof Refusal) return v_call.at("call");
  return { call: v_call };
}

export type T_CallContinue = { readonly call: T_Id; readonly text: T_Body };

export function decodeCallContinue(raw: unknown): T_CallContinue | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["call", "text"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "call")) return new Refusal("call", "required");
  const v_call = decodeId(raw["call"]);
  if (v_call instanceof Refusal) return v_call.at("call");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodeBody(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  return { call: v_call, text: v_text };
}

export type T_CallDomain = "calls";

export function decodeCallDomain(raw: unknown): T_CallDomain | Refusal {
  return raw === "calls" ? raw : refusal;
}

export type T_CallGet = { readonly call: T_Id };

export function decodeCallGet(raw: unknown): T_CallGet | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["call"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "call")) return new Refusal("call", "required");
  const v_call = decodeId(raw["call"]);
  if (v_call instanceof Refusal) return v_call.at("call");
  return { call: v_call };
}
