// Generated from contract.tsp. Do not edit.
export * from "./contract.part4.generated.ts";
import { Refusal, record, refusal, newer, type T_Id, decodeId, type T_FileName, decodeFileName, type T_Count, decodeCount, type T_Detail, decodeDetail, brand, type T_CallFlag, decodeCallFlag, array, type T_DefaultField, decodeDefaultField, type T_DefaultText, decodeDefaultText } from "./contract.part4.generated.ts";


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

export type T_Folder = { readonly id: T_Id; readonly name: T_FolderName; readonly parent?: T_Id; readonly project?: T_FolderProject; readonly defaults?: T_FolderSettings };

export function decodeFolder(raw: unknown): T_Folder | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "name", "parent", "project", "defaults"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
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
  return { id: v_id, name: v_name, ...(v_parent === undefined ? {} : { parent: v_parent }), ...(v_project === undefined ? {} : { project: v_project }), ...(v_defaults === undefined ? {} : { defaults: v_defaults }) };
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
