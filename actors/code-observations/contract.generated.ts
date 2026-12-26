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

export type T_Answer = T_Summarized | T_Available | T_Unavailable;

export function decodeAnswer(raw: unknown): T_Answer | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "summary": return decodeSummarized(raw);
    case "hover": return decodeAvailable(raw);
    case "unavailable": return decodeUnavailable(raw);
    default: return refusal;
  }
}

export type T_Available = { readonly tag: T_HoverTag; readonly value: T_Report };

export function decodeAvailable(raw: unknown): T_Available | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeHoverTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeReport(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_Block = { readonly text: T_Body; readonly language: T_Language; readonly markdown: T_Flag };

export function decodeBlock(raw: unknown): T_Block | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["text", "language", "markdown"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "text")) return refusal;
  const v_text = decodeBody(raw["text"]);
  if (v_text instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "language")) return refusal;
  const v_language = decodeLanguage(raw["language"]);
  if (v_language instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "markdown")) return refusal;
  const v_markdown = decodeFlag(raw["markdown"]);
  if (v_markdown instanceof Refusal) return refusal;
  return { text: v_text, language: v_language, markdown: v_markdown };
}

export type T_Blocks = readonly T_Block[];

export function decodeBlocks(raw: unknown): T_Blocks | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Block>();
  for (const item of raw) {
    const value = decodeBlock(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Body = string & { readonly [brand]: "CodeObservations.Body" };

export function isBody(raw: unknown): raw is T_Body {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 1048576;
}
export function makeBody(raw: unknown): T_Body | Refusal {
  return isBody(raw) ? raw : refusal;
}

export function decodeBody(raw: unknown): T_Body | Refusal {
  return makeBody(raw);
}

export type T_Command = { readonly nowMs: T_Time; readonly facts: T_Facts };

export function decodeCommand(raw: unknown): T_Command | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["nowMs", "facts"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "nowMs")) return refusal;
  const v_nowMs = decodeTime(raw["nowMs"]);
  if (v_nowMs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "facts")) return refusal;
  const v_facts = decodeFacts(raw["facts"]);
  if (v_facts instanceof Refusal) return refusal;
  return { nowMs: v_nowMs, facts: v_facts };
}

export type T_Complete = "complete";

export function decodeComplete(raw: unknown): T_Complete | Refusal {
  return raw === "complete" ? raw : refusal;
}

export type T_Content = { readonly sha256: T_Status; readonly utf8Bytes: T_Scalar };

export function decodeContent(raw: unknown): T_Content | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["sha256", "utf8Bytes"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "sha256")) return refusal;
  const v_sha256 = decodeStatus(raw["sha256"]);
  if (v_sha256 instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "utf8Bytes")) return refusal;
  const v_utf8Bytes = decodeScalar(raw["utf8Bytes"]);
  if (v_utf8Bytes instanceof Refusal) return refusal;
  return { sha256: v_sha256, utf8Bytes: v_utf8Bytes };
}

export type T_Contract = { readonly command: T_Command };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["command"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "command")) return refusal;
  const v_command = decodeCommand(raw["command"]);
  if (v_command instanceof Refusal) return refusal;
  return { command: v_command };
}

export type T_Counts = { readonly error: T_Time; readonly warning: T_Time; readonly information: T_Time; readonly hint: T_Time };

export function decodeCounts(raw: unknown): T_Counts | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["error", "warning", "information", "hint"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "error")) return refusal;
  const v_error = decodeTime(raw["error"]);
  if (v_error instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "warning")) return refusal;
  const v_warning = decodeTime(raw["warning"]);
  if (v_warning instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "information")) return refusal;
  const v_information = decodeTime(raw["information"]);
  if (v_information instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "hint")) return refusal;
  const v_hint = decodeTime(raw["hint"]);
  if (v_hint instanceof Refusal) return refusal;
  return { error: v_error, warning: v_warning, information: v_information, hint: v_hint };
}

export type T_Coverage = "agent_observed_files";

export function decodeCoverage(raw: unknown): T_Coverage | Refusal {
  return raw === "agent_observed_files" ? raw : refusal;
}

