// Generated from contract.tsp. Do not edit.
export * from "./contract.part6.generated.ts";
import { Refusal, record, refusal, newer, type T_SortRowsTag, decodeSortRowsTag, type T_RowKeys, decodeRowKeys, type T_FolderTrash, decodeFolderTrash, type T_FolderRestore, decodeFolderRestore, type T_SidebarDetach, decodeSidebarDetach, type T_FolderDefaults, decodeFolderDefaults, type T_FolderCreate, decodeFolderCreate, type T_FolderRename, decodeFolderRename, type T_FolderMove, decodeFolderMove, type T_FolderSort, decodeFolderSort, type T_FolderBind, decodeFolderBind, type T_FolderFile, decodeFolderFile, type T_FolderRemove, decodeFolderRemove, type T_SortSessions, decodeSortSessions, type T_Id, decodeId, array, type T_Folder, decodeFolder, brand, type T_Count, decodeCount, type T_PlacedSessions, decodePlacedSessions, type T_Events, decodeEvents, type T_RecordPage, decodeRecordPage, type T_CallFlag, decodeCallFlag, type T_Detail, decodeDetail, type T_Forked, decodeForked, type T_PromptText, decodePromptText, type T_ForkTarget, decodeForkTarget, type T_LinkedSources, decodeLinkedSources, type T_UploadDigest, decodeUploadDigest, type T_FileName, decodeFileName, type T_CommitRows, decodeCommitRows, type T_DraftMark, decodeDraftMark, type T_PinMeta, decodePinMeta, type T_PinRows, decodePinRows } from "./contract.part6.generated.ts";


export type T_SortRows = { readonly tag: T_SortRowsTag; readonly order: T_RowKeys };

export function decodeSortRows(raw: unknown): T_SortRows | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "order"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeSortRowsTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "order")) return new Refusal("order", "required");
  const v_order = decodeRowKeys(raw["order"]);
  if (v_order instanceof Refusal) return v_order.at("order");
  return { tag: v_tag, order: v_order };
}

export type T_FolderChange = T_FolderTrash | T_FolderRestore | T_SidebarDetach | T_FolderDefaults | T_FolderCreate | T_FolderRename | T_FolderMove | T_FolderSort | T_FolderBind | T_FolderFile | T_FolderRemove | T_SortSessions | T_SortRows;

export function decodeFolderChange(raw: unknown): T_FolderChange | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "folder_trash": return decodeFolderTrash(raw);
    case "folder_restore": return decodeFolderRestore(raw);
    case "sidebar_detach": return decodeSidebarDetach(raw);
    case "defaults": return decodeFolderDefaults(raw);
    case "create": return decodeFolderCreate(raw);
    case "rename": return decodeFolderRename(raw);
    case "move": return decodeFolderMove(raw);
    case "sort": return decodeFolderSort(raw);
    case "bind": return decodeFolderBind(raw);
    case "file": return decodeFolderFile(raw);
    case "remove": return decodeFolderRemove(raw);
    case "sort_sessions": return decodeSortSessions(raw);
    case "sort_rows": return decodeSortRows(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_FolderAsk = { readonly operation: T_Id; readonly change: T_FolderChange };

export function decodeFolderAsk(raw: unknown): T_FolderAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["operation", "change"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "change")) return new Refusal("change", "required");
  const v_change = decodeFolderChange(raw["change"]);
  if (v_change instanceof Refusal) return v_change.at("change");
  return { operation: v_operation, change: v_change };
}

export type T_FolderList = readonly T_Folder[];

