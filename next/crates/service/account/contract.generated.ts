// Generated from contract.tsp. Do not edit.
export * from "./contract.part1.generated.ts";
import { Refusal, array, type T_AccountReading, decodeAccountReading, record, refusal, type T_Detail, decodeDetail, type T_CapacityRows, decodeCapacityRows, type T_MachineRows, decodeMachineRows, type T_ProviderRows, decodeProviderRows } from "./contract.part1.generated.ts";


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
