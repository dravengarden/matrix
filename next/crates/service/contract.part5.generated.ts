// Generated from contract.tsp. Do not edit.
export * from "./contract.part4.generated.ts";
import { Refusal, record, refusal, newer, type T_FolderSortTag, decodeFolderSortTag, type T_Id, decodeId, type T_FolderIds, decodeFolderIds, type T_FolderProject, decodeFolderProject, array, brand, type T_SidebarDetach, decodeSidebarDetach, type T_FolderDefaults, decodeFolderDefaults, type T_FolderCreate, decodeFolderCreate, type T_FolderRename, decodeFolderRename, type T_FolderMove, decodeFolderMove, type T_Folder, decodeFolder, type T_Count, decodeCount, type T_PromptText, decodePromptText, type T_ForkTarget, decodeForkTarget, type T_LinkedSources, decodeLinkedSources, type T_CallFlag, decodeCallFlag, type T_UploadDigest, decodeUploadDigest, type T_Detail, decodeDetail, type T_CallResult, decodeCallResult, type T_CallStart, decodeCallStart, type T_Body, decodeBody, type T_Events, decodeEvents, type T_FileName, decodeFileName, type T_FilePath, decodeFilePath } from "./contract.part4.generated.ts";


export type T_FolderSort = { readonly tag: T_FolderSortTag; readonly parent?: T_Id; readonly order: T_FolderIds };

export function decodeFolderSort(raw: unknown): T_FolderSort | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "parent", "order"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeFolderSortTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  const v_parent = Object.hasOwn(raw, "parent") ? decodeId(raw["parent"]) : undefined;
  if (v_parent instanceof Refusal) return v_parent.at("parent");
  if (!Object.hasOwn(raw, "order")) return new Refusal("order", "required");
  const v_order = decodeFolderIds(raw["order"]);
  if (v_order instanceof Refusal) return v_order.at("order");
  return { tag: v_tag, ...(v_parent === undefined ? {} : { parent: v_parent }), order: v_order };
}

export type T_FolderBindTag = "bind";

export function decodeFolderBindTag(raw: unknown): T_FolderBindTag | Refusal {
  return raw === "bind" ? raw : refusal;
}

export type T_FolderBind = { readonly tag: T_FolderBindTag; readonly id: T_Id; readonly project?: T_FolderProject };

export function decodeFolderBind(raw: unknown): T_FolderBind | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "id", "project"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeFolderBindTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  const v_project = Object.hasOwn(raw, "project") ? decodeFolderProject(raw["project"]) : undefined;
  if (v_project instanceof Refusal) return v_project.at("project");
  return { tag: v_tag, id: v_id, ...(v_project === undefined ? {} : { project: v_project }) };
}

export type T_FolderFileTag = "file";

export function decodeFolderFileTag(raw: unknown): T_FolderFileTag | Refusal {
  return raw === "file" ? raw : refusal;
}

export type T_PlacedSessions = readonly T_Id[];

export function decodePlacedSessions(raw: unknown): T_PlacedSessions | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 4096) return new Refusal("", "length <= 4096", raw.length);
  const values = new Array<T_Id>();
  for (const item of raw) {
    const value = decodeId(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_FolderFile = { readonly tag: T_FolderFileTag; readonly sessions: T_PlacedSessions; readonly folder?: T_Id };

export function decodeFolderFile(raw: unknown): T_FolderFile | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "sessions", "folder"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeFolderFileTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "sessions")) return new Refusal("sessions", "required");
  const v_sessions = decodePlacedSessions(raw["sessions"]);
  if (v_sessions instanceof Refusal) return v_sessions.at("sessions");
  const v_folder = Object.hasOwn(raw, "folder") ? decodeId(raw["folder"]) : undefined;
  if (v_folder instanceof Refusal) return v_folder.at("folder");
  return { tag: v_tag, sessions: v_sessions, ...(v_folder === undefined ? {} : { folder: v_folder }) };
}

export type T_FolderRemoveTag = "remove";

export function decodeFolderRemoveTag(raw: unknown): T_FolderRemoveTag | Refusal {
  return raw === "remove" ? raw : refusal;
}