export function decodeFolderList(raw: unknown): T_FolderList | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 256) return new Refusal("", "length <= 256", raw.length);
  const values = new Array<T_Folder>();
  for (const item of raw) {
    const value = decodeFolder(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_FolderPlace = { readonly session: T_Id; readonly folder?: T_Id };

export function decodeFolderPlace(raw: unknown): T_FolderPlace | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "folder"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_folder = Object.hasOwn(raw, "folder") ? decodeId(raw["folder"]) : undefined;
  if (v_folder instanceof Refusal) return v_folder.at("folder");
  return { session: v_session, ...(v_folder === undefined ? {} : { folder: v_folder }) };
}

export type T_FolderPlaces = readonly T_FolderPlace[];

export function decodeFolderPlaces(raw: unknown): T_FolderPlaces | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 4096) return new Refusal("", "length <= 4096", raw.length);
  const values = new Array<T_FolderPlace>();
  for (const item of raw) {
    const value = decodeFolderPlace(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_LibraryDraftId = string & { readonly [brand]: "Service.LibraryDraftId" };

export function isLibraryDraftId(raw: unknown): raw is T_LibraryDraftId {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 128 && "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-".includes(c));
}
export function makeLibraryDraftId(raw: unknown): T_LibraryDraftId | Refusal {
  return isLibraryDraftId(raw) ? raw : new Refusal("", "LibraryDraftId", raw);
}

export function decodeLibraryDraftId(raw: unknown): T_LibraryDraftId | Refusal {
  return makeLibraryDraftId(raw);
}

export type T_LiftedDraft = { readonly id: T_LibraryDraftId; readonly revision: T_Count; readonly metadata_revision: T_Count };

export function decodeLiftedDraft(raw: unknown): T_LiftedDraft | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "revision", "metadata_revision"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeLibraryDraftId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  if (!Object.hasOwn(raw, "metadata_revision")) return new Refusal("metadata_revision", "required");
  const v_metadata_revision = decodeCount(raw["metadata_revision"]);
  if (v_metadata_revision instanceof Refusal) return v_metadata_revision.at("metadata_revision");
  return { id: v_id, revision: v_revision, metadata_revision: v_metadata_revision };
}

export type T_LiftedDrafts = readonly T_LiftedDraft[];

export function decodeLiftedDrafts(raw: unknown): T_LiftedDrafts | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 4096) return new Refusal("", "length <= 4096", raw.length);
  const values = new Array<T_LiftedDraft>();
  for (const item of raw) {
    const value = decodeLiftedDraft(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Folders = { readonly lifted_drafts?: T_LiftedDrafts; readonly detached?: T_PlacedSessions; readonly revision: T_Count; readonly folders: T_FolderList; readonly places: T_FolderPlaces; readonly sessions: T_RowKeys; readonly rows: T_RowKeys };

export function decodeFolders(raw: unknown): T_Folders | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["lifted_drafts", "detached", "revision", "folders", "places", "sessions", "rows"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_lifted_drafts = Object.hasOwn(raw, "lifted_drafts") ? decodeLiftedDrafts(raw["lifted_drafts"]) : undefined;
  if (v_lifted_drafts instanceof Refusal) return v_lifted_drafts.at("lifted_drafts");
  const v_detached = Object.hasOwn(raw, "detached") ? decodePlacedSessions(raw["detached"]) : undefined;
  if (v_detached instanceof Refusal) return v_detached.at("detached");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  if (!Object.hasOwn(raw, "folders")) return new Refusal("folders", "required");
  const v_folders = decodeFolderList(raw["folders"]);
  if (v_folders instanceof Refusal) return v_folders.at("folders");
  if (!Object.hasOwn(raw, "places")) return new Refusal("places", "required");
  const v_places = decodeFolderPlaces(raw["places"]);
  if (v_places instanceof Refusal) return v_places.at("places");
  if (!Object.hasOwn(raw, "sessions")) return new Refusal("sessions", "required");
  const v_sessions = decodeRowKeys(raw["sessions"]);
  if (v_sessions instanceof Refusal) return v_sessions.at("sessions");
  if (!Object.hasOwn(raw, "rows")) return new Refusal("rows", "required");
  const v_rows = decodeRowKeys(raw["rows"]);
  if (v_rows instanceof Refusal) return v_rows.at("rows");
  return { ...(v_lifted_drafts === undefined ? {} : { lifted_drafts: v_lifted_drafts }), ...(v_detached === undefined ? {} : { detached: v_detached }), revision: v_revision, folders: v_folders, places: v_places, sessions: v_sessions, rows: v_rows };
}

export type T_FollowAsk = { readonly session: T_Id; readonly after: T_Count; readonly finished?: T_Count };

export function decodeFollowAsk(raw: unknown): T_FollowAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "after", "finished"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "after")) return new Refusal("after", "required");
  const v_after = decodeCount(raw["after"]);
  if (v_after instanceof Refusal) return v_after.at("after");
  const v_finished = Object.hasOwn(raw, "finished") ? decodeCount(raw["finished"]) : undefined;
  if (v_finished instanceof Refusal) return v_finished.at("finished");
  return { session: v_session, after: v_after, ...(v_finished === undefined ? {} : { finished: v_finished }) };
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

