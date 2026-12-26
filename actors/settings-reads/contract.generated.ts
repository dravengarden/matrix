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

export type T_About = { readonly tag: T_AboutTag; readonly bindings: T_Bindings; readonly accounts: T_Entries; readonly groups: T_Groups; readonly machines: T_Machines };

export function decodeAbout(raw: unknown): T_About | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "bindings", "accounts", "groups", "machines"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeAboutTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "bindings")) return refusal;
  const v_bindings = decodeBindings(raw["bindings"]);
  if (v_bindings instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "accounts")) return refusal;
  const v_accounts = decodeEntries(raw["accounts"]);
  if (v_accounts instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "groups")) return refusal;
  const v_groups = decodeGroups(raw["groups"]);
  if (v_groups instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "machines")) return refusal;
  const v_machines = decodeMachines(raw["machines"]);
  if (v_machines instanceof Refusal) return refusal;
  return { tag: v_tag, bindings: v_bindings, accounts: v_accounts, groups: v_groups, machines: v_machines };
}

export type T_AboutTag = "about";

export function decodeAboutTag(raw: unknown): T_AboutTag | Refusal {
  return raw === "about" ? raw : refusal;
}

export type T_Answer = T_Choices | T_Providers;

export function decodeAnswer(raw: unknown): T_Answer | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "about": return decodeChoices(raw);
    case "rollover": return decodeProviders(raw);
    default: return refusal;
  }
}

export type T_Binding = { readonly account: T_Label; readonly product?: T_Maybe; readonly order?: T_NullableRank };

export function decodeBinding(raw: unknown): T_Binding | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["account", "product", "order"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "account")) return refusal;
  const v_account = decodeLabel(raw["account"]);
  if (v_account instanceof Refusal) return refusal;
  const v_product = Object.hasOwn(raw, "product") ? decodeMaybe(raw["product"]) : undefined;
  if (v_product instanceof Refusal) return refusal;
  const v_order = Object.hasOwn(raw, "order") ? decodeNullableRank(raw["order"]) : undefined;
  if (v_order instanceof Refusal) return refusal;
  return { account: v_account, ...(v_product === undefined ? {} : { product: v_product }), ...(v_order === undefined ? {} : { order: v_order }) };
}

export type T_Bindings = readonly T_Binding[];

export function decodeBindings(raw: unknown): T_Bindings | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Binding>();
  for (const item of raw) {
    const value = decodeBinding(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Choices = { readonly tag: T_AboutTag; readonly choices: T_Orders };

export function decodeChoices(raw: unknown): T_Choices | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "choices"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeAboutTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "choices")) return refusal;
  const v_choices = decodeOrders(raw["choices"]);
  if (v_choices instanceof Refusal) return refusal;
  return { tag: v_tag, choices: v_choices };
}

export type T_Command = { readonly nowMs: T_Time; readonly facts: T_Facts };

export function decodeCommand(raw: unknown): T_Command | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["nowMs", "facts"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "nowMs")) return refusal;
  const v_nowMs = decodeTime(raw["nowMs"]);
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

export type T_Entries = readonly T_Entry[];

export function decodeEntries(raw: unknown): T_Entries | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Entry>();
  for (const item of raw) {
    const value = decodeEntry(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Entry = { readonly id: T_Label; readonly label: T_Label };

export function decodeEntry(raw: unknown): T_Entry | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "label"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "label")) return refusal;
  const v_label = decodeLabel(raw["label"]);
  if (v_label instanceof Refusal) return refusal;
  return { id: v_id, label: v_label };
}

export type T_Fact = T_About | T_Rollover;

export function decodeFact(raw: unknown): T_Fact | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "about": return decodeAbout(raw);
    case "rollover": return decodeRollover(raw);
    default: return refusal;
  }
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

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_Group = { readonly id: T_Label; readonly identity_id: T_Label; readonly primary_identity_id?: T_Maybe };

