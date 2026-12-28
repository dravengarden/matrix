import { record } from "../crates/service/contract.generated.ts";
import { decodeSettingsSnapshot, Refusal, type T_SettingsSnapshot } from "../crates/service/account/contract.generated.ts";

const SETTINGS_KEYS = [
  "settings_usage",
] as const;

export function settingsOffers(raw: unknown) {
  return Object.fromEntries(SETTINGS_KEYS.filter(k => record(raw) && raw[k] === true).map(k => [k,true]));
}

export async function settings(key: keyof T_SettingsSnapshot, signal: AbortSignal) {
  if (!SETTINGS_KEYS.some(k => k === "settings_" + key)) throw new Error("Unavailable");
  const response = await fetch("/v1/settings/" + key, { cache: "no-store", redirect: "error", signal });
  if (!response.ok) throw new Error("Unavailable");
  const snapshot = decodeSettingsSnapshot(await response.json());
  if (snapshot instanceof Refusal || snapshot[key] === undefined) throw new Error("Invalid settings");
  return snapshot[key];
}