export type T_Followed = { readonly page: T_Transcript; readonly record?: T_RecordPage; readonly order?: T_Count };

export function decodeFollowed(raw: unknown): T_Followed | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["page", "record", "order"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "page")) return new Refusal("page", "required");
  const v_page = decodeTranscript(raw["page"]);
  if (v_page instanceof Refusal) return v_page.at("page");
  const v_record = Object.hasOwn(raw, "record") ? decodeRecordPage(raw["record"]) : undefined;
  if (v_record instanceof Refusal) return v_record.at("record");
  const v_order = Object.hasOwn(raw, "order") ? decodeCount(raw["order"]) : undefined;
  if (v_order instanceof Refusal) return v_order.at("order");
  return { page: v_page, ...(v_record === undefined ? {} : { record: v_record }), ...(v_order === undefined ? {} : { order: v_order }) };
}

export type T_FoundBy = "session" | "notice";

export function decodeFoundBy(raw: unknown): T_FoundBy | Refusal {
  return raw === "session" || raw === "notice" ? raw : new Refusal("", "session | notice", raw);
}

export type T_FoundMessage = { readonly position: T_Count; readonly person: T_CallFlag; readonly by?: T_FoundBy; readonly text: T_Detail };

export function decodeFoundMessage(raw: unknown): T_FoundMessage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["position", "person", "by", "text"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "position")) return new Refusal("position", "required");
  const v_position = decodeCount(raw["position"]);
  if (v_position instanceof Refusal) return v_position.at("position");
  if (!Object.hasOwn(raw, "person")) return new Refusal("person", "required");
  const v_person = decodeCallFlag(raw["person"]);
  if (v_person instanceof Refusal) return v_person.at("person");
  const v_by = Object.hasOwn(raw, "by") ? decodeFoundBy(raw["by"]) : undefined;
  if (v_by instanceof Refusal) return v_by.at("by");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodeDetail(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  return { position: v_position, person: v_person, ...(v_by === undefined ? {} : { by: v_by }), text: v_text };
}

export type T_FoundMessages = readonly T_FoundMessage[];

export function decodeFoundMessages(raw: unknown): T_FoundMessages | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 30) return new Refusal("", "length <= 30", raw.length);
  const values = new Array<T_FoundMessage>();
  for (const item of raw) {
    const value = decodeFoundMessage(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_GoneTag = "gone";

export function decodeGoneTag(raw: unknown): T_GoneTag | Refusal {
  return raw === "gone" ? raw : refusal;
}

export type T_Gone = { readonly tag: T_GoneTag; readonly sessions: T_PlacedSessions };

export function decodeGone(raw: unknown): T_Gone | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "sessions"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeGoneTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "sessions")) return new Refusal("sessions", "required");
  const v_sessions = decodePlacedSessions(raw["sessions"]);
  if (v_sessions instanceof Refusal) return v_sessions.at("sessions");
  return { tag: v_tag, sessions: v_sessions };
}

export type T_GoneItem = { readonly session: T_Id; readonly archived: T_CallFlag; readonly forked?: T_Forked };

export function decodeGoneItem(raw: unknown): T_GoneItem | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "archived", "forked"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "archived")) return new Refusal("archived", "required");
  const v_archived = decodeCallFlag(raw["archived"]);
  if (v_archived instanceof Refusal) return v_archived.at("archived");
  const v_forked = Object.hasOwn(raw, "forked") ? decodeForked(raw["forked"]) : undefined;
  if (v_forked instanceof Refusal) return v_forked.at("forked");
  return { session: v_session, archived: v_archived, ...(v_forked === undefined ? {} : { forked: v_forked }) };
}

export type T_GoneItems = readonly T_GoneItem[];

