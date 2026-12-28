// Generated from contract.tsp. Do not edit.
export * from "./contract.part1.generated.ts";
import { Refusal, record, refusal, newer, type T_FileName, decodeFileName, type T_ChangeStatus, decodeChangeStatus, type T_Count, decodeCount, type T_Id, decodeId, array, type T_CallFlag, decodeCallFlag, brand, type T_Detail, decodeDetail, type T_UploadDigest, decodeUploadDigest, type T_Body, decodeBody, type T_AgentRef, decodeAgentRef, type T_Attachments, decodeAttachments, type T_AutoPolicy, decodeAutoPolicy } from "./contract.part1.generated.ts";


export type T_Change = { readonly path: T_FileName; readonly old?: T_FileName; readonly status: T_ChangeStatus; readonly added?: T_Count; readonly removed?: T_Count; readonly mark: T_Id };

export function decodeChange(raw: unknown): T_Change | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["path", "old", "status", "added", "removed", "mark"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "path")) return new Refusal("path", "required");
  const v_path = decodeFileName(raw["path"]);
  if (v_path instanceof Refusal) return v_path.at("path");
  const v_old = Object.hasOwn(raw, "old") ? decodeFileName(raw["old"]) : undefined;
  if (v_old instanceof Refusal) return v_old.at("old");
  if (!Object.hasOwn(raw, "status")) return new Refusal("status", "required");
  const v_status = decodeChangeStatus(raw["status"]);
  if (v_status instanceof Refusal) return v_status.at("status");
  const v_added = Object.hasOwn(raw, "added") ? decodeCount(raw["added"]) : undefined;
  if (v_added instanceof Refusal) return v_added.at("added");
  const v_removed = Object.hasOwn(raw, "removed") ? decodeCount(raw["removed"]) : undefined;
  if (v_removed instanceof Refusal) return v_removed.at("removed");
  if (!Object.hasOwn(raw, "mark")) return new Refusal("mark", "required");
  const v_mark = decodeId(raw["mark"]);
  if (v_mark instanceof Refusal) return v_mark.at("mark");
  return { path: v_path, ...(v_old === undefined ? {} : { old: v_old }), status: v_status, ...(v_added === undefined ? {} : { added: v_added }), ...(v_removed === undefined ? {} : { removed: v_removed }), mark: v_mark };
}

export type T_ChangeEntries = readonly T_Change[];

export function decodeChangeEntries(raw: unknown): T_ChangeEntries | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 500) return new Refusal("", "length <= 500", raw.length);
  const values = new Array<T_Change>();
  for (const item of raw) {
    const value = decodeChange(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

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

export type T_FrameText = string & { readonly [brand]: "Service.FrameText" };

export function isFrameText(raw: unknown): raw is T_FrameText {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 33554432;
}
export function makeFrameText(raw: unknown): T_FrameText | Refusal {
  return isFrameText(raw) ? raw : new Refusal("", "FrameText", raw);
}

export function decodeFrameText(raw: unknown): T_FrameText | Refusal {
  return makeFrameText(raw);
}

export type T_ChildEvent = { readonly position: T_Count; readonly changed: T_Count; readonly worker: T_Detail; readonly sequence: T_Count; readonly data: T_FrameText };

export function decodeChildEvent(raw: unknown): T_ChildEvent | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["position", "changed", "worker", "sequence", "data"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "position")) return new Refusal("position", "required");
  const v_position = decodeCount(raw["position"]);
  if (v_position instanceof Refusal) return v_position.at("position");
  if (!Object.hasOwn(raw, "changed")) return new Refusal("changed", "required");
  const v_changed = decodeCount(raw["changed"]);
  if (v_changed instanceof Refusal) return v_changed.at("changed");
  if (!Object.hasOwn(raw, "worker")) return new Refusal("worker", "required");
  const v_worker = decodeDetail(raw["worker"]);
  if (v_worker instanceof Refusal) return v_worker.at("worker");
  if (!Object.hasOwn(raw, "sequence")) return new Refusal("sequence", "required");
  const v_sequence = decodeCount(raw["sequence"]);
  if (v_sequence instanceof Refusal) return v_sequence.at("sequence");
  if (!Object.hasOwn(raw, "data")) return new Refusal("data", "required");
  const v_data = decodeFrameText(raw["data"]);
  if (v_data instanceof Refusal) return v_data.at("data");
  return { position: v_position, changed: v_changed, worker: v_worker, sequence: v_sequence, data: v_data };
}

export type T_ChildEvents = readonly T_ChildEvent[];

export function decodeChildEvents(raw: unknown): T_ChildEvents | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 200) return new Refusal("", "length <= 200", raw.length);
  const values = new Array<T_ChildEvent>();
  for (const item of raw) {
    const value = decodeChildEvent(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_ChildNames = readonly T_Detail[];

export function decodeChildNames(raw: unknown): T_ChildNames | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 200) return new Refusal("", "length <= 200", raw.length);
  const values = new Array<T_Detail>();
  for (const item of raw) {
    const value = decodeDetail(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_ChildLookup = { readonly session: T_Id; readonly ids: T_ChildNames };

export function decodeChildLookup(raw: unknown): T_ChildLookup | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "ids"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "ids")) return new Refusal("ids", "required");
  const v_ids = decodeChildNames(raw["ids"]);
  if (v_ids instanceof Refusal) return v_ids.at("ids");
  return { session: v_session, ids: v_ids };
}