export type T_Excerpt = { readonly text: T_Short; readonly language: T_MaybeLanguage; readonly markdown: T_Flag };

export function decodeExcerpt(raw: unknown): T_Excerpt | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["text", "language", "markdown"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "text")) return refusal;
  const v_text = decodeShort(raw["text"]);
  if (v_text instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "language")) return refusal;
  const v_language = decodeMaybeLanguage(raw["language"]);
  if (v_language instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "markdown")) return refusal;
  const v_markdown = decodeFlag(raw["markdown"]);
  if (v_markdown instanceof Refusal) return refusal;
  return { text: v_text, language: v_language, markdown: v_markdown };
}

export type T_Excerpts = readonly T_Excerpt[];

export function decodeExcerpts(raw: unknown): T_Excerpts | Refusal {
  if (!array(raw) || raw.length > 8) return refusal;
  const values = new Array<T_Excerpt>();
  for (const item of raw) {
    const value = decodeExcerpt(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Fact = T_Summary | T_Hover;

export function decodeFact(raw: unknown): T_Fact | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "summary": return decodeSummary(raw);
    case "hover": return decodeHover(raw);
    default: return refusal;
  }
}

export type T_Facts = readonly T_Fact[];

export function decodeFacts(raw: unknown): T_Facts | Refusal {
  if (!array(raw) || raw.length > 1) return refusal;
  const values = new Array<T_Fact>();
  for (const item of raw) {
    const value = decodeFact(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_File = { readonly path: T_Path; readonly state: T_Status; readonly sourceState?: T_Status; readonly counts?: T_Counts };

export function decodeFile(raw: unknown): T_File | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["path", "state", "sourceState", "counts"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "path")) return refusal;
  const v_path = decodePath(raw["path"]);
  if (v_path instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeStatus(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  const v_sourceState = Object.hasOwn(raw, "sourceState") ? decodeStatus(raw["sourceState"]) : undefined;
  if (v_sourceState instanceof Refusal) return refusal;
  const v_counts = Object.hasOwn(raw, "counts") ? decodeCounts(raw["counts"]) : undefined;
  if (v_counts instanceof Refusal) return refusal;
  return { path: v_path, state: v_state, ...(v_sourceState === undefined ? {} : { sourceState: v_sourceState }), ...(v_counts === undefined ? {} : { counts: v_counts }) };
}

export type T_Files = readonly T_File[];

export function decodeFiles(raw: unknown): T_Files | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_File>();
  for (const item of raw) {
    const value = decodeFile(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_Hover = { readonly tag: T_HoverTag; readonly path: T_Path; readonly bufferSnapshot: T_Snapshot; readonly contents: T_Blocks };

export function decodeHover(raw: unknown): T_Hover | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "path", "bufferSnapshot", "contents"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeHoverTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "path")) return refusal;
  const v_path = decodePath(raw["path"]);
  if (v_path instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "bufferSnapshot")) return refusal;
  const v_bufferSnapshot = decodeSnapshot(raw["bufferSnapshot"]);
  if (v_bufferSnapshot instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "contents")) return refusal;
  const v_contents = decodeBlocks(raw["contents"]);
  if (v_contents instanceof Refusal) return refusal;
  return { tag: v_tag, path: v_path, bufferSnapshot: v_bufferSnapshot, contents: v_contents };
}

export type T_HoverTag = "hover";

export function decodeHoverTag(raw: unknown): T_HoverTag | Refusal {
  return raw === "hover" ? raw : refusal;
}

export type T_Language = T_Body | null;

export function decodeLanguage(raw: unknown): T_Language | Refusal {
  return raw === null ? null : decodeBody(raw);
}

export type T_LanguageName = string & { readonly [brand]: "CodeObservations.LanguageName" };

export function isLanguageName(raw: unknown): raw is T_LanguageName {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 64;
}
export function makeLanguageName(raw: unknown): T_LanguageName | Refusal {
  return isLanguageName(raw) ? raw : refusal;
}

export function decodeLanguageName(raw: unknown): T_LanguageName | Refusal {
  return makeLanguageName(raw);
}

export type T_Level = "unobserved" | "partial" | "stale" | "document_current" | "last_observed";

export function decodeLevel(raw: unknown): T_Level | Refusal {
  return raw === "unobserved" || raw === "partial" || raw === "stale" || raw === "document_current" || raw === "last_observed" ? raw : refusal;
}

export type T_MaybeLanguage = T_LanguageName | null;

export function decodeMaybeLanguage(raw: unknown): T_MaybeLanguage | Refusal {
  return raw === null ? null : decodeLanguageName(raw);
}

export type T_Missing = { readonly path: T_Path; readonly state: T_UnavailableTag };

export function decodeMissing(raw: unknown): T_Missing | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["path", "state"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "path")) return refusal;
  const v_path = decodePath(raw["path"]);
  if (v_path instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeUnavailableTag(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  return { path: v_path, state: v_state };
}

export type T_OptionalCounts = T_Counts | null;

export function decodeOptionalCounts(raw: unknown): T_OptionalCounts | Refusal {
  return raw === null ? null : decodeCounts(raw);
}

export type T_Path = string & { readonly [brand]: "CodeObservations.Path" };

export function isPath(raw: unknown): raw is T_Path {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 4096;
}
export function makePath(raw: unknown): T_Path | Refusal {
  return isPath(raw) ? raw : refusal;
}

export function decodePath(raw: unknown): T_Path | Refusal {
  return makePath(raw);
}

export type T_Precision = "language_server";

export function decodePrecision(raw: unknown): T_Precision | Refusal {
  return raw === "language_server" ? raw : refusal;
}

export type T_Report = { readonly path: T_Path; readonly state: T_Complete; readonly precision: T_Precision; readonly bufferSnapshot: T_Snapshot; readonly contents: T_Excerpts; readonly truncated: T_Flag };

export function decodeReport(raw: unknown): T_Report | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["path", "state", "precision", "bufferSnapshot", "contents", "truncated"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "path")) return refusal;
  const v_path = decodePath(raw["path"]);
  if (v_path instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeComplete(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "precision")) return refusal;
  const v_precision = decodePrecision(raw["precision"]);
  if (v_precision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "bufferSnapshot")) return refusal;
  const v_bufferSnapshot = decodeSnapshot(raw["bufferSnapshot"]);
  if (v_bufferSnapshot instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "contents")) return refusal;
  const v_contents = decodeExcerpts(raw["contents"]);
  if (v_contents instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "truncated")) return refusal;
  const v_truncated = decodeFlag(raw["truncated"]);
  if (v_truncated instanceof Refusal) return refusal;
  return { path: v_path, state: v_state, precision: v_precision, bufferSnapshot: v_bufferSnapshot, contents: v_contents, truncated: v_truncated };
}

