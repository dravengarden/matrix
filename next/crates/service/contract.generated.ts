// Generated from contract.tsp. Do not edit.
export * from "./contract.part3.generated.ts";
import { Refusal, record, refusal, newer, type T_SideState, decodeSideState, type T_Detail, decodeDetail, type T_Id, decodeId, type T_Body, decodeBody, type T_PromptText, decodePromptText, type T_Events, decodeEvents, type T_Count, decodeCount, brand, type T_UploadDigest, decodeUploadDigest, type T_CallFlag, decodeCallFlag, array } from "./contract.part3.generated.ts";


export type T_SideReply = { readonly state: T_SideState; readonly worker?: T_Detail; readonly operation?: T_Id; readonly question?: T_Body; readonly answer?: T_PromptText };

export function decodeSideReply(raw: unknown): T_SideReply | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["state", "worker", "operation", "question", "answer"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeSideState(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  const v_worker = Object.hasOwn(raw, "worker") ? decodeDetail(raw["worker"]) : undefined;
  if (v_worker instanceof Refusal) return v_worker.at("worker");
  const v_operation = Object.hasOwn(raw, "operation") ? decodeId(raw["operation"]) : undefined;
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  const v_question = Object.hasOwn(raw, "question") ? decodeBody(raw["question"]) : undefined;
  if (v_question instanceof Refusal) return v_question.at("question");
  const v_answer = Object.hasOwn(raw, "answer") ? decodePromptText(raw["answer"]) : undefined;
  if (v_answer instanceof Refusal) return v_answer.at("answer");
  return { state: v_state, ...(v_worker === undefined ? {} : { worker: v_worker }), ...(v_operation === undefined ? {} : { operation: v_operation }), ...(v_question === undefined ? {} : { question: v_question }), ...(v_answer === undefined ? {} : { answer: v_answer }) };
}

export type T_Transcript = { readonly events: T_Events; readonly first: T_Count; readonly last: T_Count };

export function decodeTranscript(raw: unknown): T_Transcript | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["events", "first", "last"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "events")) return new Refusal("events", "required");
  const v_events = decodeEvents(raw["events"]);
  if (v_events instanceof Refusal) return v_events.at("events");
  if (!Object.hasOwn(raw, "first")) return new Refusal("first", "required");
  const v_first = decodeCount(raw["first"]);
  if (v_first instanceof Refusal) return v_first.at("first");
  if (!Object.hasOwn(raw, "last")) return new Refusal("last", "required");
  const v_last = decodeCount(raw["last"]);
  if (v_last instanceof Refusal) return v_last.at("last");
  return { events: v_events, first: v_first, last: v_last };
}

export type T_TranscriptLimit = number & { readonly [brand]: "Service.TranscriptLimit" };

export function isTranscriptLimit(raw: unknown): raw is T_TranscriptLimit {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 1 && raw <= 128;
}
export function makeTranscriptLimit(raw: unknown): T_TranscriptLimit | Refusal {
  return isTranscriptLimit(raw) ? raw : new Refusal("", "TranscriptLimit", raw);
}

export function decodeTranscriptLimit(raw: unknown): T_TranscriptLimit | Refusal {
  return makeTranscriptLimit(raw);
}

export type T_TranscriptAsk = { readonly session: T_Id; readonly before?: T_Count; readonly after?: T_Count; readonly limit?: T_TranscriptLimit };

export function decodeTranscriptAsk(raw: unknown): T_TranscriptAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "before", "after", "limit"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_before = Object.hasOwn(raw, "before") ? decodeCount(raw["before"]) : undefined;
  if (v_before instanceof Refusal) return v_before.at("before");
  const v_after = Object.hasOwn(raw, "after") ? decodeCount(raw["after"]) : undefined;
  if (v_after instanceof Refusal) return v_after.at("after");
  const v_limit = Object.hasOwn(raw, "limit") ? decodeTranscriptLimit(raw["limit"]) : undefined;
  if (v_limit instanceof Refusal) return v_limit.at("limit");
  return { session: v_session, ...(v_before === undefined ? {} : { before: v_before }), ...(v_after === undefined ? {} : { after: v_after }), ...(v_limit === undefined ? {} : { limit: v_limit }) };
}

export type T_UploadReceipt = { readonly digest: T_UploadDigest; readonly bytes: T_Count; readonly media: T_Detail };

export function decodeUploadReceipt(raw: unknown): T_UploadReceipt | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["digest", "bytes", "media"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "digest")) return new Refusal("digest", "required");
  const v_digest = decodeUploadDigest(raw["digest"]);
  if (v_digest instanceof Refusal) return v_digest.at("digest");
  if (!Object.hasOwn(raw, "bytes")) return new Refusal("bytes", "required");
  const v_bytes = decodeCount(raw["bytes"]);
  if (v_bytes instanceof Refusal) return v_bytes.at("bytes");
  if (!Object.hasOwn(raw, "media")) return new Refusal("media", "required");
  const v_media = decodeDetail(raw["media"]);
  if (v_media instanceof Refusal) return v_media.at("media");
  return { digest: v_digest, bytes: v_bytes, media: v_media };
}

export type T_WorkKind = "tool" | "terminal" | "subagent";

export function decodeWorkKind(raw: unknown): T_WorkKind | Refusal {
  return raw === "tool" || raw === "terminal" || raw === "subagent" ? raw : new Refusal("", "tool | terminal | subagent", raw);
}