export function decodeGoneItems(raw: unknown): T_GoneItems | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 4096) return new Refusal("", "length <= 4096", raw.length);
  const values = new Array<T_GoneItem>();
  for (const item of raw) {
    const value = decodeGoneItem(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_HandoffAction = "read" | "stage" | "send" | "resume";

export function decodeHandoffAction(raw: unknown): T_HandoffAction | Refusal {
  return raw === "read" || raw === "stage" || raw === "send" || raw === "resume" ? raw : new Refusal("", "read | stage | send | resume", raw);
}

export type T_Handoff = { readonly session: T_Id; readonly action: T_HandoffAction; readonly revision?: T_Count; readonly operation?: T_Id; readonly text?: T_PromptText; readonly target?: T_ForkTarget; readonly machine?: T_Id; readonly sources?: T_LinkedSources };

export function decodeHandoff(raw: unknown): T_Handoff | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "action", "revision", "operation", "text", "target", "machine", "sources"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "action")) return new Refusal("action", "required");
  const v_action = decodeHandoffAction(raw["action"]);
  if (v_action instanceof Refusal) return v_action.at("action");
  const v_revision = Object.hasOwn(raw, "revision") ? decodeCount(raw["revision"]) : undefined;
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  const v_operation = Object.hasOwn(raw, "operation") ? decodeId(raw["operation"]) : undefined;
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  const v_text = Object.hasOwn(raw, "text") ? decodePromptText(raw["text"]) : undefined;
  if (v_text instanceof Refusal) return v_text.at("text");
  const v_target = Object.hasOwn(raw, "target") ? decodeForkTarget(raw["target"]) : undefined;
  if (v_target instanceof Refusal) return v_target.at("target");
  const v_machine = Object.hasOwn(raw, "machine") ? decodeId(raw["machine"]) : undefined;
  if (v_machine instanceof Refusal) return v_machine.at("machine");
  const v_sources = Object.hasOwn(raw, "sources") ? decodeLinkedSources(raw["sources"]) : undefined;
  if (v_sources instanceof Refusal) return v_sources.at("sources");
  return { session: v_session, action: v_action, ...(v_revision === undefined ? {} : { revision: v_revision }), ...(v_operation === undefined ? {} : { operation: v_operation }), ...(v_text === undefined ? {} : { text: v_text }), ...(v_target === undefined ? {} : { target: v_target }), ...(v_machine === undefined ? {} : { machine: v_machine }), ...(v_sources === undefined ? {} : { sources: v_sources }) };
}

export type T_HandoffView = { readonly available: T_LinkedSources; readonly revision: T_Count; readonly applied: T_Count; readonly target?: T_ForkTarget; readonly machine?: T_Id; readonly sources: T_LinkedSources; readonly operation?: T_Id; readonly destination?: T_Id; readonly resumed: T_CallFlag };

export function decodeHandoffView(raw: unknown): T_HandoffView | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["available", "revision", "applied", "target", "machine", "sources", "operation", "destination", "resumed"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "available")) return new Refusal("available", "required");
  const v_available = decodeLinkedSources(raw["available"]);
  if (v_available instanceof Refusal) return v_available.at("available");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  if (!Object.hasOwn(raw, "applied")) return new Refusal("applied", "required");
  const v_applied = decodeCount(raw["applied"]);
  if (v_applied instanceof Refusal) return v_applied.at("applied");
  const v_target = Object.hasOwn(raw, "target") ? decodeForkTarget(raw["target"]) : undefined;
  if (v_target instanceof Refusal) return v_target.at("target");
  const v_machine = Object.hasOwn(raw, "machine") ? decodeId(raw["machine"]) : undefined;
  if (v_machine instanceof Refusal) return v_machine.at("machine");
  if (!Object.hasOwn(raw, "sources")) return new Refusal("sources", "required");
  const v_sources = decodeLinkedSources(raw["sources"]);
  if (v_sources instanceof Refusal) return v_sources.at("sources");
  const v_operation = Object.hasOwn(raw, "operation") ? decodeId(raw["operation"]) : undefined;
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  const v_destination = Object.hasOwn(raw, "destination") ? decodeId(raw["destination"]) : undefined;
  if (v_destination instanceof Refusal) return v_destination.at("destination");
  if (!Object.hasOwn(raw, "resumed")) return new Refusal("resumed", "required");
  const v_resumed = decodeCallFlag(raw["resumed"]);
  if (v_resumed instanceof Refusal) return v_resumed.at("resumed");
  return { available: v_available, revision: v_revision, applied: v_applied, ...(v_target === undefined ? {} : { target: v_target }), ...(v_machine === undefined ? {} : { machine: v_machine }), sources: v_sources, ...(v_operation === undefined ? {} : { operation: v_operation }), ...(v_destination === undefined ? {} : { destination: v_destination }), resumed: v_resumed };
}

