// Generated from contract.tsp. Do not edit.
export * from "./contract.part1.generated.ts";
import { Refusal, record, refusal, newer, type T_ChangeEntries, decodeChangeEntries, type T_CallFlag, decodeCallFlag, type T_Count, decodeCount, type T_Id, decodeId, array, type T_UploadDigest, decodeUploadDigest, brand, type T_FileName, decodeFileName, type T_ChangeStatus, decodeChangeStatus, type T_Detail, decodeDetail, type T_Body, decodeBody, type T_Attachments, decodeAttachments } from "./contract.part1.generated.ts";


export type T_Changes = { readonly entries: T_ChangeEntries; readonly truncated: T_CallFlag; readonly hidden: T_Count; readonly base: T_CallFlag; readonly revision: T_Id };

export function decodeChanges(raw: unknown): T_Changes | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["entries", "truncated", "hidden", "base", "revision"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "entries")) return new Refusal("entries", "required");
  const v_entries = decodeChangeEntries(raw["entries"]);
  if (v_entries instanceof Refusal) return v_entries.at("entries");
  if (!Object.hasOwn(raw, "truncated")) return new Refusal("truncated", "required");
  const v_truncated = decodeCallFlag(raw["truncated"]);
  if (v_truncated instanceof Refusal) return v_truncated.at("truncated");
  if (!Object.hasOwn(raw, "hidden")) return new Refusal("hidden", "required");
  const v_hidden = decodeCount(raw["hidden"]);
  if (v_hidden instanceof Refusal) return v_hidden.at("hidden");
  if (!Object.hasOwn(raw, "base")) return new Refusal("base", "required");
  const v_base = decodeCallFlag(raw["base"]);
  if (v_base instanceof Refusal) return v_base.at("base");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeId(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  return { entries: v_entries, truncated: v_truncated, hidden: v_hidden, base: v_base, revision: v_revision };
}

export type T_ChangesAsk = { readonly session: T_Id; readonly base: T_CallFlag };

export function decodeChangesAsk(raw: unknown): T_ChangesAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "base"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "base")) return new Refusal("base", "required");
  const v_base = decodeCallFlag(raw["base"]);
  if (v_base instanceof Refusal) return v_base.at("base");
  return { session: v_session, base: v_base };
}

export type T_ClearTag = "clear";

export function decodeClearTag(raw: unknown): T_ClearTag | Refusal {
  return raw === "clear" ? raw : refusal;
}

export type T_StoppedQueue = readonly T_Id[];

export function decodeStoppedQueue(raw: unknown): T_StoppedQueue | Refusal {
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

export type T_Clear = { readonly tag: T_ClearTag; readonly operation: T_Id; readonly session: T_Id; readonly expected: T_StoppedQueue };

export function decodeClear(raw: unknown): T_Clear | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "expected"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeClearTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "expected")) return new Refusal("expected", "required");
  const v_expected = decodeStoppedQueue(raw["expected"]);
  if (v_expected instanceof Refusal) return v_expected.at("expected");
  return { tag: v_tag, operation: v_operation, session: v_session, expected: v_expected };
}

export type T_ClearConversationTag = "clear_conversation";

export function decodeClearConversationTag(raw: unknown): T_ClearConversationTag | Refusal {
  return raw === "clear_conversation" ? raw : refusal;
}

export type T_ClearConversation = { readonly tag: T_ClearConversationTag; readonly operation: T_Id; readonly session: T_Id };

export function decodeClearConversation(raw: unknown): T_ClearConversation | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeClearConversationTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  return { tag: v_tag, operation: v_operation, session: v_session };
}

export type T_CommitAsk = { readonly session: T_Id; readonly oid: T_UploadDigest };

export function decodeCommitAsk(raw: unknown): T_CommitAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "oid"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "oid")) return new Refusal("oid", "required");
  const v_oid = decodeUploadDigest(raw["oid"]);
  if (v_oid instanceof Refusal) return v_oid.at("oid");
  return { session: v_session, oid: v_oid };
}

export type T_GitParents = readonly T_UploadDigest[];