export function decodeGroup(raw: unknown): T_Group | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "identity_id", "primary_identity_id"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "identity_id")) return refusal;
  const v_identity_id = decodeLabel(raw["identity_id"]);
  if (v_identity_id instanceof Refusal) return refusal;
  const v_primary_identity_id = Object.hasOwn(raw, "primary_identity_id") ? decodeMaybe(raw["primary_identity_id"]) : undefined;
  if (v_primary_identity_id instanceof Refusal) return refusal;
  return { id: v_id, identity_id: v_identity_id, ...(v_primary_identity_id === undefined ? {} : { primary_identity_id: v_primary_identity_id }) };
}

export type T_Groups = readonly T_Group[];

export function decodeGroups(raw: unknown): T_Groups | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Group>();
  for (const item of raw) {
    const value = decodeGroup(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Label = string & { readonly [brand]: "SettingsReads.Label" };

export function isLabel(raw: unknown): raw is T_Label {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 8192;
}
export function makeLabel(raw: unknown): T_Label | Refusal {
  return isLabel(raw) ? raw : refusal;
}

export function decodeLabel(raw: unknown): T_Label | Refusal {
  return makeLabel(raw);
}

export type T_Machine = { readonly id: T_Label; readonly display_name: T_Label };

export function decodeMachine(raw: unknown): T_Machine | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "display_name"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "display_name")) return refusal;
  const v_display_name = decodeLabel(raw["display_name"]);
  if (v_display_name instanceof Refusal) return refusal;
  return { id: v_id, display_name: v_display_name };
}

export type T_MachineOrder = readonly T_Name[];

export function decodeMachineOrder(raw: unknown): T_MachineOrder | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Name>();
  for (const item of raw) {
    const value = decodeName(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Machines = readonly T_Machine[];

export function decodeMachines(raw: unknown): T_Machines | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Machine>();
  for (const item of raw) {
    const value = decodeMachine(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Maybe = T_Label | null;

export function decodeMaybe(raw: unknown): T_Maybe | Refusal {
  return raw === null ? null : decodeLabel(raw);
}

export type T_Minutes = T_Time | null;

export function decodeMinutes(raw: unknown): T_Minutes | Refusal {
  return raw === null ? null : decodeTime(raw);
}

export type T_Name = { readonly id: T_Label; readonly name: T_Label };

export function decodeName(raw: unknown): T_Name | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "name"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "name")) return refusal;
  const v_name = decodeLabel(raw["name"]);
  if (v_name instanceof Refusal) return refusal;
  return { id: v_id, name: v_name };
}

export type T_NullableRank = T_Rank | null;

export function decodeNullableRank(raw: unknown): T_NullableRank | Refusal {
  return raw === null ? null : decodeRank(raw);
}

export type T_Options = readonly T_Provider[];

export function decodeOptions(raw: unknown): T_Options | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Provider>();
  for (const item of raw) {
    const value = decodeProvider(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Orders = { readonly usage_order: T_UsageOrder; readonly machine_order: T_MachineOrder };

export function decodeOrders(raw: unknown): T_Orders | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["usage_order", "machine_order"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "usage_order")) return refusal;
  const v_usage_order = decodeUsageOrder(raw["usage_order"]);
  if (v_usage_order instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "machine_order")) return refusal;
  const v_machine_order = decodeMachineOrder(raw["machine_order"]);
  if (v_machine_order instanceof Refusal) return refusal;
  return { usage_order: v_usage_order, machine_order: v_machine_order };
}

export type T_Provider = { readonly id: T_Label; readonly name: T_Label; readonly builtin_idle_minutes: T_Minutes; readonly recommended_idle_minutes: T_Minutes; readonly policy_restricted: T_Flag; readonly restriction: T_Maybe; readonly keepalive_independent: T_Flag };

