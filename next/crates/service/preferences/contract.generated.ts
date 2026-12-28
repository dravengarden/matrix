// Generated from contract.tsp. Do not edit.
export class Refusal {
  readonly refused: true = true;
  readonly field: string;
  readonly rule: string;
  readonly value: unknown;
  constructor(field: string = "", rule: string = "invalid type", value?: unknown) {
    this.field = field;
    this.rule = rule;
    this.value = value;
  }
  at(field: string): Refusal {
    return new Refusal(field + (this.field === "" ? "" : "." + this.field), this.rule, this.value);
  }
}
const refusal = new Refusal();
function record(raw: unknown): raw is Readonly<Record<string, unknown>> {
  return typeof raw === "object" && raw !== null && !Array.isArray(raw)
    && (Object.getPrototypeOf(raw) === Object.prototype || Object.getPrototypeOf(raw) === null);
}

function array(raw: unknown): raw is readonly unknown[] { return Array.isArray(raw); }

declare const brand: unique symbol;

export type T_AgentCatalog = { readonly policies: T_Policies; readonly open: T_Count; readonly enabled: T_Flag };

export function decodeAgentCatalog(raw: unknown): T_AgentCatalog | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["policies", "open", "enabled"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "policies")) return new Refusal("policies", "required");
  const v_policies = decodePolicies(raw["policies"]);
  if (v_policies instanceof Refusal) return v_policies.at("policies");
  if (!Object.hasOwn(raw, "open")) return new Refusal("open", "required");
  const v_open = decodeCount(raw["open"]);
  if (v_open instanceof Refusal) return v_open.at("open");
  if (!Object.hasOwn(raw, "enabled")) return new Refusal("enabled", "required");
  const v_enabled = decodeFlag(raw["enabled"]);
  if (v_enabled instanceof Refusal) return v_enabled.at("enabled");
  return { policies: v_policies, open: v_open, enabled: v_enabled };
}

export type T_AgentPolicy = { readonly provider: T_Id; readonly revision: T_Count; readonly settings?: T_CallDefaults };

export function decodeAgentPolicy(raw: unknown): T_AgentPolicy | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["provider", "revision", "settings"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "provider")) return new Refusal("provider", "required");
  const v_provider = decodeId(raw["provider"]);
  if (v_provider instanceof Refusal) return v_provider.at("provider");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  const v_settings = Object.hasOwn(raw, "settings") ? decodeCallDefaults(raw["settings"]) : undefined;
  if (v_settings instanceof Refusal) return v_settings.at("settings");
  return { provider: v_provider, revision: v_revision, ...(v_settings === undefined ? {} : { settings: v_settings }) };
}

export type T_CallDefaults = { readonly enabled: T_Flag; readonly targets: T_Providers; readonly preferred: T_Id; readonly concurrent: T_Count; readonly per_turn: T_Count };

export function decodeCallDefaults(raw: unknown): T_CallDefaults | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["enabled", "targets", "preferred", "concurrent", "per_turn"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "enabled")) return new Refusal("enabled", "required");
  const v_enabled = decodeFlag(raw["enabled"]);
  if (v_enabled instanceof Refusal) return v_enabled.at("enabled");
  if (!Object.hasOwn(raw, "targets")) return new Refusal("targets", "required");
  const v_targets = decodeProviders(raw["targets"]);
  if (v_targets instanceof Refusal) return v_targets.at("targets");
  if (!Object.hasOwn(raw, "preferred")) return new Refusal("preferred", "required");
  const v_preferred = decodeId(raw["preferred"]);
  if (v_preferred instanceof Refusal) return v_preferred.at("preferred");
  if (!Object.hasOwn(raw, "concurrent")) return new Refusal("concurrent", "required");
  const v_concurrent = decodeCount(raw["concurrent"]);
  if (v_concurrent instanceof Refusal) return v_concurrent.at("concurrent");
  if (!Object.hasOwn(raw, "per_turn")) return new Refusal("per_turn", "required");
  const v_per_turn = decodeCount(raw["per_turn"]);
  if (v_per_turn instanceof Refusal) return v_per_turn.at("per_turn");
  return { enabled: v_enabled, targets: v_targets, preferred: v_preferred, concurrent: v_concurrent, per_turn: v_per_turn };
}

