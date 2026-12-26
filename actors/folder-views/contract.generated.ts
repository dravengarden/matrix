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

export type T_Answer = { readonly display: T_Choices; readonly snapshot: T_Snapshot };

export function decodeAnswer(raw: unknown): T_Answer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["display", "snapshot"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "display")) return refusal;
  const v_display = decodeChoices(raw["display"]);
  if (v_display instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "snapshot")) return refusal;
  const v_snapshot = decodeSnapshot(raw["snapshot"]);
  if (v_snapshot instanceof Refusal) return refusal;
  return { display: v_display, snapshot: v_snapshot };
}

export type T_Choices = readonly T_MaybeKey[];

export function decodeChoices(raw: unknown): T_Choices | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_MaybeKey>();
  for (const item of raw) {
    const value = decodeMaybeKey(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Clock = number & { readonly [brand]: "FolderViews.Clock" };

export function isClock(raw: unknown): raw is T_Clock {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeClock(raw: unknown): T_Clock | Refusal {
  return isClock(raw) ? raw : refusal;
}

export function decodeClock(raw: unknown): T_Clock | Refusal {
  return makeClock(raw);
}

export type T_Command = { readonly nowMs: T_Clock; readonly facts: T_Facts };

export function decodeCommand(raw: unknown): T_Command | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["nowMs", "facts"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "nowMs")) return refusal;
  const v_nowMs = decodeClock(raw["nowMs"]);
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

export type T_Defaults = Readonly<Record<string, T_Value>>;

export function decodeDefaults(raw: unknown): T_Defaults | Refusal {
  if (!record(raw) || Object.keys(raw).length > 16) return refusal;
  const values: Record<string, T_Value> = {};
  for (const key of Object.keys(raw)) {
    if (Object.hasOwn(Object.prototype, key) || !key.isWellFormed() || Array.from(key).length > 200) return refusal;
    const value = decodeValue(raw[key]);
    if (value instanceof Refusal) return refusal;
    values[key] = value;
  }
  return values;
}

export type T_Fact = { readonly folders: T_Folders; readonly placement: T_Placement; readonly queries: T_Queries };

export function decodeFact(raw: unknown): T_Fact | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["folders", "placement", "queries"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "folders")) return refusal;
  const v_folders = decodeFolders(raw["folders"]);
  if (v_folders instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "placement")) return refusal;
  const v_placement = decodePlacement(raw["placement"]);
  if (v_placement instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "queries")) return refusal;
  const v_queries = decodeQueries(raw["queries"]);
  if (v_queries instanceof Refusal) return refusal;
  return { folders: v_folders, placement: v_placement, queries: v_queries };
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

export type T_Folder = { readonly id: T_Key; readonly name: T_Name; readonly parent: T_MaybeKey; readonly position: T_Ordinal; readonly project: T_MaybeKey; readonly defaults?: T_Defaults; readonly trashed_at_ms?: T_Ordinal };

export function decodeFolder(raw: unknown): T_Folder | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "name", "parent", "position", "project", "defaults", "trashed_at_ms"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeKey(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "name")) return refusal;
  const v_name = decodeName(raw["name"]);
  if (v_name instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "parent")) return refusal;
  const v_parent = decodeMaybeKey(raw["parent"]);
  if (v_parent instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "position")) return refusal;
  const v_position = decodeOrdinal(raw["position"]);
  if (v_position instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "project")) return refusal;
  const v_project = decodeMaybeKey(raw["project"]);
  if (v_project instanceof Refusal) return refusal;
  const v_defaults = Object.hasOwn(raw, "defaults") ? decodeDefaults(raw["defaults"]) : undefined;
  if (v_defaults instanceof Refusal) return refusal;
  const v_trashed_at_ms = Object.hasOwn(raw, "trashed_at_ms") ? decodeOrdinal(raw["trashed_at_ms"]) : undefined;
  if (v_trashed_at_ms instanceof Refusal) return refusal;
  return { id: v_id, name: v_name, parent: v_parent, position: v_position, project: v_project, ...(v_defaults === undefined ? {} : { defaults: v_defaults }), ...(v_trashed_at_ms === undefined ? {} : { trashed_at_ms: v_trashed_at_ms }) };
}

