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

export type T_Answer = T_QueueAnswer | T_MessageAnswer | T_DocumentAnswer | T_HeadingAnswer | T_ErrorAnswer;

export function decodeAnswer(raw: unknown): T_Answer | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "queue": return decodeQueueAnswer(raw);
    case "message": return decodeMessageAnswer(raw);
    case "document": return decodeDocumentAnswer(raw);
    case "heading": return decodeHeadingAnswer(raw);
    case "error": return decodeErrorAnswer(raw);
    default: return refusal;
  }
}

export type T_Block = { readonly type?: T_TextArg; readonly text?: T_TextArg };

export function decodeBlock(raw: unknown): T_Block | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["type", "text"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  const v_type = Object.hasOwn(raw, "type") ? decodeTextArg(raw["type"]) : undefined;
  if (v_type instanceof Refusal) return refusal;
  const v_text = Object.hasOwn(raw, "text") ? decodeTextArg(raw["text"]) : undefined;
  if (v_text instanceof Refusal) return refusal;
  return { ...(v_type === undefined ? {} : { type: v_type }), ...(v_text === undefined ? {} : { text: v_text }) };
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

export type T_Body = string & { readonly [brand]: "MessageViews.Body" };

export function isBody(raw: unknown): raw is T_Body {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 1048576;
}
export function makeBody(raw: unknown): T_Body | Refusal {
  return isBody(raw) ? raw : refusal;
}

export function decodeBody(raw: unknown): T_Body | Refusal {
  return makeBody(raw);
}

export type T_Command = { readonly nowMs: T_Count; readonly facts: T_Facts };

export function decodeCommand(raw: unknown): T_Command | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["nowMs", "facts"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "nowMs")) return refusal;
  const v_nowMs = decodeCount(raw["nowMs"]);
  if (v_nowMs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "facts")) return refusal;
  const v_facts = decodeFacts(raw["facts"]);
  if (v_facts instanceof Refusal) return refusal;
  return { nowMs: v_nowMs, facts: v_facts };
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

export type T_Count = number & { readonly [brand]: "MessageViews.Count" };

export function isCount(raw: unknown): raw is T_Count {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeCount(raw: unknown): T_Count | Refusal {
  return isCount(raw) ? raw : refusal;
}

export function decodeCount(raw: unknown): T_Count | Refusal {
  return makeCount(raw);
}

export type T_Document = { readonly tag: T_DocumentTag; readonly args: T_WindowArgs; readonly document: T_Draft };

export function decodeDocument(raw: unknown): T_Document | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "args", "document"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeDocumentTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "args")) return refusal;
  const v_args = decodeWindowArgs(raw["args"]);
  if (v_args instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "document")) return refusal;
  const v_document = decodeDraft(raw["document"]);
  if (v_document instanceof Refusal) return refusal;
  return { tag: v_tag, args: v_args, document: v_document };
}

export type T_DocumentAnswer = { readonly tag: T_DocumentTag; readonly value: T_Full };