export type T_KeepForTag = "keep_for";

export function decodeKeepForTag(raw: unknown): T_KeepForTag | Refusal {
  return raw === "keep_for" ? raw : refusal;
}

export type T_KeepFor = { readonly tag: T_KeepForTag; readonly operation: T_Id; readonly revision: T_Count; readonly days: T_Count };

export function decodeKeepFor(raw: unknown): T_KeepFor | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "revision", "days"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeKeepForTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  if (!Object.hasOwn(raw, "days")) return new Refusal("days", "required");
  const v_days = decodeCount(raw["days"]);
  if (v_days instanceof Refusal) return v_days.at("days");
  return { tag: v_tag, operation: v_operation, revision: v_revision, days: v_days };
}

export type T_KeptItem = { readonly session: T_Id; readonly reason: T_Detail };

export function decodeKeptItem(raw: unknown): T_KeptItem | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "reason"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeDetail(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { session: v_session, reason: v_reason };
}

export type T_KeptItems = readonly T_KeptItem[];

export function decodeKeptItems(raw: unknown): T_KeptItems | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 1000) return new Refusal("", "length <= 1000", raw.length);
  const values = new Array<T_KeptItem>();
  for (const item of raw) {
    const value = decodeKeptItem(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_LeaseAction = "acquire" | "renew" | "release";

export function decodeLeaseAction(raw: unknown): T_LeaseAction | Refusal {
  return raw === "acquire" || raw === "renew" || raw === "release" ? raw : new Refusal("", "acquire | renew | release", raw);
}

export type T_LinkLevel = number & { readonly [brand]: "Service.LinkLevel" };

export function isLinkLevel(raw: unknown): raw is T_LinkLevel {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 2;
}
export function makeLinkLevel(raw: unknown): T_LinkLevel | Refusal {
  return isLinkLevel(raw) ? raw : new Refusal("", "LinkLevel", raw);
}

export function decodeLinkLevel(raw: unknown): T_LinkLevel | Refusal {
  return makeLinkLevel(raw);
}

export type T_LinkBounds = { readonly min?: T_LinkLevel; readonly max?: T_LinkLevel };

export function decodeLinkBounds(raw: unknown): T_LinkBounds | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["min", "max"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_min = Object.hasOwn(raw, "min") ? decodeLinkLevel(raw["min"]) : undefined;
  if (v_min instanceof Refusal) return v_min.at("min");
  const v_max = Object.hasOwn(raw, "max") ? decodeLinkLevel(raw["max"]) : undefined;
  if (v_max instanceof Refusal) return v_max.at("max");
  return { ...(v_min === undefined ? {} : { min: v_min }), ...(v_max === undefined ? {} : { max: v_max }) };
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

export type T_LinkTimeout = number & { readonly [brand]: "Service.LinkTimeout" };

export function isLinkTimeout(raw: unknown): raw is T_LinkTimeout {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 1000 && raw <= 60000;
}
export function makeLinkTimeout(raw: unknown): T_LinkTimeout | Refusal {
  return isLinkTimeout(raw) ? raw : new Refusal("", "LinkTimeout", raw);
}

export function decodeLinkTimeout(raw: unknown): T_LinkTimeout | Refusal {
  return makeLinkTimeout(raw);
}

export type T_LinkStep = { readonly frames: T_TranscriptLimit; readonly timeout_ms: T_LinkTimeout };

export function decodeLinkStep(raw: unknown): T_LinkStep | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["frames", "timeout_ms"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "frames")) return new Refusal("frames", "required");
  const v_frames = decodeTranscriptLimit(raw["frames"]);
  if (v_frames instanceof Refusal) return v_frames.at("frames");
  if (!Object.hasOwn(raw, "timeout_ms")) return new Refusal("timeout_ms", "required");
  const v_timeout_ms = decodeLinkTimeout(raw["timeout_ms"]);
  if (v_timeout_ms instanceof Refusal) return v_timeout_ms.at("timeout_ms");
  return { frames: v_frames, timeout_ms: v_timeout_ms };
}

export type T_LinkTable = { readonly min: T_LinkLevel; readonly max: T_LinkLevel; readonly weak: T_LinkStep; readonly ordinary: T_LinkStep; readonly fast: T_LinkStep; readonly weak_ms: T_Count; readonly fast_ms: T_Count; readonly weak_bps: T_Count; readonly fast_bps: T_Count };

export function decodeLinkTable(raw: unknown): T_LinkTable | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["min", "max", "weak", "ordinary", "fast", "weak_ms", "fast_ms", "weak_bps", "fast_bps"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "min")) return new Refusal("min", "required");
  const v_min = decodeLinkLevel(raw["min"]);
  if (v_min instanceof Refusal) return v_min.at("min");
  if (!Object.hasOwn(raw, "max")) return new Refusal("max", "required");
  const v_max = decodeLinkLevel(raw["max"]);
  if (v_max instanceof Refusal) return v_max.at("max");
  if (!Object.hasOwn(raw, "weak")) return new Refusal("weak", "required");
  const v_weak = decodeLinkStep(raw["weak"]);
  if (v_weak instanceof Refusal) return v_weak.at("weak");
  if (!Object.hasOwn(raw, "ordinary")) return new Refusal("ordinary", "required");
  const v_ordinary = decodeLinkStep(raw["ordinary"]);
  if (v_ordinary instanceof Refusal) return v_ordinary.at("ordinary");
  if (!Object.hasOwn(raw, "fast")) return new Refusal("fast", "required");
  const v_fast = decodeLinkStep(raw["fast"]);
  if (v_fast instanceof Refusal) return v_fast.at("fast");
  if (!Object.hasOwn(raw, "weak_ms")) return new Refusal("weak_ms", "required");
  const v_weak_ms = decodeCount(raw["weak_ms"]);
  if (v_weak_ms instanceof Refusal) return v_weak_ms.at("weak_ms");
  if (!Object.hasOwn(raw, "fast_ms")) return new Refusal("fast_ms", "required");
  const v_fast_ms = decodeCount(raw["fast_ms"]);
  if (v_fast_ms instanceof Refusal) return v_fast_ms.at("fast_ms");
  if (!Object.hasOwn(raw, "weak_bps")) return new Refusal("weak_bps", "required");
  const v_weak_bps = decodeCount(raw["weak_bps"]);
  if (v_weak_bps instanceof Refusal) return v_weak_bps.at("weak_bps");
  if (!Object.hasOwn(raw, "fast_bps")) return new Refusal("fast_bps", "required");
  const v_fast_bps = decodeCount(raw["fast_bps"]);
  if (v_fast_bps instanceof Refusal) return v_fast_bps.at("fast_bps");
  return { min: v_min, max: v_max, weak: v_weak, ordinary: v_ordinary, fast: v_fast, weak_ms: v_weak_ms, fast_ms: v_fast_ms, weak_bps: v_weak_bps, fast_bps: v_fast_bps };
}

