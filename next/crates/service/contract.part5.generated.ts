// Generated from contract.tsp. Do not edit.
export * from "./contract.part4.generated.ts";
import { Refusal, record, refusal, type T_SessionInfo, decodeSessionInfo, type T_DraftPage, decodeDraftPage, type T_Stored, decodeStored, type T_ReplyPage, decodeReplyPage, type T_Accepted, decodeAccepted, type T_LookupResult, decodeLookupResult, type T_Listing, decodeListing, type T_RecordPage, decodeRecordPage, type T_Problem, decodeProblem, newer, type T_Request, decodeRequest, brand, type T_Count, decodeCount, type T_Id, decodeId, type T_FileName, decodeFileName, type T_CallFlag, decodeCallFlag, type T_UploadDigest, decodeUploadDigest, type T_Detail, decodeDetail, array, type T_AnswerInput, decodeAnswerInput, type T_FrameText, decodeFrameText } from "./contract.part4.generated.ts";


export type T_Response = T_SessionInfo | T_DraftPage | T_Stored | T_ReplyPage | T_Accepted | T_LookupResult | T_Listing | T_RecordPage | T_Problem;

export function decodeResponse(raw: unknown): T_Response | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "info": return decodeSessionInfo(raw);
    case "drafts": return decodeDraftPage(raw);
    case "stored": return decodeStored(raw);
    case "reply": return decodeReplyPage(raw);
    case "accepted": return decodeAccepted(raw);
    case "lookup_result": return decodeLookupResult(raw);
    case "listing": return decodeListing(raw);
    case "record": return decodeRecordPage(raw);
    case "error": return decodeProblem(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_Contract = { readonly command: T_Request; readonly state: T_Response };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["command", "state"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "command")) return new Refusal("command", "required");
  const v_command = decodeRequest(raw["command"]);
  if (v_command instanceof Refusal) return v_command.at("command");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeResponse(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  return { command: v_command, state: v_state };
}

export type T_DefaultField = "project" | "machine" | "runtime_machine" | "default_agent_id" | "provider" | "preset" | "review_directory" | "language_servers";

export function decodeDefaultField(raw: unknown): T_DefaultField | Refusal {
  return raw === "project" || raw === "machine" || raw === "runtime_machine" || raw === "default_agent_id" || raw === "provider" || raw === "preset" || raw === "review_directory" || raw === "language_servers" ? raw : new Refusal("", "project | machine | runtime_machine | default_agent_id | provider | preset | review_directory | language_servers", raw);
}

export type T_DefaultText = string & { readonly [brand]: "Service.DefaultText" };

export function isDefaultText(raw: unknown): raw is T_DefaultText {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 1024;
}
export function makeDefaultText(raw: unknown): T_DefaultText | Refusal {
  return isDefaultText(raw) ? raw : new Refusal("", "DefaultText", raw);
}

export function decodeDefaultText(raw: unknown): T_DefaultText | Refusal {
  return makeDefaultText(raw);
}

export type T_DeliveryMode = "steer" | "tool_boundary" | "next_turn";

export function decodeDeliveryMode(raw: unknown): T_DeliveryMode | Refusal {
  return raw === "steer" || raw === "tool_boundary" || raw === "next_turn" ? raw : new Refusal("", "steer | tool_boundary | next_turn", raw);
}

export type T_DeliveryPolicy = { readonly mode: T_DeliveryMode; readonly revision: T_Count };

export function decodeDeliveryPolicy(raw: unknown): T_DeliveryPolicy | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["mode", "revision"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "mode")) return new Refusal("mode", "required");
  const v_mode = decodeDeliveryMode(raw["mode"]);
  if (v_mode instanceof Refusal) return v_mode.at("mode");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  return { mode: v_mode, revision: v_revision };
}

export type T_DiffAsk = { readonly session: T_Id; readonly path: T_FileName; readonly old?: T_FileName; readonly base: T_CallFlag; readonly context: T_Count; readonly whitespace: T_CallFlag };