export function decodeDocumentAnswer(raw: unknown): T_DocumentAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeDocumentTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeFull(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_DocumentTag = "document";

export function decodeDocumentTag(raw: unknown): T_DocumentTag | Refusal {
  return raw === "document" ? raw : refusal;
}

export type T_Draft = { readonly id: T_Label; readonly kind: T_Kind; readonly title: T_Label; readonly parent_id: T_TextArg; readonly body: T_Body; readonly attachments: T_Count; readonly revision: T_Number; readonly body_revision: T_Number; readonly metadata_revision: T_Number; readonly updated_at_ms: T_Number; readonly deleted: T_Flag; readonly trashed_at_ms?: T_Number; readonly source_session_id?: T_Label };

export function decodeDraft(raw: unknown): T_Draft | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "kind", "title", "parent_id", "body", "attachments", "revision", "body_revision", "metadata_revision", "updated_at_ms", "deleted", "trashed_at_ms", "source_session_id"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "kind")) return refusal;
  const v_kind = decodeKind(raw["kind"]);
  if (v_kind instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "title")) return refusal;
  const v_title = decodeLabel(raw["title"]);
  if (v_title instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "parent_id")) return refusal;
  const v_parent_id = decodeTextArg(raw["parent_id"]);
  if (v_parent_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "body")) return refusal;
  const v_body = decodeBody(raw["body"]);
  if (v_body instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "attachments")) return refusal;
  const v_attachments = decodeCount(raw["attachments"]);
  if (v_attachments instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "revision")) return refusal;
  const v_revision = decodeNumber(raw["revision"]);
  if (v_revision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "body_revision")) return refusal;
  const v_body_revision = decodeNumber(raw["body_revision"]);
  if (v_body_revision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "metadata_revision")) return refusal;
  const v_metadata_revision = decodeNumber(raw["metadata_revision"]);
  if (v_metadata_revision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "updated_at_ms")) return refusal;
  const v_updated_at_ms = decodeNumber(raw["updated_at_ms"]);
  if (v_updated_at_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "deleted")) return refusal;
  const v_deleted = decodeFlag(raw["deleted"]);
  if (v_deleted instanceof Refusal) return refusal;
  const v_trashed_at_ms = Object.hasOwn(raw, "trashed_at_ms") ? decodeNumber(raw["trashed_at_ms"]) : undefined;
  if (v_trashed_at_ms instanceof Refusal) return refusal;
  const v_source_session_id = Object.hasOwn(raw, "source_session_id") ? decodeLabel(raw["source_session_id"]) : undefined;
  if (v_source_session_id instanceof Refusal) return refusal;
  return { id: v_id, kind: v_kind, title: v_title, parent_id: v_parent_id, body: v_body, attachments: v_attachments, revision: v_revision, body_revision: v_body_revision, metadata_revision: v_metadata_revision, updated_at_ms: v_updated_at_ms, deleted: v_deleted, ...(v_trashed_at_ms === undefined ? {} : { trashed_at_ms: v_trashed_at_ms }), ...(v_source_session_id === undefined ? {} : { source_session_id: v_source_session_id }) };
}

export type T_ErrorAnswer = { readonly tag: T_ErrorTag; readonly error: T_Label };

export function decodeErrorAnswer(raw: unknown): T_ErrorAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "error"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeErrorTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "error")) return refusal;
  const v_error = decodeLabel(raw["error"]);
  if (v_error instanceof Refusal) return refusal;
  return { tag: v_tag, error: v_error };
}

export type T_ErrorTag = "error";

export function decodeErrorTag(raw: unknown): T_ErrorTag | Refusal {
  return raw === "error" ? raw : refusal;
}

export type T_Fact = T_Queue | T_Single | T_Document | T_Heading;

export function decodeFact(raw: unknown): T_Fact | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "queue": return decodeQueue(raw);
    case "message": return decodeSingle(raw);
    case "document": return decodeDocument(raw);
    case "heading": return decodeHeading(raw);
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

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_Full = { readonly id: T_Label; readonly kind: T_Kind; readonly title: T_Label; readonly parent_id: T_TextArg; readonly body: T_Label; readonly revision: T_Number; readonly body_revision: T_Number; readonly metadata_revision: T_Number; readonly updated_at_ms: T_Number; readonly deleted: T_Flag; readonly trashed_at_ms?: T_Number; readonly source_session_id?: T_Label; readonly attachments: T_Count; readonly range: T_Range };