export type T_WorkStatus = "queued" | "starting" | "running" | "waiting_input" | "stopping";

export function decodeWorkStatus(raw: unknown): T_WorkStatus | Refusal {
  return raw === "queued" || raw === "starting" || raw === "running" || raw === "waiting_input" || raw === "stopping" ? raw : new Refusal("", "queued | starting | running | waiting_input | stopping", raw);
}

export type T_WorkRow = { readonly kind: T_WorkKind; readonly status: T_WorkStatus; readonly position: T_Count; readonly slot: T_Count; readonly title: T_Detail; readonly changed: T_Count; readonly fresh: T_CallFlag; readonly stop: T_CallFlag };

export function decodeWorkRow(raw: unknown): T_WorkRow | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["kind", "status", "position", "slot", "title", "changed", "fresh", "stop"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "kind")) return new Refusal("kind", "required");
  const v_kind = decodeWorkKind(raw["kind"]);
  if (v_kind instanceof Refusal) return v_kind.at("kind");
  if (!Object.hasOwn(raw, "status")) return new Refusal("status", "required");
  const v_status = decodeWorkStatus(raw["status"]);
  if (v_status instanceof Refusal) return v_status.at("status");
  if (!Object.hasOwn(raw, "position")) return new Refusal("position", "required");
  const v_position = decodeCount(raw["position"]);
  if (v_position instanceof Refusal) return v_position.at("position");
  if (!Object.hasOwn(raw, "slot")) return new Refusal("slot", "required");
  const v_slot = decodeCount(raw["slot"]);
  if (v_slot instanceof Refusal) return v_slot.at("slot");
  if (!Object.hasOwn(raw, "title")) return new Refusal("title", "required");
  const v_title = decodeDetail(raw["title"]);
  if (v_title instanceof Refusal) return v_title.at("title");
  if (!Object.hasOwn(raw, "changed")) return new Refusal("changed", "required");
  const v_changed = decodeCount(raw["changed"]);
  if (v_changed instanceof Refusal) return v_changed.at("changed");
  if (!Object.hasOwn(raw, "fresh")) return new Refusal("fresh", "required");
  const v_fresh = decodeCallFlag(raw["fresh"]);
  if (v_fresh instanceof Refusal) return v_fresh.at("fresh");
  if (!Object.hasOwn(raw, "stop")) return new Refusal("stop", "required");
  const v_stop = decodeCallFlag(raw["stop"]);
  if (v_stop instanceof Refusal) return v_stop.at("stop");
  return { kind: v_kind, status: v_status, position: v_position, slot: v_slot, title: v_title, changed: v_changed, fresh: v_fresh, stop: v_stop };
}

export type T_WorkRows = readonly T_WorkRow[];

export function decodeWorkRows(raw: unknown): T_WorkRows | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 256) return new Refusal("", "length <= 256", raw.length);
  const values = new Array<T_WorkRow>();
  for (const item of raw) {
    const value = decodeWorkRow(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_WorkList = { readonly worker: T_Detail; readonly position: T_Count; readonly background?: T_Count; readonly rows: T_WorkRows; readonly truncated: T_CallFlag };

export function decodeWorkList(raw: unknown): T_WorkList | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["worker", "position", "background", "rows", "truncated"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "worker")) return new Refusal("worker", "required");
  const v_worker = decodeDetail(raw["worker"]);
  if (v_worker instanceof Refusal) return v_worker.at("worker");
  if (!Object.hasOwn(raw, "position")) return new Refusal("position", "required");
  const v_position = decodeCount(raw["position"]);
  if (v_position instanceof Refusal) return v_position.at("position");
  const v_background = Object.hasOwn(raw, "background") ? decodeCount(raw["background"]) : undefined;
  if (v_background instanceof Refusal) return v_background.at("background");
  if (!Object.hasOwn(raw, "rows")) return new Refusal("rows", "required");
  const v_rows = decodeWorkRows(raw["rows"]);
  if (v_rows instanceof Refusal) return v_rows.at("rows");
  if (!Object.hasOwn(raw, "truncated")) return new Refusal("truncated", "required");
  const v_truncated = decodeCallFlag(raw["truncated"]);
  if (v_truncated instanceof Refusal) return v_truncated.at("truncated");
  return { worker: v_worker, position: v_position, ...(v_background === undefined ? {} : { background: v_background }), rows: v_rows, truncated: v_truncated };
}

export type T_WorkRead = { readonly session: T_Id };

export function decodeWorkRead(raw: unknown): T_WorkRead | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  return { session: v_session };
}

export type T_WorkStop = { readonly session: T_Id; readonly operation: T_Id; readonly worker: T_Detail; readonly position: T_Count; readonly slot: T_Count };

export function decodeWorkStop(raw: unknown): T_WorkStop | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "operation", "worker", "position", "slot"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "worker")) return new Refusal("worker", "required");
  const v_worker = decodeDetail(raw["worker"]);
  if (v_worker instanceof Refusal) return v_worker.at("worker");
  if (!Object.hasOwn(raw, "position")) return new Refusal("position", "required");
  const v_position = decodeCount(raw["position"]);
  if (v_position instanceof Refusal) return v_position.at("position");
  if (!Object.hasOwn(raw, "slot")) return new Refusal("slot", "required");
  const v_slot = decodeCount(raw["slot"]);
  if (v_slot instanceof Refusal) return v_slot.at("slot");
  return { session: v_session, operation: v_operation, worker: v_worker, position: v_position, slot: v_slot };
}