export function decodeDiffAsk(raw: unknown): T_DiffAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "path", "old", "base", "context", "whitespace"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "path")) return new Refusal("path", "required");
  const v_path = decodeFileName(raw["path"]);
  if (v_path instanceof Refusal) return v_path.at("path");
  const v_old = Object.hasOwn(raw, "old") ? decodeFileName(raw["old"]) : undefined;
  if (v_old instanceof Refusal) return v_old.at("old");
  if (!Object.hasOwn(raw, "base")) return new Refusal("base", "required");
  const v_base = decodeCallFlag(raw["base"]);
  if (v_base instanceof Refusal) return v_base.at("base");
  if (!Object.hasOwn(raw, "context")) return new Refusal("context", "required");
  const v_context = decodeCount(raw["context"]);
  if (v_context instanceof Refusal) return v_context.at("context");
  if (!Object.hasOwn(raw, "whitespace")) return new Refusal("whitespace", "required");
  const v_whitespace = decodeCallFlag(raw["whitespace"]);
  if (v_whitespace instanceof Refusal) return v_whitespace.at("whitespace");
  return { session: v_session, path: v_path, ...(v_old === undefined ? {} : { old: v_old }), base: v_base, context: v_context, whitespace: v_whitespace };
}

export type T_PinMeta = { readonly id: T_Id; readonly session: T_Id; readonly first: T_Count; readonly last: T_Count; readonly digest: T_UploadDigest; readonly title: T_Detail; readonly created: T_Count };

export function decodePinMeta(raw: unknown): T_PinMeta | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "session", "first", "last", "digest", "title", "created"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "first")) return new Refusal("first", "required");
  const v_first = decodeCount(raw["first"]);
  if (v_first instanceof Refusal) return v_first.at("first");
  if (!Object.hasOwn(raw, "last")) return new Refusal("last", "required");
  const v_last = decodeCount(raw["last"]);
  if (v_last instanceof Refusal) return v_last.at("last");
  if (!Object.hasOwn(raw, "digest")) return new Refusal("digest", "required");
  const v_digest = decodeUploadDigest(raw["digest"]);
  if (v_digest instanceof Refusal) return v_digest.at("digest");
  if (!Object.hasOwn(raw, "title")) return new Refusal("title", "required");
  const v_title = decodeDetail(raw["title"]);
  if (v_title instanceof Refusal) return v_title.at("title");
  if (!Object.hasOwn(raw, "created")) return new Refusal("created", "required");
  const v_created = decodeCount(raw["created"]);
  if (v_created instanceof Refusal) return v_created.at("created");
  return { id: v_id, session: v_session, first: v_first, last: v_last, digest: v_digest, title: v_title, created: v_created };
}

export type T_PinRows = readonly T_PinMeta[];

export function decodePinRows(raw: unknown): T_PinRows | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 128) return new Refusal("", "length <= 128", raw.length);
  const values = new Array<T_PinMeta>();
  for (const item of raw) {
    const value = decodePinMeta(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_DocumentList = { readonly docs: T_PinRows; readonly before?: T_Count };

export function decodeDocumentList(raw: unknown): T_DocumentList | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["docs", "before"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "docs")) return new Refusal("docs", "required");
  const v_docs = decodePinRows(raw["docs"]);
  if (v_docs instanceof Refusal) return v_docs.at("docs");
  const v_before = Object.hasOwn(raw, "before") ? decodeCount(raw["before"]) : undefined;
  if (v_before instanceof Refusal) return v_before.at("before");
  return { docs: v_docs, ...(v_before === undefined ? {} : { before: v_before }) };
}

export type T_DocumentRead = { readonly trashed: T_CallFlag; readonly before?: T_Count };

export function decodeDocumentRead(raw: unknown): T_DocumentRead | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["trashed", "before"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "trashed")) return new Refusal("trashed", "required");
  const v_trashed = decodeCallFlag(raw["trashed"]);
  if (v_trashed instanceof Refusal) return v_trashed.at("trashed");
  const v_before = Object.hasOwn(raw, "before") ? decodeCount(raw["before"]) : undefined;
  if (v_before instanceof Refusal) return v_before.at("before");
  return { trashed: v_trashed, ...(v_before === undefined ? {} : { before: v_before }) };
}

export type T_DraftGone = { readonly id: T_Id; readonly revision: T_Count };