export function decodeFull(raw: unknown): T_Full | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "kind", "title", "parent_id", "body", "revision", "body_revision", "metadata_revision", "updated_at_ms", "deleted", "trashed_at_ms", "source_session_id", "attachments", "range"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "kind")) return refusal;
  const v_kind = decodeKind(raw["kind"]);
  if (v_kind instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "title")) return refusal;
  const v_title = decodeLabel(raw["title"]);
  if (v_title instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "parent_id")) return refusal;
  const v_parent_id = decodeTextArg(raw["parent_id"]);
  if (v_parent_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "body")) return refusal;
  const v_body = decodeLabel(raw["body"]);
  if (v_body instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "revision")) return refusal;
  const v_revision = decodeNumber(raw["revision"]);
  if (v_revision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "body_revision")) return refusal;
  const v_body_revision = decodeNumber(raw["body_revision"]);
  if (v_body_revision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "metadata_revision")) return refusal;
  const v_metadata_revision = decodeNumber(raw["metadata_revision"]);
  if (v_metadata_revision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "updated_at_ms")) return refusal;
  const v_updated_at_ms = decodeNumber(raw["updated_at_ms"]);
  if (v_updated_at_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "deleted")) return refusal;
  const v_deleted = decodeFlag(raw["deleted"]);
  if (v_deleted instanceof Refusal) return refusal;
  const v_trashed_at_ms = Object.hasOwn(raw, "trashed_at_ms") ? decodeNumber(raw["trashed_at_ms"]) : undefined;
  if (v_trashed_at_ms instanceof Refusal) return refusal;
  const v_source_session_id = Object.hasOwn(raw, "source_session_id") ? decodeLabel(raw["source_session_id"]) : undefined;
  if (v_source_session_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "attachments")) return refusal;
  const v_attachments = decodeCount(raw["attachments"]);
  if (v_attachments instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "range")) return refusal;
  const v_range = decodeRange(raw["range"]);
  if (v_range instanceof Refusal) return refusal;
  return { id: v_id, kind: v_kind, title: v_title, parent_id: v_parent_id, body: v_body, revision: v_revision, body_revision: v_body_revision, metadata_revision: v_metadata_revision, updated_at_ms: v_updated_at_ms, deleted: v_deleted, ...(v_trashed_at_ms === undefined ? {} : { trashed_at_ms: v_trashed_at_ms }), ...(v_source_session_id === undefined ? {} : { source_session_id: v_source_session_id }), attachments: v_attachments, range: v_range };
}

export type T_Heading = { readonly tag: T_HeadingTag; readonly args: T_WindowArgs; readonly document: T_Draft };

export function decodeHeading(raw: unknown): T_Heading | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "args", "document"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeHeadingTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "args")) return refusal;
  const v_args = decodeWindowArgs(raw["args"]);
  if (v_args instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "document")) return refusal;
  const v_document = decodeDraft(raw["document"]);
  if (v_document instanceof Refusal) return refusal;
  return { tag: v_tag, args: v_args, document: v_document };
}

export type T_HeadingAnswer = { readonly tag: T_HeadingTag; readonly value: T_Summary };

export function decodeHeadingAnswer(raw: unknown): T_HeadingAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeHeadingTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeSummary(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_HeadingTag = "heading";

export function decodeHeadingTag(raw: unknown): T_HeadingTag | Refusal {
  return raw === "heading" ? raw : refusal;
}

export type T_Item = { readonly id: T_Label; readonly text: T_Label; readonly attachments: T_Count; readonly scheduled_at_ms?: T_Number; readonly range: T_Range };

export function decodeItem(raw: unknown): T_Item | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "text", "attachments", "scheduled_at_ms", "range"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "text")) return refusal;
  const v_text = decodeLabel(raw["text"]);
  if (v_text instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "attachments")) return refusal;
  const v_attachments = decodeCount(raw["attachments"]);
  if (v_attachments instanceof Refusal) return refusal;
  const v_scheduled_at_ms = Object.hasOwn(raw, "scheduled_at_ms") ? decodeNumber(raw["scheduled_at_ms"]) : undefined;
  if (v_scheduled_at_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "range")) return refusal;
  const v_range = decodeRange(raw["range"]);
  if (v_range instanceof Refusal) return refusal;
  return { id: v_id, text: v_text, attachments: v_attachments, ...(v_scheduled_at_ms === undefined ? {} : { scheduled_at_ms: v_scheduled_at_ms }), range: v_range };
}

export type T_Items = readonly T_Item[];

export function decodeItems(raw: unknown): T_Items | Refusal {
  if (!array(raw) || raw.length > 100) return refusal;
  const values = new Array<T_Item>();
  for (const item of raw) {
    const value = decodeItem(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Kind = "document" | "folder";

export function decodeKind(raw: unknown): T_Kind | Refusal {
  return raw === "document" || raw === "folder" ? raw : refusal;
}

export type T_Label = string & { readonly [brand]: "MessageViews.Label" };

export function isLabel(raw: unknown): raw is T_Label {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 65536;
}
export function makeLabel(raw: unknown): T_Label | Refusal {
  return isLabel(raw) ? raw : refusal;
}

export function decodeLabel(raw: unknown): T_Label | Refusal {
  return makeLabel(raw);
}

export type T_Message = { readonly id: T_Label; readonly text: T_Body; readonly content: T_Blocks; readonly schedule?: T_Schedule };

export function decodeMessage(raw: unknown): T_Message | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "text", "content", "schedule"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "text")) return refusal;
  const v_text = decodeBody(raw["text"]);
  if (v_text instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "content")) return refusal;
  const v_content = decodeBlocks(raw["content"]);
  if (v_content instanceof Refusal) return refusal;
  const v_schedule = Object.hasOwn(raw, "schedule") ? decodeSchedule(raw["schedule"]) : undefined;
  if (v_schedule instanceof Refusal) return refusal;
  return { id: v_id, text: v_text, content: v_content, ...(v_schedule === undefined ? {} : { schedule: v_schedule }) };
}