export type T_Rollup = { readonly coverage: T_Coverage; readonly state: T_Level; readonly tracked: T_Time; readonly observed: T_Time; readonly counts: T_OptionalCounts; readonly files: T_Files };

export function decodeRollup(raw: unknown): T_Rollup | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["coverage", "state", "tracked", "observed", "counts", "files"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "coverage")) return refusal;
  const v_coverage = decodeCoverage(raw["coverage"]);
  if (v_coverage instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeLevel(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "tracked")) return refusal;
  const v_tracked = decodeTime(raw["tracked"]);
  if (v_tracked instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "observed")) return refusal;
  const v_observed = decodeTime(raw["observed"]);
  if (v_observed instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "counts")) return refusal;
  const v_counts = decodeOptionalCounts(raw["counts"]);
  if (v_counts instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "files")) return refusal;
  const v_files = decodeFiles(raw["files"]);
  if (v_files instanceof Refusal) return refusal;
  return { coverage: v_coverage, state: v_state, tracked: v_tracked, observed: v_observed, counts: v_counts, files: v_files };
}

export type T_Scalar = number & { readonly [brand]: "CodeObservations.Scalar" };

export function isScalar(raw: unknown): raw is T_Scalar {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 4294967295;
}
export function makeScalar(raw: unknown): T_Scalar | Refusal {
  return isScalar(raw) ? raw : refusal;
}

export function decodeScalar(raw: unknown): T_Scalar | Refusal {
  return makeScalar(raw);
}

