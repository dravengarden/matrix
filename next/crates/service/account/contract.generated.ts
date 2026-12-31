// Generated from contract.tsp. Do not edit.
export * from "./contract.part1.generated.ts";
import { Refusal, record, refusal, type T_Id, decodeId, type T_Flag, decodeFlag, type T_Count, decodeCount, type T_Detail, decodeDetail, array, type T_Holds, decodeHolds, type T_AccountReading, decodeAccountReading, type T_CapacityRows, decodeCapacityRows } from "./contract.part1.generated.ts";


export type T_MachineRow = { readonly machine: T_Id; readonly connected: T_Flag; readonly since_ms: T_Count; readonly version?: T_Detail; readonly generation?: T_Id; readonly maximum?: T_Count; readonly used: T_Count };

export function decodeMachineRow(raw: unknown): T_MachineRow | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["machine", "connected", "since_ms", "version", "generation", "maximum", "used"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "machine")) return new Refusal("machine", "required");
  const v_machine = decodeId(raw["machine"]);
  if (v_machine instanceof Refusal) return v_machine.at("machine");
  if (!Object.hasOwn(raw, "connected")) return new Refusal("connected", "required");
  const v_connected = decodeFlag(raw["connected"]);
  if (v_connected instanceof Refusal) return v_connected.at("connected");
  if (!Object.hasOwn(raw, "since_ms")) return new Refusal("since_ms", "required");
  const v_since_ms = decodeCount(raw["since_ms"]);
  if (v_since_ms instanceof Refusal) return v_since_ms.at("since_ms");
  const v_version = Object.hasOwn(raw, "version") ? decodeDetail(raw["version"]) : undefined;
  if (v_version instanceof Refusal) return v_version.at("version");
  const v_generation = Object.hasOwn(raw, "generation") ? decodeId(raw["generation"]) : undefined;
  if (v_generation instanceof Refusal) return v_generation.at("generation");
  const v_maximum = Object.hasOwn(raw, "maximum") ? decodeCount(raw["maximum"]) : undefined;
  if (v_maximum instanceof Refusal) return v_maximum.at("maximum");
  if (!Object.hasOwn(raw, "used")) return new Refusal("used", "required");
  const v_used = decodeCount(raw["used"]);
  if (v_used instanceof Refusal) return v_used.at("used");
  return { machine: v_machine, connected: v_connected, since_ms: v_since_ms, ...(v_version === undefined ? {} : { version: v_version }), ...(v_generation === undefined ? {} : { generation: v_generation }), ...(v_maximum === undefined ? {} : { maximum: v_maximum }), used: v_used };
}

export type T_MachineRows = readonly T_MachineRow[];