export type T_LinkedSource = { readonly session: T_Id; readonly before: T_Count; readonly available: T_CallFlag };

export function decodeLinkedSource(raw: unknown): T_LinkedSource | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "before", "available"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "before")) return new Refusal("before", "required");
  const v_before = decodeCount(raw["before"]);
  if (v_before instanceof Refusal) return v_before.at("before");
  if (!Object.hasOwn(raw, "available")) return new Refusal("available", "required");
  const v_available = decodeCallFlag(raw["available"]);
  if (v_available instanceof Refusal) return v_available.at("available");
  return { session: v_session, before: v_before, available: v_available };
}

export type T_SourceRows = readonly T_LinkedSource[];

export function decodeSourceRows(raw: unknown): T_SourceRows | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 32) return new Refusal("", "length <= 32", raw.length);
  const values = new Array<T_LinkedSource>();
  for (const item of raw) {
    const value = decodeLinkedSource(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_LinkedView = { readonly sources: T_SourceRows; readonly claimed: T_CallFlag };

export function decodeLinkedView(raw: unknown): T_LinkedView | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["sources", "claimed"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "sources")) return new Refusal("sources", "required");
  const v_sources = decodeSourceRows(raw["sources"]);
  if (v_sources instanceof Refusal) return v_sources.at("sources");
  if (!Object.hasOwn(raw, "claimed")) return new Refusal("claimed", "required");
  const v_claimed = decodeCallFlag(raw["claimed"]);
  if (v_claimed instanceof Refusal) return v_claimed.at("claimed");
  return { sources: v_sources, claimed: v_claimed };
}

