// Generated from contract.tsp. Do not edit.
export * from "./contract.part3.generated.ts";
import { Refusal, array, type T_Event, decodeEvent, brand, record, refusal, newer, type T_Id, decodeId, type T_Count, decodeCount, type T_UploadDigest, decodeUploadDigest, type T_Detail, decodeDetail } from "./contract.part3.generated.ts";


export type T_Events = readonly T_Event[];

export function decodeEvents(raw: unknown): T_Events | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 128) return new Refusal("", "length <= 128", raw.length);
  const values = new Array<T_Event>();
  for (const item of raw) {
    const value = decodeEvent(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_FileName = string & { readonly [brand]: "Service.FileName" };

export function isFileName(raw: unknown): raw is T_FileName {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 1024;
}
export function makeFileName(raw: unknown): T_FileName | Refusal {
  return isFileName(raw) ? raw : new Refusal("", "FileName", raw);
}

export function decodeFileName(raw: unknown): T_FileName | Refusal {
  return makeFileName(raw);
}

export type T_FileNames = readonly T_FileName[];

export function decodeFileNames(raw: unknown): T_FileNames | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 20) return new Refusal("", "length <= 20", raw.length);
  const values = new Array<T_FileName>();
  for (const item of raw) {
    const value = decodeFileName(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_FileQuery = string & { readonly [brand]: "Service.FileQuery" };

export function isFileQuery(raw: unknown): raw is T_FileQuery {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 256;
}
export function makeFileQuery(raw: unknown): T_FileQuery | Refusal {
  return isFileQuery(raw) ? raw : new Refusal("", "FileQuery", raw);
}

export function decodeFileQuery(raw: unknown): T_FileQuery | Refusal {
  return makeFileQuery(raw);
}

export type T_Files = { readonly files: T_FileNames };

export function decodeFiles(raw: unknown): T_Files | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["files"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "files")) return new Refusal("files", "required");
  const v_files = decodeFileNames(raw["files"]);
  if (v_files instanceof Refusal) return v_files.at("files");
  return { files: v_files };
}

export type T_FilesAsk = { readonly session: T_Id; readonly query: T_FileQuery };

export function decodeFilesAsk(raw: unknown): T_FilesAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "query"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "query")) return new Refusal("query", "required");
  const v_query = decodeFileQuery(raw["query"]);
  if (v_query instanceof Refusal) return v_query.at("query");
  return { session: v_session, query: v_query };
}

export type T_Notice = { readonly session?: T_Id };

export function decodeNotice(raw: unknown): T_Notice | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_session = Object.hasOwn(raw, "session") ? decodeId(raw["session"]) : undefined;
  if (v_session instanceof Refusal) return v_session.at("session");
  return { ...(v_session === undefined ? {} : { session: v_session }) };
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