export type T_ChildPage = { readonly events: T_ChildEvents; readonly more: T_CallFlag };

export function decodeChildPage(raw: unknown): T_ChildPage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["events", "more"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "events")) return new Refusal("events", "required");
  const v_events = decodeChildEvents(raw["events"]);
  if (v_events instanceof Refusal) return v_events.at("events");
  if (!Object.hasOwn(raw, "more")) return new Refusal("more", "required");
  const v_more = decodeCallFlag(raw["more"]);
  if (v_more instanceof Refusal) return v_more.at("more");
  return { events: v_events, more: v_more };
}

export type T_ChildRead = { readonly session: T_Id; readonly child: T_Detail; readonly before?: T_Count; readonly after?: T_Count };

export function decodeChildRead(raw: unknown): T_ChildRead | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "child", "before", "after"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "child")) return new Refusal("child", "required");
  const v_child = decodeDetail(raw["child"]);
  if (v_child instanceof Refusal) return v_child.at("child");
  const v_before = Object.hasOwn(raw, "before") ? decodeCount(raw["before"]) : undefined;
  if (v_before instanceof Refusal) return v_before.at("before");
  const v_after = Object.hasOwn(raw, "after") ? decodeCount(raw["after"]) : undefined;
  if (v_after instanceof Refusal) return v_after.at("after");
  return { session: v_session, child: v_child, ...(v_before === undefined ? {} : { before: v_before }), ...(v_after === undefined ? {} : { after: v_after }) };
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

export type T_ForkTarget = { readonly agent?: T_AgentRef; readonly before?: T_Count; readonly provider?: T_Id; readonly account?: T_Id; readonly project?: T_Id; readonly linked?: T_CallFlag; readonly inherit?: T_CallFlag; readonly model?: T_Detail; readonly effort?: T_Detail };

export function decodeForkTarget(raw: unknown): T_ForkTarget | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["agent", "before", "provider", "account", "project", "linked", "inherit", "model", "effort"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_agent = Object.hasOwn(raw, "agent") ? decodeAgentRef(raw["agent"]) : undefined;
  if (v_agent instanceof Refusal) return v_agent.at("agent");
  const v_before = Object.hasOwn(raw, "before") ? decodeCount(raw["before"]) : undefined;
  if (v_before instanceof Refusal) return v_before.at("before");
  const v_provider = Object.hasOwn(raw, "provider") ? decodeId(raw["provider"]) : undefined;
  if (v_provider instanceof Refusal) return v_provider.at("provider");
  const v_account = Object.hasOwn(raw, "account") ? decodeId(raw["account"]) : undefined;
  if (v_account instanceof Refusal) return v_account.at("account");
  const v_project = Object.hasOwn(raw, "project") ? decodeId(raw["project"]) : undefined;
  if (v_project instanceof Refusal) return v_project.at("project");
  const v_linked = Object.hasOwn(raw, "linked") ? decodeCallFlag(raw["linked"]) : undefined;
  if (v_linked instanceof Refusal) return v_linked.at("linked");
  const v_inherit = Object.hasOwn(raw, "inherit") ? decodeCallFlag(raw["inherit"]) : undefined;
  if (v_inherit instanceof Refusal) return v_inherit.at("inherit");
  const v_model = Object.hasOwn(raw, "model") ? decodeDetail(raw["model"]) : undefined;
  if (v_model instanceof Refusal) return v_model.at("model");
  const v_effort = Object.hasOwn(raw, "effort") ? decodeDetail(raw["effort"]) : undefined;
  if (v_effort instanceof Refusal) return v_effort.at("effort");
  return { ...(v_agent === undefined ? {} : { agent: v_agent }), ...(v_before === undefined ? {} : { before: v_before }), ...(v_provider === undefined ? {} : { provider: v_provider }), ...(v_account === undefined ? {} : { account: v_account }), ...(v_project === undefined ? {} : { project: v_project }), ...(v_linked === undefined ? {} : { linked: v_linked }), ...(v_inherit === undefined ? {} : { inherit: v_inherit }), ...(v_model === undefined ? {} : { model: v_model }), ...(v_effort === undefined ? {} : { effort: v_effort }) };
}

export type T_Fork = { readonly tag: T_ForkTag; readonly operation: T_Id; readonly session: T_Id; readonly source: T_Id; readonly message?: T_Detail; readonly target?: T_ForkTarget };

