// Generated from contract.tsp. Do not edit.
export * from "./contract.part3.generated.ts";
import { Refusal, record, refusal, newer, type T_FolderCreateTag, decodeFolderCreateTag, type T_Id, decodeId, type T_FolderName, decodeFolderName, type T_FolderProject, decodeFolderProject, array, brand, type T_Folder, decodeFolder, type T_Count, decodeCount, type T_Events, decodeEvents, type T_UploadDigest, decodeUploadDigest, type T_Detail, decodeDetail } from "./contract.part3.generated.ts";


export type T_FolderCreate = { readonly tag: T_FolderCreateTag; readonly id: T_Id; readonly name: T_FolderName; readonly parent?: T_Id; readonly project?: T_FolderProject };

export function decodeFolderCreate(raw: unknown): T_FolderCreate | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "id", "name", "parent", "project"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeFolderCreateTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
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
  return { tag: v_tag, id: v_id, name: v_name, ...(v_parent === undefined ? {} : { parent: v_parent }), ...(v_project === undefined ? {} : { project: v_project }) };
}

export type T_FolderRenameTag = "rename";

export function decodeFolderRenameTag(raw: unknown): T_FolderRenameTag | Refusal {
  return raw === "rename" ? raw : refusal;
}

export type T_FolderRename = { readonly tag: T_FolderRenameTag; readonly id: T_Id; readonly name: T_FolderName };

export function decodeFolderRename(raw: unknown): T_FolderRename | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "id", "name"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeFolderRenameTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "name")) return new Refusal("name", "required");
  const v_name = decodeFolderName(raw["name"]);
  if (v_name instanceof Refusal) return v_name.at("name");
  return { tag: v_tag, id: v_id, name: v_name };
}

export type T_FolderMoveTag = "move";

export function decodeFolderMoveTag(raw: unknown): T_FolderMoveTag | Refusal {
  return raw === "move" ? raw : refusal;
}

export type T_FolderMove = { readonly tag: T_FolderMoveTag; readonly id: T_Id; readonly parent?: T_Id };

export function decodeFolderMove(raw: unknown): T_FolderMove | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "id", "parent"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeFolderMoveTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  const v_parent = Object.hasOwn(raw, "parent") ? decodeId(raw["parent"]) : undefined;
  if (v_parent instanceof Refusal) return v_parent.at("parent");
  return { tag: v_tag, id: v_id, ...(v_parent === undefined ? {} : { parent: v_parent }) };
}

export type T_FolderSortTag = "sort";

export function decodeFolderSortTag(raw: unknown): T_FolderSortTag | Refusal {
  return raw === "sort" ? raw : refusal;
}

export type T_FolderIds = readonly T_Id[];

export function decodeFolderIds(raw: unknown): T_FolderIds | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 256) return new Refusal("", "length <= 256", raw.length);
  const values = new Array<T_Id>();
  for (const item of raw) {
    const value = decodeId(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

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

export type T_FolderChange = T_FolderCreate | T_FolderRename | T_FolderMove | T_FolderSort | T_FolderBind | T_FolderFile | T_FolderRemove | T_SortSessions | T_SortRows;

export function decodeFolderChange(raw: unknown): T_FolderChange | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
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

export type T_Folders = { readonly revision: T_Count; readonly folders: T_FolderList; readonly places: T_FolderPlaces; readonly sessions: T_RowKeys; readonly rows: T_RowKeys };

export function decodeFolders(raw: unknown): T_Folders | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["revision", "folders", "places", "sessions", "rows"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  return { revision: v_revision, folders: v_folders, places: v_places, sessions: v_sessions, rows: v_rows };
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