export type T_FolderRemove = { readonly tag: T_FolderRemoveTag; readonly id: T_Id };

export function decodeFolderRemove(raw: unknown): T_FolderRemove | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "id"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeFolderRemoveTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  return { tag: v_tag, id: v_id };
}

export type T_SortSessionsTag = "sort_sessions";

export function decodeSortSessionsTag(raw: unknown): T_SortSessionsTag | Refusal {
  return raw === "sort_sessions" ? raw : refusal;
}

export type T_RowKey = string & { readonly [brand]: "Service.RowKey" };

export function isRowKey(raw: unknown): raw is T_RowKey {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 512;
}
export function makeRowKey(raw: unknown): T_RowKey | Refusal {
  return isRowKey(raw) ? raw : new Refusal("", "RowKey", raw);
}

export function decodeRowKey(raw: unknown): T_RowKey | Refusal {
  return makeRowKey(raw);
}

export type T_RowKeys = readonly T_RowKey[];

export function decodeRowKeys(raw: unknown): T_RowKeys | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 4096) return new Refusal("", "length <= 4096", raw.length);
  const values = new Array<T_RowKey>();
  for (const item of raw) {
    const value = decodeRowKey(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_SortSessions = { readonly tag: T_SortSessionsTag; readonly order: T_RowKeys };

export function decodeSortSessions(raw: unknown): T_SortSessions | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "order"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeSortSessionsTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "order")) return new Refusal("order", "required");
  const v_order = decodeRowKeys(raw["order"]);
  if (v_order instanceof Refusal) return v_order.at("order");
  return { tag: v_tag, order: v_order };
}

export type T_SortRowsTag = "sort_rows";

export function decodeSortRowsTag(raw: unknown): T_SortRowsTag | Refusal {
  return raw === "sort_rows" ? raw : refusal;
}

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

export type T_FolderChange = T_SidebarDetach | T_FolderDefaults | T_FolderCreate | T_FolderRename | T_FolderMove | T_FolderSort | T_FolderBind | T_FolderFile | T_FolderRemove | T_SortSessions | T_SortRows;

export function decodeFolderChange(raw: unknown): T_FolderChange | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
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

export type T_Folders = { readonly detached?: T_PlacedSessions; readonly revision: T_Count; readonly folders: T_FolderList; readonly places: T_FolderPlaces; readonly sessions: T_RowKeys; readonly rows: T_RowKeys };

export function decodeFolders(raw: unknown): T_Folders | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["detached", "revision", "folders", "places", "sessions", "rows"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  return { ...(v_detached === undefined ? {} : { detached: v_detached }), revision: v_revision, folders: v_folders, places: v_places, sessions: v_sessions, rows: v_rows };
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

export type T_Notice = { readonly session?: T_Id };

export function decodeNotice(raw: unknown): T_Notice | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_session = Object.hasOwn(raw, "session") ? decodeId(raw["session"]) : undefined;
  if (v_session instanceof Refusal) return v_session.at("session");
  return { ...(v_session === undefined ? {} : { session: v_session }) };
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

export type T_PinMessage = { readonly session: T_Id; readonly first: T_Count; readonly last: T_Count };

export function decodePinMessage(raw: unknown): T_PinMessage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "first", "last"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "first")) return new Refusal("first", "required");
  const v_first = decodeCount(raw["first"]);
  if (v_first instanceof Refusal) return v_first.at("first");
  if (!Object.hasOwn(raw, "last")) return new Refusal("last", "required");
  const v_last = decodeCount(raw["last"]);
  if (v_last instanceof Refusal) return v_last.at("last");
  return { session: v_session, first: v_first, last: v_last };
}

export type T_PinRead = { readonly id: T_Id };

export function decodePinRead(raw: unknown): T_PinRead | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  return { id: v_id };
}

export type T_ReviewRead = { readonly session: T_Id; readonly before?: T_Count; readonly result?: T_CallResult };