export function decodeGitParents(raw: unknown): T_GitParents | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 64) return new Refusal("", "length <= 64", raw.length);
  const values = new Array<T_UploadDigest>();
  for (const item of raw) {
    const value = decodeUploadDigest(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_FilePath = string & { readonly [brand]: "Service.FilePath" };

export function isFilePath(raw: unknown): raw is T_FilePath {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 1024;
}
export function makeFilePath(raw: unknown): T_FilePath | Refusal {
  return isFilePath(raw) ? raw : new Refusal("", "FilePath", raw);
}

export function decodeFilePath(raw: unknown): T_FilePath | Refusal {
  return makeFilePath(raw);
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

export type T_CommitPath = { readonly path: T_FileName; readonly status: T_ChangeStatus };

export function decodeCommitPath(raw: unknown): T_CommitPath | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["path", "status"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "path")) return new Refusal("path", "required");
  const v_path = decodeFileName(raw["path"]);
  if (v_path instanceof Refusal) return v_path.at("path");
  if (!Object.hasOwn(raw, "status")) return new Refusal("status", "required");
  const v_status = decodeChangeStatus(raw["status"]);
  if (v_status instanceof Refusal) return v_status.at("status");
  return { path: v_path, status: v_status };
}

export type T_CommitPaths = readonly T_CommitPath[];

export function decodeCommitPaths(raw: unknown): T_CommitPaths | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 500) return new Refusal("", "length <= 500", raw.length);
  const values = new Array<T_CommitPath>();
  for (const item of raw) {
    const value = decodeCommitPath(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_CommitInfo = { readonly oid: T_UploadDigest; readonly parents: T_GitParents; readonly author: T_FilePath; readonly email: T_FilePath; readonly date: T_Detail; readonly message: T_PromptText; readonly files: T_CommitPaths; readonly truncated: T_CallFlag };

export function decodeCommitInfo(raw: unknown): T_CommitInfo | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["oid", "parents", "author", "email", "date", "message", "files", "truncated"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "oid")) return new Refusal("oid", "required");
  const v_oid = decodeUploadDigest(raw["oid"]);
  if (v_oid instanceof Refusal) return v_oid.at("oid");
  if (!Object.hasOwn(raw, "parents")) return new Refusal("parents", "required");
  const v_parents = decodeGitParents(raw["parents"]);
  if (v_parents instanceof Refusal) return v_parents.at("parents");
  if (!Object.hasOwn(raw, "author")) return new Refusal("author", "required");
  const v_author = decodeFilePath(raw["author"]);
  if (v_author instanceof Refusal) return v_author.at("author");
  if (!Object.hasOwn(raw, "email")) return new Refusal("email", "required");
  const v_email = decodeFilePath(raw["email"]);
  if (v_email instanceof Refusal) return v_email.at("email");
  if (!Object.hasOwn(raw, "date")) return new Refusal("date", "required");
  const v_date = decodeDetail(raw["date"]);
  if (v_date instanceof Refusal) return v_date.at("date");
  if (!Object.hasOwn(raw, "message")) return new Refusal("message", "required");
  const v_message = decodePromptText(raw["message"]);
  if (v_message instanceof Refusal) return v_message.at("message");
  if (!Object.hasOwn(raw, "files")) return new Refusal("files", "required");
  const v_files = decodeCommitPaths(raw["files"]);
  if (v_files instanceof Refusal) return v_files.at("files");
  if (!Object.hasOwn(raw, "truncated")) return new Refusal("truncated", "required");
  const v_truncated = decodeCallFlag(raw["truncated"]);
  if (v_truncated instanceof Refusal) return v_truncated.at("truncated");
  return { oid: v_oid, parents: v_parents, author: v_author, email: v_email, date: v_date, message: v_message, files: v_files, truncated: v_truncated };
}

export type T_CommitRow = { readonly oid: T_UploadDigest; readonly parents: T_GitParents; readonly author: T_FilePath; readonly date: T_Detail; readonly subject: T_Body };

export function decodeCommitRow(raw: unknown): T_CommitRow | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["oid", "parents", "author", "date", "subject"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "oid")) return new Refusal("oid", "required");
  const v_oid = decodeUploadDigest(raw["oid"]);
  if (v_oid instanceof Refusal) return v_oid.at("oid");
  if (!Object.hasOwn(raw, "parents")) return new Refusal("parents", "required");
  const v_parents = decodeGitParents(raw["parents"]);
  if (v_parents instanceof Refusal) return v_parents.at("parents");
  if (!Object.hasOwn(raw, "author")) return new Refusal("author", "required");
  const v_author = decodeFilePath(raw["author"]);
  if (v_author instanceof Refusal) return v_author.at("author");
  if (!Object.hasOwn(raw, "date")) return new Refusal("date", "required");
  const v_date = decodeDetail(raw["date"]);
  if (v_date instanceof Refusal) return v_date.at("date");
  if (!Object.hasOwn(raw, "subject")) return new Refusal("subject", "required");
  const v_subject = decodeBody(raw["subject"]);
  if (v_subject instanceof Refusal) return v_subject.at("subject");
  return { oid: v_oid, parents: v_parents, author: v_author, date: v_date, subject: v_subject };
}