export function decodeDraftGone(raw: unknown): T_DraftGone | Refusal {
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

export type T_DraftIds = readonly T_Id[];

export function decodeDraftIds(raw: unknown): T_DraftIds | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 100) return new Refusal("", "length <= 100", raw.length);
  const values = new Array<T_Id>();
  for (const item of raw) {
    const value = decodeId(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_DraftOrder = { readonly session: T_Id; readonly expected: T_Count; readonly order: T_DraftIds };

export function decodeDraftOrder(raw: unknown): T_DraftOrder | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "expected", "order"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "expected")) return new Refusal("expected", "required");
  const v_expected = decodeCount(raw["expected"]);
  if (v_expected instanceof Refusal) return v_expected.at("expected");
  if (!Object.hasOwn(raw, "order")) return new Refusal("order", "required");
  const v_order = decodeDraftIds(raw["order"]);
  if (v_order instanceof Refusal) return v_order.at("order");
  return { session: v_session, expected: v_expected, order: v_order };
}

export type T_DraftsGone = readonly T_DraftGone[];

export function decodeDraftsGone(raw: unknown): T_DraftsGone | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 500) return new Refusal("", "length <= 500", raw.length);
  const values = new Array<T_DraftGone>();
  for (const item of raw) {
    const value = decodeDraftGone(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_EraseTag = "erase";

export function decodeEraseTag(raw: unknown): T_EraseTag | Refusal {
  return raw === "erase" ? raw : refusal;
}

export type T_TrashItem = { readonly session: T_Id; readonly version: T_Count; readonly content: T_Count };

export function decodeTrashItem(raw: unknown): T_TrashItem | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "version", "content"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "version")) return new Refusal("version", "required");
  const v_version = decodeCount(raw["version"]);
  if (v_version instanceof Refusal) return v_version.at("version");
  if (!Object.hasOwn(raw, "content")) return new Refusal("content", "required");
  const v_content = decodeCount(raw["content"]);
  if (v_content instanceof Refusal) return v_content.at("content");
  return { session: v_session, version: v_version, content: v_content };
}

export type T_TrashItems = readonly T_TrashItem[];

export function decodeTrashItems(raw: unknown): T_TrashItems | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 1000) return new Refusal("", "length <= 1000", raw.length);
  const values = new Array<T_TrashItem>();
  for (const item of raw) {
    const value = decodeTrashItem(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_TrashDraft = { readonly id: T_Id; readonly revision: T_Count; readonly trashed_ms: T_Count };

export function decodeTrashDraft(raw: unknown): T_TrashDraft | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "revision", "trashed_ms"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  if (!Object.hasOwn(raw, "trashed_ms")) return new Refusal("trashed_ms", "required");
  const v_trashed_ms = decodeCount(raw["trashed_ms"]);
  if (v_trashed_ms instanceof Refusal) return v_trashed_ms.at("trashed_ms");
  return { id: v_id, revision: v_revision, trashed_ms: v_trashed_ms };
}

export type T_TrashDrafts = readonly T_TrashDraft[];

export function decodeTrashDrafts(raw: unknown): T_TrashDrafts | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 500) return new Refusal("", "length <= 500", raw.length);
  const values = new Array<T_TrashDraft>();
  for (const item of raw) {
    const value = decodeTrashDraft(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Erase = { readonly tag: T_EraseTag; readonly operation: T_Id; readonly sessions: T_TrashItems; readonly drafts?: T_TrashDrafts };

export function decodeErase(raw: unknown): T_Erase | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "sessions", "drafts"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeEraseTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "sessions")) return new Refusal("sessions", "required");
  const v_sessions = decodeTrashItems(raw["sessions"]);
  if (v_sessions instanceof Refusal) return v_sessions.at("sessions");
  const v_drafts = Object.hasOwn(raw, "drafts") ? decodeTrashDrafts(raw["drafts"]) : undefined;
  if (v_drafts instanceof Refusal) return v_drafts.at("drafts");
  return { tag: v_tag, operation: v_operation, sessions: v_sessions, ...(v_drafts === undefined ? {} : { drafts: v_drafts }) };
}

export type T_ErasedTag = "erased";

export function decodeErasedTag(raw: unknown): T_ErasedTag | Refusal {
  return raw === "erased" ? raw : refusal;
}

export type T_Erased = { readonly tag: T_ErasedTag; readonly operation: T_Id };

export function decodeErased(raw: unknown): T_Erased | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeErasedTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  return { tag: v_tag, operation: v_operation };
}