export type T_LogAsk = { readonly session: T_Id; readonly after?: T_UploadDigest };

export function decodeLogAsk(raw: unknown): T_LogAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "after"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_after = Object.hasOwn(raw, "after") ? decodeUploadDigest(raw["after"]) : undefined;
  if (v_after instanceof Refusal) return v_after.at("after");
  return { session: v_session, ...(v_after === undefined ? {} : { after: v_after }) };
}

export type T_WorktreeHead = { readonly path: T_FileName; readonly head: T_UploadDigest; readonly branch?: T_FileName };

export function decodeWorktreeHead(raw: unknown): T_WorktreeHead | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["path", "head", "branch"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "path")) return new Refusal("path", "required");
  const v_path = decodeFileName(raw["path"]);
  if (v_path instanceof Refusal) return v_path.at("path");
  if (!Object.hasOwn(raw, "head")) return new Refusal("head", "required");
  const v_head = decodeUploadDigest(raw["head"]);
  if (v_head instanceof Refusal) return v_head.at("head");
  const v_branch = Object.hasOwn(raw, "branch") ? decodeFileName(raw["branch"]) : undefined;
  if (v_branch instanceof Refusal) return v_branch.at("branch");
  return { path: v_path, head: v_head, ...(v_branch === undefined ? {} : { branch: v_branch }) };
}

export type T_WorktreeHeads = readonly T_WorktreeHead[];

export function decodeWorktreeHeads(raw: unknown): T_WorktreeHeads | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 500) return new Refusal("", "length <= 500", raw.length);
  const values = new Array<T_WorktreeHead>();
  for (const item of raw) {
    const value = decodeWorktreeHead(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_LogPage = { readonly worktrees?: T_WorktreeHeads; readonly commits: T_CommitRows; readonly truncated: T_CallFlag; readonly head: T_UploadDigest; readonly branch?: T_FileName };

export function decodeLogPage(raw: unknown): T_LogPage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["worktrees", "commits", "truncated", "head", "branch"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_worktrees = Object.hasOwn(raw, "worktrees") ? decodeWorktreeHeads(raw["worktrees"]) : undefined;
  if (v_worktrees instanceof Refusal) return v_worktrees.at("worktrees");
  if (!Object.hasOwn(raw, "commits")) return new Refusal("commits", "required");
  const v_commits = decodeCommitRows(raw["commits"]);
  if (v_commits instanceof Refusal) return v_commits.at("commits");
  if (!Object.hasOwn(raw, "truncated")) return new Refusal("truncated", "required");
  const v_truncated = decodeCallFlag(raw["truncated"]);
  if (v_truncated instanceof Refusal) return v_truncated.at("truncated");
  if (!Object.hasOwn(raw, "head")) return new Refusal("head", "required");
  const v_head = decodeUploadDigest(raw["head"]);
  if (v_head instanceof Refusal) return v_head.at("head");
  const v_branch = Object.hasOwn(raw, "branch") ? decodeFileName(raw["branch"]) : undefined;
  if (v_branch instanceof Refusal) return v_branch.at("branch");
  return { ...(v_worktrees === undefined ? {} : { worktrees: v_worktrees }), commits: v_commits, truncated: v_truncated, head: v_head, ...(v_branch === undefined ? {} : { branch: v_branch }) };
}

export type T_MoveDraft = { readonly session: T_Id; readonly to_session: T_Id; readonly draft: T_DraftMark; readonly operation: T_Id };

export function decodeMoveDraft(raw: unknown): T_MoveDraft | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "to_session", "draft", "operation"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "to_session")) return new Refusal("to_session", "required");
  const v_to_session = decodeId(raw["to_session"]);
  if (v_to_session instanceof Refusal) return v_to_session.at("to_session");
  if (!Object.hasOwn(raw, "draft")) return new Refusal("draft", "required");
  const v_draft = decodeDraftMark(raw["draft"]);
  if (v_draft instanceof Refusal) return v_draft.at("draft");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  return { session: v_session, to_session: v_to_session, draft: v_draft, operation: v_operation };
}