export type T_CommitRows = readonly T_CommitRow[];

export function decodeCommitRows(raw: unknown): T_CommitRows | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 64) return new Refusal("", "length <= 64", raw.length);
  const values = new Array<T_CommitRow>();
  for (const item of raw) {
    const value = decodeCommitRow(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_ForkTag = "fork";

export function decodeForkTag(raw: unknown): T_ForkTag | Refusal {
  return raw === "fork" ? raw : refusal;
}

export type T_Fork = { readonly tag: T_ForkTag; readonly operation: T_Id; readonly session: T_Id; readonly source: T_Id; readonly message?: T_Detail };

export function decodeFork(raw: unknown): T_Fork | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "source", "message"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeForkTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "source")) return new Refusal("source", "required");
  const v_source = decodeId(raw["source"]);
  if (v_source instanceof Refusal) return v_source.at("source");
  const v_message = Object.hasOwn(raw, "message") ? decodeDetail(raw["message"]) : undefined;
  if (v_message instanceof Refusal) return v_message.at("message");
  return { tag: v_tag, operation: v_operation, session: v_session, source: v_source, ...(v_message === undefined ? {} : { message: v_message }) };
}

export type T_SaveDraftTag = "save_draft";

export function decodeSaveDraftTag(raw: unknown): T_SaveDraftTag | Refusal {
  return raw === "save_draft" ? raw : refusal;
}

export type T_DraftMark = { readonly id: T_Id; readonly revision: T_Count };

export function decodeDraftMark(raw: unknown): T_DraftMark | Refusal {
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

export type T_SaveDraft = { readonly tag: T_SaveDraftTag; readonly operation: T_Id; readonly session: T_Id; readonly text: T_PromptText; readonly content?: T_Attachments; readonly draft?: T_DraftMark };

export function decodeSaveDraft(raw: unknown): T_SaveDraft | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "text", "content", "draft"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeSaveDraftTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodePromptText(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  const v_content = Object.hasOwn(raw, "content") ? decodeAttachments(raw["content"]) : undefined;
  if (v_content instanceof Refusal) return v_content.at("content");
  const v_draft = Object.hasOwn(raw, "draft") ? decodeDraftMark(raw["draft"]) : undefined;
  if (v_draft instanceof Refusal) return v_draft.at("draft");
  return { tag: v_tag, operation: v_operation, session: v_session, text: v_text, ...(v_content === undefined ? {} : { content: v_content }), ...(v_draft === undefined ? {} : { draft: v_draft }) };
}

export type T_DropDraftTag = "drop_draft";

export function decodeDropDraftTag(raw: unknown): T_DropDraftTag | Refusal {
  return raw === "drop_draft" ? raw : refusal;
}

export type T_DropDraft = { readonly tag: T_DropDraftTag; readonly operation: T_Id; readonly session: T_Id; readonly draft: T_DraftMark };

export function decodeDropDraft(raw: unknown): T_DropDraft | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "draft"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeDropDraftTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "draft")) return new Refusal("draft", "required");
  const v_draft = decodeDraftMark(raw["draft"]);
  if (v_draft instanceof Refusal) return v_draft.at("draft");
  return { tag: v_tag, operation: v_operation, session: v_session, draft: v_draft };
}

export type T_DraftsTag = "drafts";

export function decodeDraftsTag(raw: unknown): T_DraftsTag | Refusal {
  return raw === "drafts" ? raw : refusal;
}

export type T_PageCursor = { readonly position: T_Count };

export function decodePageCursor(raw: unknown): T_PageCursor | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["position"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "position")) return new Refusal("position", "required");
  const v_position = decodeCount(raw["position"]);
  if (v_position instanceof Refusal) return v_position.at("position");
  return { position: v_position };
}

export type T_Drafts = { readonly tag: T_DraftsTag; readonly session: T_Id; readonly after?: T_PageCursor };

export function decodeDrafts(raw: unknown): T_Drafts | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session", "after"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeDraftsTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_after = Object.hasOwn(raw, "after") ? decodePageCursor(raw["after"]) : undefined;
  if (v_after instanceof Refusal) return v_after.at("after");
  return { tag: v_tag, session: v_session, ...(v_after === undefined ? {} : { after: v_after }) };
}

export type T_SendNowTag = "send_now";

export function decodeSendNowTag(raw: unknown): T_SendNowTag | Refusal {
  return raw === "send_now" ? raw : refusal;
}

export type T_SendNow = { readonly tag: T_SendNowTag; readonly operation: T_Id; readonly session: T_Id; readonly prompt: T_Id };