export type T_Event = { readonly position: T_Count; readonly prompt?: T_Id; readonly answer?: T_AnswerInput; readonly frame: T_FrameText };

export function decodeEvent(raw: unknown): T_Event | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["position", "prompt", "answer", "frame"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "position")) return new Refusal("position", "required");
  const v_position = decodeCount(raw["position"]);
  if (v_position instanceof Refusal) return v_position.at("position");
  const v_prompt = Object.hasOwn(raw, "prompt") ? decodeId(raw["prompt"]) : undefined;
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  const v_answer = Object.hasOwn(raw, "answer") ? decodeAnswerInput(raw["answer"]) : undefined;
  if (v_answer instanceof Refusal) return v_answer.at("answer");
  if (!Object.hasOwn(raw, "frame")) return new Refusal("frame", "required");
  const v_frame = decodeFrameText(raw["frame"]);
  if (v_frame instanceof Refusal) return v_frame.at("frame");
  return { position: v_position, ...(v_prompt === undefined ? {} : { prompt: v_prompt }), ...(v_answer === undefined ? {} : { answer: v_answer }), frame: v_frame };
}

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

export type T_ExplainAsk = { readonly session: T_Id; readonly reuse?: T_Id };

export function decodeExplainAsk(raw: unknown): T_ExplainAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "reuse"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_reuse = Object.hasOwn(raw, "reuse") ? decodeId(raw["reuse"]) : undefined;
  if (v_reuse instanceof Refusal) return v_reuse.at("reuse");
  return { session: v_session, ...(v_reuse === undefined ? {} : { reuse: v_reuse }) };
}

export type T_ExplainPoint = { readonly message?: T_Detail; readonly reuse?: T_Id };

export function decodeExplainPoint(raw: unknown): T_ExplainPoint | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["message", "reuse"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_message = Object.hasOwn(raw, "message") ? decodeDetail(raw["message"]) : undefined;
  if (v_message instanceof Refusal) return v_message.at("message");
  const v_reuse = Object.hasOwn(raw, "reuse") ? decodeId(raw["reuse"]) : undefined;
  if (v_reuse instanceof Refusal) return v_reuse.at("reuse");
  return { ...(v_message === undefined ? {} : { message: v_message }), ...(v_reuse === undefined ? {} : { reuse: v_reuse }) };
}

export type T_ResourceName = string & { readonly [brand]: "Service.ResourceName" };

export function isResourceName(raw: unknown): raw is T_ResourceName {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 256;
}
export function makeResourceName(raw: unknown): T_ResourceName | Refusal {
  return isResourceName(raw) ? raw : new Refusal("", "ResourceName", raw);
}

export function decodeResourceName(raw: unknown): T_ResourceName | Refusal {
  return makeResourceName(raw);
}

export type T_ResourceNumber = string & { readonly [brand]: "Service.ResourceNumber" };

export function isResourceNumber(raw: unknown): raw is T_ResourceNumber {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 24;
}
export function makeResourceNumber(raw: unknown): T_ResourceNumber | Refusal {
  return isResourceNumber(raw) ? raw : new Refusal("", "ResourceNumber", raw);
}

export function decodeResourceNumber(raw: unknown): T_ResourceNumber | Refusal {
  return makeResourceNumber(raw);
}

export type T_ResourceFilter = string & { readonly [brand]: "Service.ResourceFilter" };

export function isResourceFilter(raw: unknown): raw is T_ResourceFilter {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 64;
}
export function makeResourceFilter(raw: unknown): T_ResourceFilter | Refusal {
  return isResourceFilter(raw) ? raw : new Refusal("", "ResourceFilter", raw);
}

export function decodeResourceFilter(raw: unknown): T_ResourceFilter | Refusal {
  return makeResourceFilter(raw);
}

export type T_ResourcePage = number & { readonly [brand]: "Service.ResourcePage" };

export function isResourcePage(raw: unknown): raw is T_ResourcePage {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 1 && raw <= 1000;
}
export function makeResourcePage(raw: unknown): T_ResourcePage | Refusal {
  return isResourcePage(raw) ? raw : new Refusal("", "ResourcePage", raw);
}

export function decodeResourcePage(raw: unknown): T_ResourcePage | Refusal {
  return makeResourcePage(raw);
}

