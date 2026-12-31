import { accounts, challenge } from "./accounts.ts";
import { record } from "../crates/service/contract.generated.ts";
import { decodeSettingsSnapshot, Refusal, type T_LoginView, type T_SettingsSnapshot } from "../crates/service/account/contract.generated.ts";

const SETTINGS_KEYS = [
  "settings_sign_out_all",
  "settings_upgrades",
  "settings_maintenance",
  "settings_observability",
  "settings_evals",
  "settings_security",
  "settings_extension_management",
  "settings_experiments",
  "settings_about",
  "settings_agents",
  "settings_integration",
  "settings_translation",
  "settings_capacity",
  "settings_machines",
  "settings_providers",
  "settings_usage",
  "settings_automations",
] as const;

export function settingsOffers(raw: unknown): Record<string, boolean> {
  const flags = Object.fromEntries(SETTINGS_KEYS.filter(k => record(raw) && raw[k] === true).map(k => [k,true]));
  if (record(raw) && raw["translation_blocks"] === true) flags["settings_translation"] = true;
  return flags;
}

export async function settings(key: keyof T_SettingsSnapshot, signal: AbortSignal): Promise<T_SettingsSnapshot[keyof T_SettingsSnapshot]> {
  if (!SETTINGS_KEYS.some(k => k === "settings_" + key)) throw new Error("Unavailable");
  const response = await fetch("/v1/settings/" + key, { cache: "no-store", redirect: "error", signal });
  if (!response.ok) throw new Error("Unavailable");
  const snapshot = decodeSettingsSnapshot(await response.json());
  if (snapshot instanceof Refusal || snapshot[key] === undefined) throw new Error("Invalid settings");
  return snapshot[key];
}

import { decodeAccountCommand, decodeAccountView, decodeProviderRow } from "../crates/service/account/contract.generated.ts";

// Only direct gestures call this function. Never repeat a command after a cut.
export async function accountActionForPerson(account: unknown, action: unknown, call: import("./service.ts").Call = fetch): Promise<T_LoginView | undefined> {
  const row = decodeProviderRow(account);
  const command = decodeAccountCommand(action);
  if (row instanceof Refusal || command instanceof Refusal) throw new Error("Unavailable");
  switch (command.tag) {
    case "logout":
      if (!row.can_logout || command.generation !== row.generation) throw new Error("Unavailable");
      break;
    case "begin_login":
    case "login_status":
    case "submit_login_code":
    case "cancel_login":
      if (!row.can_login) throw new Error("Unavailable");
      break;
    case "release":
      // Only a hold that this person saw.
      if (row.release?.some((h) => h.id === command.id && h.reason === command.reason) !== true) throw new Error("Unavailable");
      break;
    case "adopt":
    case "brake_seen":
    case "handover":
    case "open":
    case "status":
      throw new Error("Unavailable");
  }
  const path = row.primary ? "/v1/account" : "/v1/account/" + encodeURIComponent(row.label);
  const reply = await call(path, { method: "POST", headers: { "content-type": "application/json", "x-matrix-account": row.label },
    body: JSON.stringify(command), cache: "no-store", redirect: "error", signal: AbortSignal.timeout(15000) });
  if (!reply.ok) throw new Error("Unconfirmed");
  const data = decodeAccountView(await reply.json());
  if (data instanceof Refusal) throw new Error("Unconfirmed");
  if (data.login?.verification_url !== undefined) {
    const [target] = accounts({ accounts: [{ provider: row.provider, scope: row.label, machine: "" }] });
    if (target === undefined || challenge(target.provider, data.login, Date.now()) === undefined) throw new Error("Unconfirmed");
  }
  return data.login;
}