export type T_Short = string & { readonly [brand]: "CodeObservations.Short" };

export function isShort(raw: unknown): raw is T_Short {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 2000;
}
export function makeShort(raw: unknown): T_Short | Refusal {
  return isShort(raw) ? raw : refusal;
}

export function decodeShort(raw: unknown): T_Short | Refusal {
  return makeShort(raw);
}

export type T_Snapshot = { readonly instance: T_Status; readonly buffer: T_Status; readonly bufferEpoch: T_Status; readonly version: T_Versions; readonly content: T_Content };

export function decodeSnapshot(raw: unknown): T_Snapshot | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["instance", "buffer", "bufferEpoch", "version", "content"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "instance")) return refusal;
  const v_instance = decodeStatus(raw["instance"]);
  if (v_instance instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "buffer")) return refusal;
  const v_buffer = decodeStatus(raw["buffer"]);
  if (v_buffer instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "bufferEpoch")) return refusal;
  const v_bufferEpoch = decodeStatus(raw["bufferEpoch"]);
  if (v_bufferEpoch instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "version")) return refusal;
  const v_version = decodeVersions(raw["version"]);
  if (v_version instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "content")) return refusal;
  const v_content = decodeContent(raw["content"]);
  if (v_content instanceof Refusal) return refusal;
  return { instance: v_instance, buffer: v_buffer, bufferEpoch: v_bufferEpoch, version: v_version, content: v_content };
}

export type T_Status = string & { readonly [brand]: "CodeObservations.Status" };

export function isStatus(raw: unknown): raw is T_Status {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 128;
}
export function makeStatus(raw: unknown): T_Status | Refusal {
  return isStatus(raw) ? raw : refusal;
}

export function decodeStatus(raw: unknown): T_Status | Refusal {
  return makeStatus(raw);
}

export type T_Summarized = { readonly tag: T_SummaryTag; readonly value: T_Rollup };

export function decodeSummarized(raw: unknown): T_Summarized | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeSummaryTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeRollup(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_Summary = { readonly tag: T_SummaryTag; readonly files: T_Files };

export function decodeSummary(raw: unknown): T_Summary | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "files"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeSummaryTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "files")) return refusal;
  const v_files = decodeFiles(raw["files"]);
  if (v_files instanceof Refusal) return refusal;
  return { tag: v_tag, files: v_files };
}

export type T_SummaryTag = "summary";

export function decodeSummaryTag(raw: unknown): T_SummaryTag | Refusal {
  return raw === "summary" ? raw : refusal;
}

export type T_Time = number & { readonly [brand]: "CodeObservations.Time" };

export function isTime(raw: unknown): raw is T_Time {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeTime(raw: unknown): T_Time | Refusal {
  return isTime(raw) ? raw : refusal;
}

export function decodeTime(raw: unknown): T_Time | Refusal {
  return makeTime(raw);
}

export type T_Unavailable = { readonly tag: T_UnavailableTag; readonly value: T_Missing };

export function decodeUnavailable(raw: unknown): T_Unavailable | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeUnavailableTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeMissing(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_UnavailableTag = "unavailable";

export function decodeUnavailableTag(raw: unknown): T_UnavailableTag | Refusal {
  return raw === "unavailable" ? raw : refusal;
}

export type T_Version = { readonly replicaId: T_Scalar; readonly timestamp: T_Scalar };

export function decodeVersion(raw: unknown): T_Version | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["replicaId", "timestamp"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "replicaId")) return refusal;
  const v_replicaId = decodeScalar(raw["replicaId"]);
  if (v_replicaId instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "timestamp")) return refusal;
  const v_timestamp = decodeScalar(raw["timestamp"]);
  if (v_timestamp instanceof Refusal) return refusal;
  return { replicaId: v_replicaId, timestamp: v_timestamp };
}

export type T_Versions = readonly T_Version[];

export function decodeVersions(raw: unknown): T_Versions | Refusal {
  if (!array(raw) || raw.length > 64) return refusal;
  const values = new Array<T_Version>();
  for (const item of raw) {
    const value = decodeVersion(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}