export type T_Contract = { readonly state: T_AgentCatalog; readonly command: T_AgentPolicy };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["state", "command"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeAgentCatalog(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  if (!Object.hasOwn(raw, "command")) return new Refusal("command", "required");
  const v_command = decodeAgentPolicy(raw["command"]);
  if (v_command instanceof Refusal) return v_command.at("command");
  return { state: v_state, command: v_command };
}

export type T_Count = number & { readonly [brand]: "Preferences.Count" };

export function isCount(raw: unknown): raw is T_Count {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeCount(raw: unknown): T_Count | Refusal {
  return isCount(raw) ? raw : new Refusal("", "Count", raw);
}

export function decodeCount(raw: unknown): T_Count | Refusal {
  return makeCount(raw);
}

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_Id = string & { readonly [brand]: "Preferences.Id" };

export function isId(raw: unknown): raw is T_Id {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 128 && "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".includes(c));
}
export function makeId(raw: unknown): T_Id | Refusal {
  return isId(raw) ? raw : new Refusal("", "Id", raw);
}

export function decodeId(raw: unknown): T_Id | Refusal {
  return makeId(raw);
}

export type T_Policies = readonly T_AgentPolicy[];

export function decodePolicies(raw: unknown): T_Policies | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 2) return new Refusal("", "length <= 2", raw.length);
  const values = new Array<T_AgentPolicy>();
  for (const item of raw) {
    const value = decodeAgentPolicy(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Providers = readonly T_Id[];

export function decodeProviders(raw: unknown): T_Providers | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 2) return new Refusal("", "length <= 2", raw.length);
  const values = new Array<T_Id>();
  for (const item of raw) {
    const value = decodeId(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_SessionPolicy = { readonly session: T_Id; readonly provider: T_Id; readonly base: T_Count; readonly revision: T_Count; readonly rules?: T_SessionRules };

export function decodeSessionPolicy(raw: unknown): T_SessionPolicy | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "provider", "base", "revision", "rules"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "provider")) return new Refusal("provider", "required");
  const v_provider = decodeId(raw["provider"]);
  if (v_provider instanceof Refusal) return v_provider.at("provider");
  if (!Object.hasOwn(raw, "base")) return new Refusal("base", "required");
  const v_base = decodeCount(raw["base"]);
  if (v_base instanceof Refusal) return v_base.at("base");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  const v_rules = Object.hasOwn(raw, "rules") ? decodeSessionRules(raw["rules"]) : undefined;
  if (v_rules instanceof Refusal) return v_rules.at("rules");
  return { session: v_session, provider: v_provider, base: v_base, revision: v_revision, ...(v_rules === undefined ? {} : { rules: v_rules }) };
}

export type T_SessionRules = { readonly enabled?: T_Flag; readonly self_calls?: T_Flag; readonly targets?: T_Providers; readonly preferred?: T_Id; readonly per_turn?: T_Count };

export function decodeSessionRules(raw: unknown): T_SessionRules | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["enabled", "self_calls", "targets", "preferred", "per_turn"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_enabled = Object.hasOwn(raw, "enabled") ? decodeFlag(raw["enabled"]) : undefined;
  if (v_enabled instanceof Refusal) return v_enabled.at("enabled");
  const v_self_calls = Object.hasOwn(raw, "self_calls") ? decodeFlag(raw["self_calls"]) : undefined;
  if (v_self_calls instanceof Refusal) return v_self_calls.at("self_calls");
  const v_targets = Object.hasOwn(raw, "targets") ? decodeProviders(raw["targets"]) : undefined;
  if (v_targets instanceof Refusal) return v_targets.at("targets");
  const v_preferred = Object.hasOwn(raw, "preferred") ? decodeId(raw["preferred"]) : undefined;
  if (v_preferred instanceof Refusal) return v_preferred.at("preferred");
  const v_per_turn = Object.hasOwn(raw, "per_turn") ? decodeCount(raw["per_turn"]) : undefined;
  if (v_per_turn instanceof Refusal) return v_per_turn.at("per_turn");
  return { ...(v_enabled === undefined ? {} : { enabled: v_enabled }), ...(v_self_calls === undefined ? {} : { self_calls: v_self_calls }), ...(v_targets === undefined ? {} : { targets: v_targets }), ...(v_preferred === undefined ? {} : { preferred: v_preferred }), ...(v_per_turn === undefined ? {} : { per_turn: v_per_turn }) };
}

export type T_ToolRead = { readonly session: T_Id; readonly change?: T_SessionPolicy };

export function decodeToolRead(raw: unknown): T_ToolRead | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "change"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_change = Object.hasOwn(raw, "change") ? decodeSessionPolicy(raw["change"]) : undefined;
  if (v_change instanceof Refusal) return v_change.at("change");
  return { session: v_session, ...(v_change === undefined ? {} : { change: v_change }) };
}