export function decodeFork(raw: unknown): T_Fork | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "source", "message", "target"];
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
  const v_target = Object.hasOwn(raw, "target") ? decodeForkTarget(raw["target"]) : undefined;
  if (v_target instanceof Refusal) return v_target.at("target");
  return { tag: v_tag, operation: v_operation, session: v_session, source: v_source, ...(v_message === undefined ? {} : { message: v_message }), ...(v_target === undefined ? {} : { target: v_target }) };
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

export type T_Drafts = { readonly tag: T_DraftsTag; readonly session: T_Id; readonly after?: T_PageCursor; readonly expected?: T_Count };

export function decodeDrafts(raw: unknown): T_Drafts | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session", "after", "expected"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeDraftsTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_after = Object.hasOwn(raw, "after") ? decodePageCursor(raw["after"]) : undefined;
  if (v_after instanceof Refusal) return v_after.at("after");
  const v_expected = Object.hasOwn(raw, "expected") ? decodeCount(raw["expected"]) : undefined;
  if (v_expected instanceof Refusal) return v_expected.at("expected");
  return { tag: v_tag, session: v_session, ...(v_after === undefined ? {} : { after: v_after }), ...(v_expected === undefined ? {} : { expected: v_expected }) };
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

export type T_UpdateWish = { readonly source: T_Detail; readonly target: T_Detail; readonly epoch: T_Count; readonly when_idle?: T_CallFlag };

export function decodeUpdateWish(raw: unknown): T_UpdateWish | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["source", "target", "epoch", "when_idle"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "source")) return new Refusal("source", "required");
  const v_source = decodeDetail(raw["source"]);
  if (v_source instanceof Refusal) return v_source.at("source");
  if (!Object.hasOwn(raw, "target")) return new Refusal("target", "required");
  const v_target = decodeDetail(raw["target"]);
  if (v_target instanceof Refusal) return v_target.at("target");
  if (!Object.hasOwn(raw, "epoch")) return new Refusal("epoch", "required");
  const v_epoch = decodeCount(raw["epoch"]);
  if (v_epoch instanceof Refusal) return v_epoch.at("epoch");
  const v_when_idle = Object.hasOwn(raw, "when_idle") ? decodeCallFlag(raw["when_idle"]) : undefined;
  if (v_when_idle instanceof Refusal) return v_when_idle.at("when_idle");
  return { source: v_source, target: v_target, epoch: v_epoch, ...(v_when_idle === undefined ? {} : { when_idle: v_when_idle }) };
}

export type T_Hibernate = { readonly tag: T_HibernateTag; readonly automatic?: T_AutoPolicy; readonly update?: T_UpdateWish; readonly reload?: T_CallFlag; readonly operation: T_Id; readonly session: T_Id };

export function decodeHibernate(raw: unknown): T_Hibernate | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "automatic", "update", "reload", "operation", "session"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeHibernateTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  const v_automatic = Object.hasOwn(raw, "automatic") ? decodeAutoPolicy(raw["automatic"]) : undefined;
  if (v_automatic instanceof Refusal) return v_automatic.at("automatic");
  const v_update = Object.hasOwn(raw, "update") ? decodeUpdateWish(raw["update"]) : undefined;
  if (v_update instanceof Refusal) return v_update.at("update");
  const v_reload = Object.hasOwn(raw, "reload") ? decodeCallFlag(raw["reload"]) : undefined;
  if (v_reload instanceof Refusal) return v_reload.at("reload");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  return { tag: v_tag, ...(v_automatic === undefined ? {} : { automatic: v_automatic }), ...(v_update === undefined ? {} : { update: v_update }), ...(v_reload === undefined ? {} : { reload: v_reload }), operation: v_operation, session: v_session };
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

export type T_Trash = { readonly tag: T_TrashTag; readonly operation: T_Id; readonly session: T_Id; readonly children?: T_CallFlag };

export function decodeTrash(raw: unknown): T_Trash | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "children"];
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
  const v_children = Object.hasOwn(raw, "children") ? decodeCallFlag(raw["children"]) : undefined;
  if (v_children instanceof Refusal) return v_children.at("children");
  return { tag: v_tag, operation: v_operation, session: v_session, ...(v_children === undefined ? {} : { children: v_children }) };
}

export type T_RestoreTag = "restore";

export function decodeRestoreTag(raw: unknown): T_RestoreTag | Refusal {
  return raw === "restore" ? raw : refusal;
}

export type T_Restore = { readonly tag: T_RestoreTag; readonly operation: T_Id; readonly session: T_Id; readonly version?: T_Count };

export function decodeRestore(raw: unknown): T_Restore | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "version"];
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
  const v_version = Object.hasOwn(raw, "version") ? decodeCount(raw["version"]) : undefined;
  if (v_version instanceof Refusal) return v_version.at("version");
  return { tag: v_tag, operation: v_operation, session: v_session, ...(v_version === undefined ? {} : { version: v_version }) };
}

export type T_RestoreShownTag = "restore_shown";

export function decodeRestoreShownTag(raw: unknown): T_RestoreShownTag | Refusal {
  return raw === "restore_shown" ? raw : refusal;
}