export type T_Notice = { readonly session?: T_Id; readonly library?: T_CallFlag; readonly beat?: T_CallFlag; readonly order?: T_Count };

export function decodeNotice(raw: unknown): T_Notice | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "library", "beat", "order"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_session = Object.hasOwn(raw, "session") ? decodeId(raw["session"]) : undefined;
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_library = Object.hasOwn(raw, "library") ? decodeCallFlag(raw["library"]) : undefined;
  if (v_library instanceof Refusal) return v_library.at("library");
  const v_beat = Object.hasOwn(raw, "beat") ? decodeCallFlag(raw["beat"]) : undefined;
  if (v_beat instanceof Refusal) return v_beat.at("beat");
  const v_order = Object.hasOwn(raw, "order") ? decodeCount(raw["order"]) : undefined;
  if (v_order instanceof Refusal) return v_order.at("order");
  return { ...(v_session === undefined ? {} : { session: v_session }), ...(v_library === undefined ? {} : { library: v_library }), ...(v_beat === undefined ? {} : { beat: v_beat }), ...(v_order === undefined ? {} : { order: v_order }) };
}

export type T_PatchAsk = { readonly session: T_Id; readonly oid: T_UploadDigest; readonly path: T_FileName };

export function decodePatchAsk(raw: unknown): T_PatchAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "oid", "path"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "oid")) return new Refusal("oid", "required");
  const v_oid = decodeUploadDigest(raw["oid"]);
  if (v_oid instanceof Refusal) return v_oid.at("oid");
  if (!Object.hasOwn(raw, "path")) return new Refusal("path", "required");
  const v_path = decodeFileName(raw["path"]);
  if (v_path instanceof Refusal) return v_path.at("path");
  return { session: v_session, oid: v_oid, path: v_path };
}

export type T_VisibilityIds = readonly T_Id[];

export function decodeVisibilityIds(raw: unknown): T_VisibilityIds | Refusal {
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

export type T_PersonDismiss = { readonly session: T_Id; readonly operation: T_Id; readonly call_ids: T_VisibilityIds; readonly dismissed: T_CallFlag };

export function decodePersonDismiss(raw: unknown): T_PersonDismiss | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "operation", "call_ids", "dismissed"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "call_ids")) return new Refusal("call_ids", "required");
  const v_call_ids = decodeVisibilityIds(raw["call_ids"]);
  if (v_call_ids instanceof Refusal) return v_call_ids.at("call_ids");
  if (!Object.hasOwn(raw, "dismissed")) return new Refusal("dismissed", "required");
  const v_dismissed = decodeCallFlag(raw["dismissed"]);
  if (v_dismissed instanceof Refusal) return v_dismissed.at("dismissed");
  return { session: v_session, operation: v_operation, call_ids: v_call_ids, dismissed: v_dismissed };
}

export type T_PersonStop = { readonly session: T_Id; readonly call: T_Id; readonly operation: T_Id };

export function decodePersonStop(raw: unknown): T_PersonStop | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "call", "operation"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "call")) return new Refusal("call", "required");
  const v_call = decodeId(raw["call"]);
  if (v_call instanceof Refusal) return v_call.at("call");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  return { session: v_session, call: v_call, operation: v_operation };
}

export type T_PinDetail = { readonly doc: T_PinMeta; readonly text: T_PromptText };

export function decodePinDetail(raw: unknown): T_PinDetail | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["doc", "text"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "doc")) return new Refusal("doc", "required");
  const v_doc = decodePinMeta(raw["doc"]);
  if (v_doc instanceof Refusal) return v_doc.at("doc");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodePromptText(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  return { doc: v_doc, text: v_text };
}

export type T_PinList = { readonly docs: T_PinRows };

export function decodePinList(raw: unknown): T_PinList | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["docs"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "docs")) return new Refusal("docs", "required");
  const v_docs = decodePinRows(raw["docs"]);
  if (v_docs instanceof Refusal) return v_docs.at("docs");
  return { docs: v_docs };
}