export type T_ExtensionResource = { readonly plugin: T_ResourceName; readonly version: T_ResourceName; readonly digest: T_ResourceName; readonly remote: T_ResourceName; readonly view: T_ResourceName; readonly item?: T_ResourceNumber; readonly filter?: T_ResourceFilter; readonly page: T_ResourcePage };

export function decodeExtensionResource(raw: unknown): T_ExtensionResource | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["plugin", "version", "digest", "remote", "view", "item", "filter", "page"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "plugin")) return new Refusal("plugin", "required");
  const v_plugin = decodeResourceName(raw["plugin"]);
  if (v_plugin instanceof Refusal) return v_plugin.at("plugin");
  if (!Object.hasOwn(raw, "version")) return new Refusal("version", "required");
  const v_version = decodeResourceName(raw["version"]);
  if (v_version instanceof Refusal) return v_version.at("version");
  if (!Object.hasOwn(raw, "digest")) return new Refusal("digest", "required");
  const v_digest = decodeResourceName(raw["digest"]);
  if (v_digest instanceof Refusal) return v_digest.at("digest");
  if (!Object.hasOwn(raw, "remote")) return new Refusal("remote", "required");
  const v_remote = decodeResourceName(raw["remote"]);
  if (v_remote instanceof Refusal) return v_remote.at("remote");
  if (!Object.hasOwn(raw, "view")) return new Refusal("view", "required");
  const v_view = decodeResourceName(raw["view"]);
  if (v_view instanceof Refusal) return v_view.at("view");
  const v_item = Object.hasOwn(raw, "item") ? decodeResourceNumber(raw["item"]) : undefined;
  if (v_item instanceof Refusal) return v_item.at("item");
  const v_filter = Object.hasOwn(raw, "filter") ? decodeResourceFilter(raw["filter"]) : undefined;
  if (v_filter instanceof Refusal) return v_filter.at("filter");
  if (!Object.hasOwn(raw, "page")) return new Refusal("page", "required");
  const v_page = decodeResourcePage(raw["page"]);
  if (v_page instanceof Refusal) return v_page.at("page");
  return { plugin: v_plugin, version: v_version, digest: v_digest, remote: v_remote, view: v_view, ...(v_item === undefined ? {} : { item: v_item }), ...(v_filter === undefined ? {} : { filter: v_filter }), page: v_page };
}

export type T_ExtensionAsk = { readonly session: T_Id; readonly resource?: T_ExtensionResource };

export function decodeExtensionAsk(raw: unknown): T_ExtensionAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "resource"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_resource = Object.hasOwn(raw, "resource") ? decodeExtensionResource(raw["resource"]) : undefined;
  if (v_resource instanceof Refusal) return v_resource.at("resource");
  return { session: v_session, ...(v_resource === undefined ? {} : { resource: v_resource }) };
}

export type T_FileAsk = { readonly session: T_Id; readonly path: T_FileName; readonly offset?: T_Count; readonly revision?: T_Detail };

export function decodeFileAsk(raw: unknown): T_FileAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "path", "offset", "revision"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "path")) return new Refusal("path", "required");
  const v_path = decodeFileName(raw["path"]);
  if (v_path instanceof Refusal) return v_path.at("path");
  const v_offset = Object.hasOwn(raw, "offset") ? decodeCount(raw["offset"]) : undefined;
  if (v_offset instanceof Refusal) return v_offset.at("offset");
  const v_revision = Object.hasOwn(raw, "revision") ? decodeDetail(raw["revision"]) : undefined;
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  return { session: v_session, path: v_path, ...(v_offset === undefined ? {} : { offset: v_offset }), ...(v_revision === undefined ? {} : { revision: v_revision }) };
}

export type T_FileBlob = { readonly path: T_FileName; readonly oid: T_UploadDigest };

export function decodeFileBlob(raw: unknown): T_FileBlob | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["path", "oid"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "path")) return new Refusal("path", "required");
  const v_path = decodeFileName(raw["path"]);
  if (v_path instanceof Refusal) return v_path.at("path");
  if (!Object.hasOwn(raw, "oid")) return new Refusal("oid", "required");
  const v_oid = decodeUploadDigest(raw["oid"]);
  if (v_oid instanceof Refusal) return v_oid.at("oid");
  return { path: v_path, oid: v_oid };
}

export type T_FileBlobAsk = { readonly session: T_Id; readonly path: T_FileName };