export function decodeSendNow(raw: unknown): T_SendNow | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "prompt"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeSendNowTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeId(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  return { tag: v_tag, operation: v_operation, session: v_session, prompt: v_prompt };
}

export type T_PauseTag = "pause";

export function decodePauseTag(raw: unknown): T_PauseTag | Refusal {
  return raw === "pause" ? raw : refusal;
}

export type T_Pause = { readonly tag: T_PauseTag; readonly operation: T_Id; readonly session: T_Id; readonly paused: T_CallFlag };

export function decodePause(raw: unknown): T_Pause | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "paused"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodePauseTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "paused")) return new Refusal("paused", "required");
  const v_paused = decodeCallFlag(raw["paused"]);
  if (v_paused instanceof Refusal) return v_paused.at("paused");
  return { tag: v_tag, operation: v_operation, session: v_session, paused: v_paused };
}

export type T_MuteTag = "mute";

export function decodeMuteTag(raw: unknown): T_MuteTag | Refusal {
  return raw === "mute" ? raw : refusal;
}

export type T_Mute = { readonly tag: T_MuteTag; readonly operation: T_Id; readonly session: T_Id; readonly muted: T_CallFlag };

export function decodeMute(raw: unknown): T_Mute | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "muted"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeMuteTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "muted")) return new Refusal("muted", "required");
  const v_muted = decodeCallFlag(raw["muted"]);
  if (v_muted instanceof Refusal) return v_muted.at("muted");
  return { tag: v_tag, operation: v_operation, session: v_session, muted: v_muted };
}

export type T_HibernateTag = "hibernate";

export function decodeHibernateTag(raw: unknown): T_HibernateTag | Refusal {
  return raw === "hibernate" ? raw : refusal;
}

export type T_Hibernate = { readonly tag: T_HibernateTag; readonly operation: T_Id; readonly session: T_Id };

export function decodeHibernate(raw: unknown): T_Hibernate | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeHibernateTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  return { tag: v_tag, operation: v_operation, session: v_session };
}

export type T_InfoTag = "info";

export function decodeInfoTag(raw: unknown): T_InfoTag | Refusal {
  return raw === "info" ? raw : refusal;
}

export type T_Info = { readonly tag: T_InfoTag; readonly session: T_Id };

export function decodeInfo(raw: unknown): T_Info | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeInfoTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  return { tag: v_tag, session: v_session };
}

export type T_TrashTag = "trash";

export function decodeTrashTag(raw: unknown): T_TrashTag | Refusal {
  return raw === "trash" ? raw : refusal;
}

export type T_Trash = { readonly tag: T_TrashTag; readonly operation: T_Id; readonly session: T_Id };

export function decodeTrash(raw: unknown): T_Trash | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeTrashTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  return { tag: v_tag, operation: v_operation, session: v_session };
}

export type T_RestoreTag = "restore";

export function decodeRestoreTag(raw: unknown): T_RestoreTag | Refusal {
  return raw === "restore" ? raw : refusal;
}

export type T_Restore = { readonly tag: T_RestoreTag; readonly operation: T_Id; readonly session: T_Id };

export function decodeRestore(raw: unknown): T_Restore | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeRestoreTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  return { tag: v_tag, operation: v_operation, session: v_session };
}

export type T_RenameTag = "rename";

export function decodeRenameTag(raw: unknown): T_RenameTag | Refusal {
  return raw === "rename" ? raw : refusal;
}

export type T_Title = string & { readonly [brand]: "Service.Title" };

export function isTitle(raw: unknown): raw is T_Title {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 160;
}
export function makeTitle(raw: unknown): T_Title | Refusal {
  return isTitle(raw) ? raw : new Refusal("", "Title", raw);
}

export function decodeTitle(raw: unknown): T_Title | Refusal {
  return makeTitle(raw);
}

export type T_Rename = { readonly tag: T_RenameTag; readonly operation: T_Id; readonly session: T_Id; readonly title: T_Title };

export function decodeRename(raw: unknown): T_Rename | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "title"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeRenameTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "title")) return new Refusal("title", "required");
  const v_title = decodeTitle(raw["title"]);
  if (v_title instanceof Refusal) return v_title.at("title");
  return { tag: v_tag, operation: v_operation, session: v_session, title: v_title };
}

export type T_SetOptionTag = "set_option";

export function decodeSetOptionTag(raw: unknown): T_SetOptionTag | Refusal {
  return raw === "set_option" ? raw : refusal;
}

export type T_OptionValue = null | boolean | number | string | readonly T_OptionValue[] | { readonly [key: string]: T_OptionValue };