export type T_MessageAnswer = { readonly tag: T_MessageTag; readonly value: T_Item };

export function decodeMessageAnswer(raw: unknown): T_MessageAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeMessageTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeItem(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_MessageTag = "message";

export function decodeMessageTag(raw: unknown): T_MessageTag | Refusal {
  return raw === "message" ? raw : refusal;
}

export type T_Messages = readonly T_Message[];

export function decodeMessages(raw: unknown): T_Messages | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Message>();
  for (const item of raw) {
    const value = decodeMessage(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Next = T_Count | null;

export function decodeNext(raw: unknown): T_Next | Refusal {
  return raw === null ? null : decodeCount(raw);
}

export type T_Number = number & { readonly [brand]: "MessageViews.Number" };

export function isNumber(raw: unknown): raw is T_Number {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= -9007199254740991 && raw <= 9007199254740991;
}
export function makeNumber(raw: unknown): T_Number | Refusal {
  return isNumber(raw) ? raw : refusal;
}

export function decodeNumber(raw: unknown): T_Number | Refusal {
  return makeNumber(raw);
}

export type T_Option = T_Number | null;

export function decodeOption(raw: unknown): T_Option | Refusal {
  return raw === null ? null : decodeNumber(raw);
}

export type T_PageArgs = { readonly after?: T_TextArg; readonly limit?: T_Option; readonly chars?: T_Option };

export function decodePageArgs(raw: unknown): T_PageArgs | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["after", "limit", "chars"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  const v_after = Object.hasOwn(raw, "after") ? decodeTextArg(raw["after"]) : undefined;
  if (v_after instanceof Refusal) return refusal;
  const v_limit = Object.hasOwn(raw, "limit") ? decodeOption(raw["limit"]) : undefined;
  if (v_limit instanceof Refusal) return refusal;
  const v_chars = Object.hasOwn(raw, "chars") ? decodeOption(raw["chars"]) : undefined;
  if (v_chars instanceof Refusal) return refusal;
  return { ...(v_after === undefined ? {} : { after: v_after }), ...(v_limit === undefined ? {} : { limit: v_limit }), ...(v_chars === undefined ? {} : { chars: v_chars }) };
}

export type T_Queue = { readonly tag: T_QueueTag; readonly args: T_PageArgs; readonly messages: T_Messages };

export function decodeQueue(raw: unknown): T_Queue | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "args", "messages"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeQueueTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "args")) return refusal;
  const v_args = decodePageArgs(raw["args"]);
  if (v_args instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "messages")) return refusal;
  const v_messages = decodeMessages(raw["messages"]);
  if (v_messages instanceof Refusal) return refusal;
  return { tag: v_tag, args: v_args, messages: v_messages };
}

export type T_QueueAnswer = { readonly tag: T_QueueTag; readonly value: T_Items };

export function decodeQueueAnswer(raw: unknown): T_QueueAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeQueueTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeItems(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_QueueTag = "queue";

export function decodeQueueTag(raw: unknown): T_QueueTag | Refusal {
  return raw === "queue" ? raw : refusal;
}

export type T_Range = { readonly offset: T_Count; readonly next: T_Next; readonly total: T_Count };

export function decodeRange(raw: unknown): T_Range | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["offset", "next", "total"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "offset")) return refusal;
  const v_offset = decodeCount(raw["offset"]);
  if (v_offset instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "next")) return refusal;
  const v_next = decodeNext(raw["next"]);
  if (v_next instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "total")) return refusal;
  const v_total = decodeCount(raw["total"]);
  if (v_total instanceof Refusal) return refusal;
  return { offset: v_offset, next: v_next, total: v_total };
}