export function decodeFileBlobAsk(raw: unknown): T_FileBlobAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "path"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "path")) return new Refusal("path", "required");
  const v_path = decodeFileName(raw["path"]);
  if (v_path instanceof Refusal) return v_path.at("path");
  return { session: v_session, path: v_path };
}

export type T_FileText = string & { readonly [brand]: "Service.FileText" };

export function isFileText(raw: unknown): raw is T_FileText {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 524288;
}
export function makeFileText(raw: unknown): T_FileText | Refusal {
  return isFileText(raw) ? raw : new Refusal("", "FileText", raw);
}

export function decodeFileText(raw: unknown): T_FileText | Refusal {
  return makeFileText(raw);
}

export type T_FileDiff = { readonly text: T_FileText; readonly limited: T_CallFlag; readonly mark: T_Id };

export function decodeFileDiff(raw: unknown): T_FileDiff | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["text", "limited", "mark"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodeFileText(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  if (!Object.hasOwn(raw, "limited")) return new Refusal("limited", "required");
  const v_limited = decodeCallFlag(raw["limited"]);
  if (v_limited instanceof Refusal) return v_limited.at("limited");
  if (!Object.hasOwn(raw, "mark")) return new Refusal("mark", "required");
  const v_mark = decodeId(raw["mark"]);
  if (v_mark instanceof Refusal) return v_mark.at("mark");
  return { text: v_text, limited: v_limited, mark: v_mark };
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

export type T_FilePart = { readonly size: T_Count; readonly revision: T_Detail; readonly text: T_FileText; readonly media?: T_Detail; readonly binary?: T_CallFlag; readonly limited?: T_CallFlag; readonly next?: T_Count };

export function decodeFilePart(raw: unknown): T_FilePart | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["size", "revision", "text", "media", "binary", "limited", "next"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "size")) return new Refusal("size", "required");
  const v_size = decodeCount(raw["size"]);
  if (v_size instanceof Refusal) return v_size.at("size");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeDetail(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodeFileText(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  const v_media = Object.hasOwn(raw, "media") ? decodeDetail(raw["media"]) : undefined;
  if (v_media instanceof Refusal) return v_media.at("media");
  const v_binary = Object.hasOwn(raw, "binary") ? decodeCallFlag(raw["binary"]) : undefined;
  if (v_binary instanceof Refusal) return v_binary.at("binary");
  const v_limited = Object.hasOwn(raw, "limited") ? decodeCallFlag(raw["limited"]) : undefined;
  if (v_limited instanceof Refusal) return v_limited.at("limited");
  const v_next = Object.hasOwn(raw, "next") ? decodeCount(raw["next"]) : undefined;
  if (v_next instanceof Refusal) return v_next.at("next");
  return { size: v_size, revision: v_revision, text: v_text, ...(v_media === undefined ? {} : { media: v_media }), ...(v_binary === undefined ? {} : { binary: v_binary }), ...(v_limited === undefined ? {} : { limited: v_limited }), ...(v_next === undefined ? {} : { next: v_next }) };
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

export type T_FolderName = string & { readonly [brand]: "Service.FolderName" };

export function isFolderName(raw: unknown): raw is T_FolderName {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 320;
}
export function makeFolderName(raw: unknown): T_FolderName | Refusal {
  return isFolderName(raw) ? raw : new Refusal("", "FolderName", raw);
}

export function decodeFolderName(raw: unknown): T_FolderName | Refusal {
  return makeFolderName(raw);
}

export type T_FolderProject = string & { readonly [brand]: "Service.FolderProject" };

export function isFolderProject(raw: unknown): raw is T_FolderProject {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 255;
}
export function makeFolderProject(raw: unknown): T_FolderProject | Refusal {
  return isFolderProject(raw) ? raw : new Refusal("", "FolderProject", raw);
}

export function decodeFolderProject(raw: unknown): T_FolderProject | Refusal {
  return makeFolderProject(raw);
}

export type T_FolderSetting = { readonly field: T_DefaultField; readonly value?: T_DefaultText };

export function decodeFolderSetting(raw: unknown): T_FolderSetting | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["field", "value"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "field")) return new Refusal("field", "required");
  const v_field = decodeDefaultField(raw["field"]);
  if (v_field instanceof Refusal) return v_field.at("field");
  const v_value = Object.hasOwn(raw, "value") ? decodeDefaultText(raw["value"]) : undefined;
  if (v_value instanceof Refusal) return v_value.at("value");
  return { field: v_field, ...(v_value === undefined ? {} : { value: v_value }) };
}

export type T_FolderSettings = readonly T_FolderSetting[];

export function decodeFolderSettings(raw: unknown): T_FolderSettings | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 8) return new Refusal("", "length <= 8", raw.length);
  const values = new Array<T_FolderSetting>();
  for (const item of raw) {
    const value = decodeFolderSetting(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Folder = { readonly trashed_ms?: T_Count; readonly trash_batch?: T_Id; readonly id: T_Id; readonly name: T_FolderName; readonly parent?: T_Id; readonly project?: T_FolderProject; readonly defaults?: T_FolderSettings };

export function decodeFolder(raw: unknown): T_Folder | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["trashed_ms", "trash_batch", "id", "name", "parent", "project", "defaults"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_trashed_ms = Object.hasOwn(raw, "trashed_ms") ? decodeCount(raw["trashed_ms"]) : undefined;
  if (v_trashed_ms instanceof Refusal) return v_trashed_ms.at("trashed_ms");
  const v_trash_batch = Object.hasOwn(raw, "trash_batch") ? decodeId(raw["trash_batch"]) : undefined;
  if (v_trash_batch instanceof Refusal) return v_trash_batch.at("trash_batch");
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "name")) return new Refusal("name", "required");
  const v_name = decodeFolderName(raw["name"]);
  if (v_name instanceof Refusal) return v_name.at("name");
  const v_parent = Object.hasOwn(raw, "parent") ? decodeId(raw["parent"]) : undefined;
  if (v_parent instanceof Refusal) return v_parent.at("parent");
  const v_project = Object.hasOwn(raw, "project") ? decodeFolderProject(raw["project"]) : undefined;
  if (v_project instanceof Refusal) return v_project.at("project");
  const v_defaults = Object.hasOwn(raw, "defaults") ? decodeFolderSettings(raw["defaults"]) : undefined;
  if (v_defaults instanceof Refusal) return v_defaults.at("defaults");
  return { ...(v_trashed_ms === undefined ? {} : { trashed_ms: v_trashed_ms }), ...(v_trash_batch === undefined ? {} : { trash_batch: v_trash_batch }), id: v_id, name: v_name, ...(v_parent === undefined ? {} : { parent: v_parent }), ...(v_project === undefined ? {} : { project: v_project }), ...(v_defaults === undefined ? {} : { defaults: v_defaults }) };
}