export type T_Folders = readonly T_Folder[];

export function decodeFolders(raw: unknown): T_Folders | Refusal {
  if (!array(raw) || raw.length > 512) return refusal;
  const values = new Array<T_Folder>();
  for (const item of raw) {
    const value = decodeFolder(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Key = string & { readonly [brand]: "FolderViews.Key" };

export function isKey(raw: unknown): raw is T_Key {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 200;
}
export function makeKey(raw: unknown): T_Key | Refusal {
  return isKey(raw) ? raw : refusal;
}

export function decodeKey(raw: unknown): T_Key | Refusal {
  return makeKey(raw);
}

export type T_MaybeKey = T_Key | null;

export function decodeMaybeKey(raw: unknown): T_MaybeKey | Refusal {
  return raw === null ? null : decodeKey(raw);
}

export type T_Name = string & { readonly [brand]: "FolderViews.Name" };

export function isName(raw: unknown): raw is T_Name {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 80;
}
export function makeName(raw: unknown): T_Name | Refusal {
  return isName(raw) ? raw : refusal;
}

export function decodeName(raw: unknown): T_Name | Refusal {
  return makeName(raw);
}

export type T_Ordinal = number & { readonly [brand]: "FolderViews.Ordinal" };

export function isOrdinal(raw: unknown): raw is T_Ordinal {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= -9007199254740991 && raw <= 9007199254740991;
}
export function makeOrdinal(raw: unknown): T_Ordinal | Refusal {
  return isOrdinal(raw) ? raw : refusal;
}

export function decodeOrdinal(raw: unknown): T_Ordinal | Refusal {
  return makeOrdinal(raw);
}

export type T_Placement = Readonly<Record<string, T_Key>>;

export function decodePlacement(raw: unknown): T_Placement | Refusal {
  if (!record(raw) || Object.keys(raw).length > 4096) return refusal;
  const values: Record<string, T_Key> = {};
  for (const key of Object.keys(raw)) {
    if (Object.hasOwn(Object.prototype, key) || !key.isWellFormed() || Array.from(key).length > 200) return refusal;
    const value = decodeKey(raw[key]);
    if (value instanceof Refusal) return refusal;
    values[key] = value;
  }
  return values;
}

export type T_Queries = readonly T_Query[];

export function decodeQueries(raw: unknown): T_Queries | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Query>();
  for (const item of raw) {
    const value = decodeQuery(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Query = { readonly session: T_Key; readonly project: T_MaybeKey };

export function decodeQuery(raw: unknown): T_Query | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "project"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "session")) return refusal;
  const v_session = decodeKey(raw["session"]);
  if (v_session instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "project")) return refusal;
  const v_project = decodeMaybeKey(raw["project"]);
  if (v_project instanceof Refusal) return refusal;
  return { session: v_session, project: v_project };
}

export type T_Setting = string & { readonly [brand]: "FolderViews.Setting" };

export function isSetting(raw: unknown): raw is T_Setting {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 65536;
}
export function makeSetting(raw: unknown): T_Setting | Refusal {
  return isSetting(raw) ? raw : refusal;
}

export function decodeSetting(raw: unknown): T_Setting | Refusal {
  return makeSetting(raw);
}

export type T_Snapshot = { readonly folders: T_Folders; readonly placement: T_Placement };

export function decodeSnapshot(raw: unknown): T_Snapshot | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["folders", "placement"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "folders")) return refusal;
  const v_folders = decodeFolders(raw["folders"]);
  if (v_folders instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "placement")) return refusal;
  const v_placement = decodePlacement(raw["placement"]);
  if (v_placement instanceof Refusal) return refusal;
  return { folders: v_folders, placement: v_placement };
}

export type T_Value = T_Setting | null;

export function decodeValue(raw: unknown): T_Value | Refusal {
  return raw === null ? null : decodeSetting(raw);
}
