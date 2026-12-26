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

export type T_Command = { readonly nowMs: T_Revision; readonly expected_revision: T_Revision; readonly changes: T_Values };

export function decodeCommand(raw: unknown): T_Command | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["nowMs", "expected_revision", "changes"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "nowMs")) return refusal;
  const v_nowMs = decodeRevision(raw["nowMs"]);
  if (v_nowMs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "expected_revision")) return refusal;
  const v_expected_revision = decodeRevision(raw["expected_revision"]);
  if (v_expected_revision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "changes")) return refusal;
  const v_changes = decodeValues(raw["changes"]);
  if (v_changes instanceof Refusal) return refusal;
  return { nowMs: v_nowMs, expected_revision: v_expected_revision, changes: v_changes };
}

export type T_Contract = { readonly state: T_State; readonly command: T_Command };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["state", "command"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeState(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "command")) return refusal;
  const v_command = decodeCommand(raw["command"]);
  if (v_command instanceof Refusal) return refusal;
  return { state: v_state, command: v_command };
}

export type T_Id = string & { readonly [brand]: "Screen.Id" };

export function isId(raw: unknown): raw is T_Id {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 128 && "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_.:".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_.:".includes(c));
}
export function makeId(raw: unknown): T_Id | Refusal {
  return isId(raw) ? raw : refusal;
}

export function decodeId(raw: unknown): T_Id | Refusal {
  return makeId(raw);
}

export type T_Ids = readonly T_Id[];

export function decodeIds(raw: unknown): T_Ids | Refusal {
  if (!array(raw) || raw.length > 256) return refusal;
  const values = new Array<T_Id>();
  for (const item of raw) {
    const value = decodeId(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Revision = number & { readonly [brand]: "Screen.Revision" };

export function isRevision(raw: unknown): raw is T_Revision {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeRevision(raw: unknown): T_Revision | Refusal {
  return isRevision(raw) ? raw : refusal;
}

export function decodeRevision(raw: unknown): T_Revision | Refusal {
  return makeRevision(raw);
}

export type T_Scope = "about";

export function decodeScope(raw: unknown): T_Scope | Refusal {
  return raw === "about" ? raw : refusal;
}

export type T_State = { readonly scope: T_Scope; readonly revision: T_Revision; readonly values: T_Values };

export function decodeState(raw: unknown): T_State | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["scope", "revision", "values"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "scope")) return refusal;
  const v_scope = decodeScope(raw["scope"]);
  if (v_scope instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "revision")) return refusal;
  const v_revision = decodeRevision(raw["revision"]);
  if (v_revision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "values")) return refusal;
  const v_values = decodeValues(raw["values"]);
  if (v_values instanceof Refusal) return refusal;
  return { scope: v_scope, revision: v_revision, values: v_values };
}

export type T_Values = { readonly usage_order?: T_Ids; readonly machine_order?: T_Ids; readonly usage_top_bar_hidden?: T_Ids; readonly usage_windows?: T_Ids };

export function decodeValues(raw: unknown): T_Values | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["usage_order", "machine_order", "usage_top_bar_hidden", "usage_windows"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  const v_usage_order = Object.hasOwn(raw, "usage_order") ? decodeIds(raw["usage_order"]) : undefined;
  if (v_usage_order instanceof Refusal) return refusal;
  const v_machine_order = Object.hasOwn(raw, "machine_order") ? decodeIds(raw["machine_order"]) : undefined;
  if (v_machine_order instanceof Refusal) return refusal;
  const v_usage_top_bar_hidden = Object.hasOwn(raw, "usage_top_bar_hidden") ? decodeIds(raw["usage_top_bar_hidden"]) : undefined;
  if (v_usage_top_bar_hidden instanceof Refusal) return refusal;
  const v_usage_windows = Object.hasOwn(raw, "usage_windows") ? decodeIds(raw["usage_windows"]) : undefined;
  if (v_usage_windows instanceof Refusal) return refusal;
  return { ...(v_usage_order === undefined ? {} : { usage_order: v_usage_order }), ...(v_machine_order === undefined ? {} : { machine_order: v_machine_order }), ...(v_usage_top_bar_hidden === undefined ? {} : { usage_top_bar_hidden: v_usage_top_bar_hidden }), ...(v_usage_windows === undefined ? {} : { usage_windows: v_usage_windows }) };
}