export function decodeReviewRead(raw: unknown): T_ReviewRead | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "before", "result"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_before = Object.hasOwn(raw, "before") ? decodeCount(raw["before"]) : undefined;
  if (v_before instanceof Refusal) return v_before.at("before");
  const v_result = Object.hasOwn(raw, "result") ? decodeCallResult(raw["result"]) : undefined;
  if (v_result instanceof Refusal) return v_result.at("result");
  return { session: v_session, ...(v_before === undefined ? {} : { before: v_before }), ...(v_result === undefined ? {} : { result: v_result }) };
}

export type T_ReviewStart = { readonly session: T_Id; readonly operation: T_Id; readonly request: T_CallStart };

export function decodeReviewStart(raw: unknown): T_ReviewStart | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "operation", "request"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "request")) return new Refusal("request", "required");
  const v_request = decodeCallStart(raw["request"]);
  if (v_request instanceof Refusal) return v_request.at("request");
  return { session: v_session, operation: v_operation, request: v_request };
}

export type T_SideAsk = { readonly session: T_Id; readonly operation: T_Id; readonly worker: T_Detail; readonly question: T_Body };

export function decodeSideAsk(raw: unknown): T_SideAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "operation", "worker", "question"];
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
  if (!Object.hasOwn(raw, "question")) return new Refusal("question", "required");
  const v_question = decodeBody(raw["question"]);
  if (v_question instanceof Refusal) return v_question.at("question");
  return { session: v_session, operation: v_operation, worker: v_worker, question: v_question };
}

export type T_SideRead = { readonly session: T_Id; readonly operation?: T_Id };

export function decodeSideRead(raw: unknown): T_SideRead | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "operation"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_operation = Object.hasOwn(raw, "operation") ? decodeId(raw["operation"]) : undefined;
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  return { session: v_session, ...(v_operation === undefined ? {} : { operation: v_operation }) };
}

export type T_SideState = "ready" | "pending" | "answered" | "refused" | "unclear";

export function decodeSideState(raw: unknown): T_SideState | Refusal {
  return raw === "ready" || raw === "pending" || raw === "answered" || raw === "refused" || raw === "unclear" ? raw : new Refusal("", "ready | pending | answered | refused | unclear", raw);
}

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

export type T_TreeEntry = { readonly name: T_FileName; readonly directory: T_CallFlag };

export function decodeTreeEntry(raw: unknown): T_TreeEntry | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["name", "directory"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "name")) return new Refusal("name", "required");
  const v_name = decodeFileName(raw["name"]);
  if (v_name instanceof Refusal) return v_name.at("name");
  if (!Object.hasOwn(raw, "directory")) return new Refusal("directory", "required");
  const v_directory = decodeCallFlag(raw["directory"]);
  if (v_directory instanceof Refusal) return v_directory.at("directory");
  return { name: v_name, directory: v_directory };
}

export type T_TreeEntries = readonly T_TreeEntry[];

export function decodeTreeEntries(raw: unknown): T_TreeEntries | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 500) return new Refusal("", "length <= 500", raw.length);
  const values = new Array<T_TreeEntry>();
  for (const item of raw) {
    const value = decodeTreeEntry(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Tree = { readonly entries: T_TreeEntries; readonly truncated: T_CallFlag };

export function decodeTree(raw: unknown): T_Tree | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["entries", "truncated"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "entries")) return new Refusal("entries", "required");
  const v_entries = decodeTreeEntries(raw["entries"]);
  if (v_entries instanceof Refusal) return v_entries.at("entries");
  if (!Object.hasOwn(raw, "truncated")) return new Refusal("truncated", "required");
  const v_truncated = decodeCallFlag(raw["truncated"]);
  if (v_truncated instanceof Refusal) return v_truncated.at("truncated");
  return { entries: v_entries, truncated: v_truncated };
}

export type T_TreeAsk = { readonly session: T_Id; readonly path: T_FilePath };

export function decodeTreeAsk(raw: unknown): T_TreeAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "path"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "path")) return new Refusal("path", "required");
  const v_path = decodeFilePath(raw["path"]);
  if (v_path instanceof Refusal) return v_path.at("path");
  return { session: v_session, path: v_path };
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