export function decodeProvider(raw: unknown): T_Provider | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "name", "builtin_idle_minutes", "recommended_idle_minutes", "policy_restricted", "restriction", "keepalive_independent"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "name")) return refusal;
  const v_name = decodeLabel(raw["name"]);
  if (v_name instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "builtin_idle_minutes")) return refusal;
  const v_builtin_idle_minutes = decodeMinutes(raw["builtin_idle_minutes"]);
  if (v_builtin_idle_minutes instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "recommended_idle_minutes")) return refusal;
  const v_recommended_idle_minutes = decodeMinutes(raw["recommended_idle_minutes"]);
  if (v_recommended_idle_minutes instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "policy_restricted")) return refusal;
  const v_policy_restricted = decodeFlag(raw["policy_restricted"]);
  if (v_policy_restricted instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "restriction")) return refusal;
  const v_restriction = decodeMaybe(raw["restriction"]);
  if (v_restriction instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "keepalive_independent")) return refusal;
  const v_keepalive_independent = decodeFlag(raw["keepalive_independent"]);
  if (v_keepalive_independent instanceof Refusal) return refusal;
  return { id: v_id, name: v_name, builtin_idle_minutes: v_builtin_idle_minutes, recommended_idle_minutes: v_recommended_idle_minutes, policy_restricted: v_policy_restricted, restriction: v_restriction, keepalive_independent: v_keepalive_independent };
}

export type T_Providers = { readonly tag: T_RolloverTag; readonly providers: T_Options };

export function decodeProviders(raw: unknown): T_Providers | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "providers"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeRolloverTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "providers")) return refusal;
  const v_providers = decodeOptions(raw["providers"]);
  if (v_providers instanceof Refusal) return refusal;
  return { tag: v_tag, providers: v_providers };
}

export type T_Rank = number & { readonly [brand]: "SettingsReads.Rank" };

export function isRank(raw: unknown): raw is T_Rank {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 65535;
}
export function makeRank(raw: unknown): T_Rank | Refusal {
  return isRank(raw) ? raw : refusal;
}

export function decodeRank(raw: unknown): T_Rank | Refusal {
  return makeRank(raw);
}

export type T_Rollover = { readonly tag: T_RolloverTag; readonly entries: T_Sources };

export function decodeRollover(raw: unknown): T_Rollover | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "entries"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeRolloverTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "entries")) return refusal;
  const v_entries = decodeSources(raw["entries"]);
  if (v_entries instanceof Refusal) return refusal;
  return { tag: v_tag, entries: v_entries };
}

export type T_RolloverTag = "rollover";

export function decodeRolloverTag(raw: unknown): T_RolloverTag | Refusal {
  return raw === "rollover" ? raw : refusal;
}

export type T_Source = { readonly id: T_Label; readonly name: T_Label; readonly independent: T_Flag };

export function decodeSource(raw: unknown): T_Source | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "name", "independent"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "name")) return refusal;
  const v_name = decodeLabel(raw["name"]);
  if (v_name instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "independent")) return refusal;
  const v_independent = decodeFlag(raw["independent"]);
  if (v_independent instanceof Refusal) return refusal;
  return { id: v_id, name: v_name, independent: v_independent };
}

export type T_Sources = readonly T_Source[];

export function decodeSources(raw: unknown): T_Sources | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Source>();
  for (const item of raw) {
    const value = decodeSource(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Time = number & { readonly [brand]: "SettingsReads.Time" };

export function isTime(raw: unknown): raw is T_Time {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeTime(raw: unknown): T_Time | Refusal {
  return isTime(raw) ? raw : refusal;
}

export function decodeTime(raw: unknown): T_Time | Refusal {
  return makeTime(raw);
}

export type T_Usage = { readonly id: T_Label; readonly name: T_Label; readonly identity_id?: T_Maybe };

export function decodeUsage(raw: unknown): T_Usage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "name", "identity_id"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "name")) return refusal;
  const v_name = decodeLabel(raw["name"]);
  if (v_name instanceof Refusal) return refusal;
  const v_identity_id = Object.hasOwn(raw, "identity_id") ? decodeMaybe(raw["identity_id"]) : undefined;
  if (v_identity_id instanceof Refusal) return refusal;
  return { id: v_id, name: v_name, ...(v_identity_id === undefined ? {} : { identity_id: v_identity_id }) };
}

export type T_UsageOrder = readonly T_Usage[];

export function decodeUsageOrder(raw: unknown): T_UsageOrder | Refusal {
  if (!array(raw) || raw.length > 8192) return refusal;
  const values = new Array<T_Usage>();
  for (const item of raw) {
    const value = decodeUsage(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}