export function decodeMachineRows(raw: unknown): T_MachineRows | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 1024) return new Refusal("", "length <= 1024", raw.length);
  const values = new Array<T_MachineRow>();
  for (const item of raw) {
    const value = decodeMachineRow(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Reasons = readonly T_Detail[];

export function decodeReasons(raw: unknown): T_Reasons | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 1024) return new Refusal("", "length <= 1024", raw.length);
  const values = new Array<T_Detail>();
  for (const item of raw) {
    const value = decodeDetail(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_WaitingMachines = readonly T_Id[];

export function decodeWaitingMachines(raw: unknown): T_WaitingMachines | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 1024) return new Refusal("", "length <= 1024", raw.length);
  const values = new Array<T_Id>();
  for (const item of raw) {
    const value = decodeId(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_SignOut = { readonly waiting?: T_WaitingMachines };

export function decodeSignOut(raw: unknown): T_SignOut | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["waiting"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_waiting = Object.hasOwn(raw, "waiting") ? decodeWaitingMachines(raw["waiting"]) : undefined;
  if (v_waiting instanceof Refusal) return v_waiting.at("waiting");
  return { ...(v_waiting === undefined ? {} : { waiting: v_waiting }) };
}

export type T_ProviderRow = { readonly label: T_Id; readonly provider: T_Id; readonly primary: T_Flag; readonly signed_in: T_Flag; readonly generation: T_Count; readonly holds: T_Reasons; readonly release?: T_Holds; readonly pending: T_Flag; readonly can_login: T_Flag; readonly can_logout: T_Flag; readonly uncertain: T_Flag; readonly sign_out?: T_SignOut };

export function decodeProviderRow(raw: unknown): T_ProviderRow | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["label", "provider", "primary", "signed_in", "generation", "holds", "release", "pending", "can_login", "can_logout", "uncertain", "sign_out"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "label")) return new Refusal("label", "required");
  const v_label = decodeId(raw["label"]);
  if (v_label instanceof Refusal) return v_label.at("label");
  if (!Object.hasOwn(raw, "provider")) return new Refusal("provider", "required");
  const v_provider = decodeId(raw["provider"]);
  if (v_provider instanceof Refusal) return v_provider.at("provider");
  if (!Object.hasOwn(raw, "primary")) return new Refusal("primary", "required");
  const v_primary = decodeFlag(raw["primary"]);
  if (v_primary instanceof Refusal) return v_primary.at("primary");
  if (!Object.hasOwn(raw, "signed_in")) return new Refusal("signed_in", "required");
  const v_signed_in = decodeFlag(raw["signed_in"]);
  if (v_signed_in instanceof Refusal) return v_signed_in.at("signed_in");
  if (!Object.hasOwn(raw, "generation")) return new Refusal("generation", "required");
  const v_generation = decodeCount(raw["generation"]);
  if (v_generation instanceof Refusal) return v_generation.at("generation");
  if (!Object.hasOwn(raw, "holds")) return new Refusal("holds", "required");
  const v_holds = decodeReasons(raw["holds"]);
  if (v_holds instanceof Refusal) return v_holds.at("holds");
  const v_release = Object.hasOwn(raw, "release") ? decodeHolds(raw["release"]) : undefined;
  if (v_release instanceof Refusal) return v_release.at("release");
  if (!Object.hasOwn(raw, "pending")) return new Refusal("pending", "required");
  const v_pending = decodeFlag(raw["pending"]);
  if (v_pending instanceof Refusal) return v_pending.at("pending");
  if (!Object.hasOwn(raw, "can_login")) return new Refusal("can_login", "required");
  const v_can_login = decodeFlag(raw["can_login"]);
  if (v_can_login instanceof Refusal) return v_can_login.at("can_login");
  if (!Object.hasOwn(raw, "can_logout")) return new Refusal("can_logout", "required");
  const v_can_logout = decodeFlag(raw["can_logout"]);
  if (v_can_logout instanceof Refusal) return v_can_logout.at("can_logout");
  if (!Object.hasOwn(raw, "uncertain")) return new Refusal("uncertain", "required");
  const v_uncertain = decodeFlag(raw["uncertain"]);
  if (v_uncertain instanceof Refusal) return v_uncertain.at("uncertain");
  const v_sign_out = Object.hasOwn(raw, "sign_out") ? decodeSignOut(raw["sign_out"]) : undefined;
  if (v_sign_out instanceof Refusal) return v_sign_out.at("sign_out");
  return { label: v_label, provider: v_provider, primary: v_primary, signed_in: v_signed_in, generation: v_generation, holds: v_holds, ...(v_release === undefined ? {} : { release: v_release }), pending: v_pending, can_login: v_can_login, can_logout: v_can_logout, uncertain: v_uncertain, ...(v_sign_out === undefined ? {} : { sign_out: v_sign_out }) };
}

export type T_ProviderRows = readonly T_ProviderRow[];

export function decodeProviderRows(raw: unknown): T_ProviderRows | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 1024) return new Refusal("", "length <= 1024", raw.length);
  const values = new Array<T_ProviderRow>();
  for (const item of raw) {
    const value = decodeProviderRow(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Readings = readonly T_AccountReading[];

export function decodeReadings(raw: unknown): T_Readings | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 1024) return new Refusal("", "length <= 1024", raw.length);
  const values = new Array<T_AccountReading>();
  for (const item of raw) {
    const value = decodeAccountReading(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_SettingsSnapshot = { readonly about?: T_Detail; readonly capacity?: T_CapacityRows; readonly machines?: T_MachineRows; readonly providers?: T_ProviderRows; readonly usage?: T_Readings };

export function decodeSettingsSnapshot(raw: unknown): T_SettingsSnapshot | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["about", "capacity", "machines", "providers", "usage"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_about = Object.hasOwn(raw, "about") ? decodeDetail(raw["about"]) : undefined;
  if (v_about instanceof Refusal) return v_about.at("about");
  const v_capacity = Object.hasOwn(raw, "capacity") ? decodeCapacityRows(raw["capacity"]) : undefined;
  if (v_capacity instanceof Refusal) return v_capacity.at("capacity");
  const v_machines = Object.hasOwn(raw, "machines") ? decodeMachineRows(raw["machines"]) : undefined;
  if (v_machines instanceof Refusal) return v_machines.at("machines");
  const v_providers = Object.hasOwn(raw, "providers") ? decodeProviderRows(raw["providers"]) : undefined;
  if (v_providers instanceof Refusal) return v_providers.at("providers");
  const v_usage = Object.hasOwn(raw, "usage") ? decodeReadings(raw["usage"]) : undefined;
  if (v_usage instanceof Refusal) return v_usage.at("usage");
  return { ...(v_about === undefined ? {} : { about: v_about }), ...(v_capacity === undefined ? {} : { capacity: v_capacity }), ...(v_machines === undefined ? {} : { machines: v_machines }), ...(v_providers === undefined ? {} : { providers: v_providers }), ...(v_usage === undefined ? {} : { usage: v_usage }) };
}