export type T_FolderTrashTag = "folder_trash";

export function decodeFolderTrashTag(raw: unknown): T_FolderTrashTag | Refusal {
  return raw === "folder_trash" ? raw : refusal;
}

export type T_FolderTrash = { readonly tag: T_FolderTrashTag; readonly id: T_Id; readonly revision: T_Count; readonly only?: T_CallFlag };

export function decodeFolderTrash(raw: unknown): T_FolderTrash | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "id", "revision", "only"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeFolderTrashTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  const v_only = Object.hasOwn(raw, "only") ? decodeCallFlag(raw["only"]) : undefined;
  if (v_only instanceof Refusal) return v_only.at("only");
  return { tag: v_tag, id: v_id, revision: v_revision, ...(v_only === undefined ? {} : { only: v_only }) };
}

export type T_FolderRestoreTag = "folder_restore";

export function decodeFolderRestoreTag(raw: unknown): T_FolderRestoreTag | Refusal {
  return raw === "folder_restore" ? raw : refusal;
}

export type T_FolderRestore = { readonly tag: T_FolderRestoreTag; readonly id: T_Id; readonly revision: T_Count; readonly receipt?: T_Id };

export function decodeFolderRestore(raw: unknown): T_FolderRestore | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "id", "revision", "receipt"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeFolderRestoreTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  const v_receipt = Object.hasOwn(raw, "receipt") ? decodeId(raw["receipt"]) : undefined;
  if (v_receipt instanceof Refusal) return v_receipt.at("receipt");
  return { tag: v_tag, id: v_id, revision: v_revision, ...(v_receipt === undefined ? {} : { receipt: v_receipt }) };
}
