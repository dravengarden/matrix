// Generated from contract.tsp. Do not edit.
export * from "./contract.part5.generated.ts";
import { Refusal, brand, record, refusal, newer, type T_DefaultField, decodeDefaultField, type T_DefaultText, decodeDefaultText, array, type T_Count, decodeCount, type T_Id, decodeId, type T_FolderName, decodeFolderName, type T_CallFlag, decodeCallFlag, type T_Forked, decodeForked, type T_PromptText, decodePromptText, type T_ForkTarget, decodeForkTarget, type T_LinkedSources, decodeLinkedSources, type T_Detail, decodeDetail } from "./contract.part5.generated.ts";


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

export type T_SidebarDetachTag = "sidebar_detach";

export function decodeSidebarDetachTag(raw: unknown): T_SidebarDetachTag | Refusal {
  return raw === "sidebar_detach" ? raw : refusal;
}

export type T_SidebarDetach = { readonly tag: T_SidebarDetachTag; readonly session: T_Id; readonly detached: T_CallFlag };

export function decodeSidebarDetach(raw: unknown): T_SidebarDetach | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session", "detached"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeSidebarDetachTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "detached")) return new Refusal("detached", "required");
  const v_detached = decodeCallFlag(raw["detached"]);
  if (v_detached instanceof Refusal) return v_detached.at("detached");
  return { tag: v_tag, session: v_session, detached: v_detached };
}

export type T_FolderDefaultsTag = "defaults";

export function decodeFolderDefaultsTag(raw: unknown): T_FolderDefaultsTag | Refusal {
  return raw === "defaults" ? raw : refusal;
}

export type T_InheritedFields = readonly T_DefaultField[];

export function decodeInheritedFields(raw: unknown): T_InheritedFields | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 8) return new Refusal("", "length <= 8", raw.length);
  const values = new Array<T_DefaultField>();
  for (const item of raw) {
    const value = decodeDefaultField(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_FolderDefaults = { readonly tag: T_FolderDefaultsTag; readonly id: T_Id; readonly values: T_FolderSettings; readonly inherit: T_InheritedFields };

export function decodeFolderDefaults(raw: unknown): T_FolderDefaults | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "id", "values", "inherit"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeFolderDefaultsTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "values")) return new Refusal("values", "required");
  const v_values = decodeFolderSettings(raw["values"]);
  if (v_values instanceof Refusal) return v_values.at("values");
  if (!Object.hasOwn(raw, "inherit")) return new Refusal("inherit", "required");
  const v_inherit = decodeInheritedFields(raw["inherit"]);
  if (v_inherit instanceof Refusal) return v_inherit.at("inherit");
  return { tag: v_tag, id: v_id, values: v_values, inherit: v_inherit };
}

export type T_FolderCreateTag = "create";

export function decodeFolderCreateTag(raw: unknown): T_FolderCreateTag | Refusal {
  return raw === "create" ? raw : refusal;
}

export type T_FolderCreate = { readonly tag: T_FolderCreateTag; readonly id: T_Id; readonly name: T_FolderName; readonly parent?: T_Id; readonly project?: T_FolderProject; readonly defaults?: T_FolderSettings };

export function decodeFolderCreate(raw: unknown): T_FolderCreate | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "id", "name", "parent", "project", "defaults"];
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
  const v_defaults = Object.hasOwn(raw, "defaults") ? decodeFolderSettings(raw["defaults"]) : undefined;
  if (v_defaults instanceof Refusal) return v_defaults.at("defaults");
  return { tag: v_tag, id: v_id, name: v_name, ...(v_parent === undefined ? {} : { parent: v_parent }), ...(v_project === undefined ? {} : { project: v_project }), ...(v_defaults === undefined ? {} : { defaults: v_defaults }) };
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