export type T_Schedule = { readonly fire_at_ms: T_Number };

export function decodeSchedule(raw: unknown): T_Schedule | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["fire_at_ms"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "fire_at_ms")) return refusal;
  const v_fire_at_ms = decodeNumber(raw["fire_at_ms"]);
  if (v_fire_at_ms instanceof Refusal) return refusal;
  return { fire_at_ms: v_fire_at_ms };
}

export type T_Single = { readonly tag: T_MessageTag; readonly args: T_WindowArgs; readonly message: T_Message };

export function decodeSingle(raw: unknown): T_Single | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "args", "message"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeMessageTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "args")) return refusal;
  const v_args = decodeWindowArgs(raw["args"]);
  if (v_args instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "message")) return refusal;
  const v_message = decodeMessage(raw["message"]);
  if (v_message instanceof Refusal) return refusal;
  return { tag: v_tag, args: v_args, message: v_message };
}

export type T_Summary = { readonly id: T_Label; readonly kind: T_Kind; readonly title: T_Label; readonly parent_id: T_TextArg; readonly revision: T_Number; readonly body_revision: T_Number; readonly metadata_revision: T_Number; readonly updated_at_ms: T_Number; readonly deleted: T_Flag; readonly trashed_at_ms?: T_Number; readonly source_session_id?: T_Label };

export function decodeSummary(raw: unknown): T_Summary | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "kind", "title", "parent_id", "revision", "body_revision", "metadata_revision", "updated_at_ms", "deleted", "trashed_at_ms", "source_session_id"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "kind")) return refusal;
  const v_kind = decodeKind(raw["kind"]);
  if (v_kind instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "title")) return refusal;
  const v_title = decodeLabel(raw["title"]);
  if (v_title instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "parent_id")) return refusal;
  const v_parent_id = decodeTextArg(raw["parent_id"]);
  if (v_parent_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "revision")) return refusal;
  const v_revision = decodeNumber(raw["revision"]);
  if (v_revision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "body_revision")) return refusal;
  const v_body_revision = decodeNumber(raw["body_revision"]);
  if (v_body_revision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "metadata_revision")) return refusal;
  const v_metadata_revision = decodeNumber(raw["metadata_revision"]);
  if (v_metadata_revision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "updated_at_ms")) return refusal;
  const v_updated_at_ms = decodeNumber(raw["updated_at_ms"]);
  if (v_updated_at_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "deleted")) return refusal;
  const v_deleted = decodeFlag(raw["deleted"]);
  if (v_deleted instanceof Refusal) return refusal;
  const v_trashed_at_ms = Object.hasOwn(raw, "trashed_at_ms") ? decodeNumber(raw["trashed_at_ms"]) : undefined;
  if (v_trashed_at_ms instanceof Refusal) return refusal;
  const v_source_session_id = Object.hasOwn(raw, "source_session_id") ? decodeLabel(raw["source_session_id"]) : undefined;
  if (v_source_session_id instanceof Refusal) return refusal;
  return { id: v_id, kind: v_kind, title: v_title, parent_id: v_parent_id, revision: v_revision, body_revision: v_body_revision, metadata_revision: v_metadata_revision, updated_at_ms: v_updated_at_ms, deleted: v_deleted, ...(v_trashed_at_ms === undefined ? {} : { trashed_at_ms: v_trashed_at_ms }), ...(v_source_session_id === undefined ? {} : { source_session_id: v_source_session_id }) };
}

export type T_TextArg = T_Label | null;

export function decodeTextArg(raw: unknown): T_TextArg | Refusal {
  return raw === null ? null : decodeLabel(raw);
}

export type T_WindowArgs = { readonly offset?: T_Option; readonly chars?: T_Option };

export function decodeWindowArgs(raw: unknown): T_WindowArgs | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["offset", "chars"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  const v_offset = Object.hasOwn(raw, "offset") ? decodeOption(raw["offset"]) : undefined;
  if (v_offset instanceof Refusal) return refusal;
  const v_chars = Object.hasOwn(raw, "chars") ? decodeOption(raw["chars"]) : undefined;
  if (v_chars instanceof Refusal) return refusal;
  return { ...(v_offset === undefined ? {} : { offset: v_offset }), ...(v_chars === undefined ? {} : { chars: v_chars }) };
}