export function decodeOptionValue(raw: unknown): T_OptionValue | Refusal {
  let remaining = 512;
  function valid(value: unknown, depth: number): value is T_OptionValue {
    if (depth > 32 || --remaining < 0) return false;
    if (value === null || typeof value === "boolean") return true;
    if (typeof value === "number") return Math.abs(value) <= Number.MAX_SAFE_INTEGER;
    if (typeof value === "string") {
      remaining -= value.length;
      return remaining >= 0 && value.isWellFormed();
    }
    if (array(value)) {
      for (const v of value) if (!valid(v, depth + 1)) return false;
      return true;
    }
    if (!record(value)) return false;
    for (const key of Object.keys(value)) {
      remaining -= key.length;
      if (!key.isWellFormed() || !valid(value[key], depth + 1)) return false;
    }
    return true;
  }
  return valid(raw, 0) && new TextEncoder().encode(JSON.stringify(raw)).length <= 512 ? raw : refusal;
}

export type T_SetOption = { readonly tag: T_SetOptionTag; readonly operation: T_Id; readonly session: T_Id; readonly option: T_Id; readonly value: T_OptionValue };

export function decodeSetOption(raw: unknown): T_SetOption | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "option", "value"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeSetOptionTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "option")) return new Refusal("option", "required");
  const v_option = decodeId(raw["option"]);
  if (v_option instanceof Refusal) return v_option.at("option");
  if (!Object.hasOwn(raw, "value")) return new Refusal("value", "required");
  const v_value = decodeOptionValue(raw["value"]);
  if (v_value instanceof Refusal) return v_value.at("value");
  return { tag: v_tag, operation: v_operation, session: v_session, option: v_option, value: v_value };
}

export type T_SteerTag = "steer";

export function decodeSteerTag(raw: unknown): T_SteerTag | Refusal {
  return raw === "steer" ? raw : refusal;
}

export type T_Steer = { readonly tag: T_SteerTag; readonly operation: T_Id; readonly session: T_Id; readonly prompt: T_Id; readonly text: T_Body };

export function decodeSteer(raw: unknown): T_Steer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "prompt", "text"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeSteerTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeId(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodeBody(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  return { tag: v_tag, operation: v_operation, session: v_session, prompt: v_prompt, text: v_text };
}

export type T_EndAnywayTag = "end_anyway";

export function decodeEndAnywayTag(raw: unknown): T_EndAnywayTag | Refusal {
  return raw === "end_anyway" ? raw : refusal;
}

export type T_EndAnyway = { readonly tag: T_EndAnywayTag; readonly operation: T_Id; readonly session: T_Id; readonly end_id: T_Id };

export function decodeEndAnyway(raw: unknown): T_EndAnyway | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "end_id"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeEndAnywayTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "end_id")) return new Refusal("end_id", "required");
  const v_end_id = decodeId(raw["end_id"]);
  if (v_end_id instanceof Refusal) return v_end_id.at("end_id");
  return { tag: v_tag, operation: v_operation, session: v_session, end_id: v_end_id };
}

export type T_EndWorkerTag = "end_worker";

export function decodeEndWorkerTag(raw: unknown): T_EndWorkerTag | Refusal {
  return raw === "end_worker" ? raw : refusal;
}

export type T_EndWorker = { readonly tag: T_EndWorkerTag; readonly operation: T_Id; readonly session: T_Id; readonly attempt_id: T_Id };

export function decodeEndWorker(raw: unknown): T_EndWorker | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "attempt_id"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeEndWorkerTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeId(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  return { tag: v_tag, operation: v_operation, session: v_session, attempt_id: v_attempt_id };
}

export type T_DismissTag = "dismiss";

export function decodeDismissTag(raw: unknown): T_DismissTag | Refusal {
  return raw === "dismiss" ? raw : refusal;
}

export type T_Dismiss = { readonly tag: T_DismissTag; readonly operation: T_Id; readonly session: T_Id; readonly input_id: T_Detail };

export function decodeDismiss(raw: unknown): T_Dismiss | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "input_id"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeDismissTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "input_id")) return new Refusal("input_id", "required");
  const v_input_id = decodeDetail(raw["input_id"]);
  if (v_input_id instanceof Refusal) return v_input_id.at("input_id");
  return { tag: v_tag, operation: v_operation, session: v_session, input_id: v_input_id };
}

export type T_ReevaluateTag = "reevaluate";

export function decodeReevaluateTag(raw: unknown): T_ReevaluateTag | Refusal {
  return raw === "reevaluate" ? raw : refusal;
}
