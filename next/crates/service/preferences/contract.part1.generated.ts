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
export const refusal: Refusal = new Refusal();
export function record(raw: unknown): raw is Readonly<Record<string, unknown>> {
  return typeof raw === "object" && raw !== null && !Array.isArray(raw)
    && (Object.getPrototypeOf(raw) === Object.prototype || Object.getPrototypeOf(raw) === null);
}

export function array(raw: unknown): raw is readonly unknown[] { return Array.isArray(raw); }

export declare const brand: unique symbol;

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

export type T_CallDefaults = { readonly codex_preset?: T_Id; readonly antigravity_preset?: T_Id; readonly enabled: T_Flag; readonly targets: T_Providers; readonly preferred: T_Id; readonly concurrent: T_Count; readonly per_turn: T_Count };

export function decodeCallDefaults(raw: unknown): T_CallDefaults | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["codex_preset", "antigravity_preset", "enabled", "targets", "preferred", "concurrent", "per_turn"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_codex_preset = Object.hasOwn(raw, "codex_preset") ? decodeId(raw["codex_preset"]) : undefined;
  if (v_codex_preset instanceof Refusal) return v_codex_preset.at("codex_preset");
  const v_antigravity_preset = Object.hasOwn(raw, "antigravity_preset") ? decodeId(raw["antigravity_preset"]) : undefined;
  if (v_antigravity_preset instanceof Refusal) return v_antigravity_preset.at("antigravity_preset");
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
  return { ...(v_codex_preset === undefined ? {} : { codex_preset: v_codex_preset }), ...(v_antigravity_preset === undefined ? {} : { antigravity_preset: v_antigravity_preset }), enabled: v_enabled, targets: v_targets, preferred: v_preferred, concurrent: v_concurrent, per_turn: v_per_turn };
}

export type T_AgentPolicy = { readonly memory_tools?: T_Flag; readonly memory_recall?: T_Flag; readonly provider: T_Id; readonly revision: T_Count; readonly settings?: T_CallDefaults };

export function decodeAgentPolicy(raw: unknown): T_AgentPolicy | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["memory_tools", "memory_recall", "provider", "revision", "settings"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_memory_tools = Object.hasOwn(raw, "memory_tools") ? decodeFlag(raw["memory_tools"]) : undefined;
  if (v_memory_tools instanceof Refusal) return v_memory_tools.at("memory_tools");
  const v_memory_recall = Object.hasOwn(raw, "memory_recall") ? decodeFlag(raw["memory_recall"]) : undefined;
  if (v_memory_recall instanceof Refusal) return v_memory_recall.at("memory_recall");
  if (!Object.hasOwn(raw, "provider")) return new Refusal("provider", "required");
  const v_provider = decodeId(raw["provider"]);
  if (v_provider instanceof Refusal) return v_provider.at("provider");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  const v_settings = Object.hasOwn(raw, "settings") ? decodeCallDefaults(raw["settings"]) : undefined;
  if (v_settings instanceof Refusal) return v_settings.at("settings");
  return { ...(v_memory_tools === undefined ? {} : { memory_tools: v_memory_tools }), ...(v_memory_recall === undefined ? {} : { memory_recall: v_memory_recall }), provider: v_provider, revision: v_revision, ...(v_settings === undefined ? {} : { settings: v_settings }) };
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

export type T_Source = string & { readonly [brand]: "Preferences.Source" };

export function isSource(raw: unknown): raw is T_Source {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 65536;
}
export function makeSource(raw: unknown): T_Source | Refusal {
  return isSource(raw) ? raw : new Refusal("", "Source", raw);
}

export function decodeSource(raw: unknown): T_Source | Refusal {
  return makeSource(raw);
}

export type T_BlockInput = { readonly id: T_Id; readonly block_hash: T_Id; readonly en_markdown: T_Source };

export function decodeBlockInput(raw: unknown): T_BlockInput | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "block_hash", "en_markdown"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "block_hash")) return new Refusal("block_hash", "required");
  const v_block_hash = decodeId(raw["block_hash"]);
  if (v_block_hash instanceof Refusal) return v_block_hash.at("block_hash");
  if (!Object.hasOwn(raw, "en_markdown")) return new Refusal("en_markdown", "required");
  const v_en_markdown = decodeSource(raw["en_markdown"]);
  if (v_en_markdown instanceof Refusal) return v_en_markdown.at("en_markdown");
  return { id: v_id, block_hash: v_block_hash, en_markdown: v_en_markdown };
}

export type T_Description = string & { readonly [brand]: "Preferences.Description" };

export function isDescription(raw: unknown): raw is T_Description {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 256;
}
export function makeDescription(raw: unknown): T_Description | Refusal {
  return isDescription(raw) ? raw : new Refusal("", "Description", raw);
}

export function decodeDescription(raw: unknown): T_Description | Refusal {
  return makeDescription(raw);
}

export type T_BlockResult = { readonly id: T_Id; readonly block_hash: T_Id; readonly status: T_Id; readonly translated_md?: T_Source; readonly unverified_reason?: T_Description };

export function decodeBlockResult(raw: unknown): T_BlockResult | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "block_hash", "status", "translated_md", "unverified_reason"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "block_hash")) return new Refusal("block_hash", "required");
  const v_block_hash = decodeId(raw["block_hash"]);
  if (v_block_hash instanceof Refusal) return v_block_hash.at("block_hash");
  if (!Object.hasOwn(raw, "status")) return new Refusal("status", "required");
  const v_status = decodeId(raw["status"]);
  if (v_status instanceof Refusal) return v_status.at("status");
  const v_translated_md = Object.hasOwn(raw, "translated_md") ? decodeSource(raw["translated_md"]) : undefined;
  if (v_translated_md instanceof Refusal) return v_translated_md.at("translated_md");
  const v_unverified_reason = Object.hasOwn(raw, "unverified_reason") ? decodeDescription(raw["unverified_reason"]) : undefined;
  if (v_unverified_reason instanceof Refusal) return v_unverified_reason.at("unverified_reason");
  return { id: v_id, block_hash: v_block_hash, status: v_status, ...(v_translated_md === undefined ? {} : { translated_md: v_translated_md }), ...(v_unverified_reason === undefined ? {} : { unverified_reason: v_unverified_reason }) };
}

export type T_BlockResults = readonly T_BlockResult[];

export function decodeBlockResults(raw: unknown): T_BlockResults | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 512) return new Refusal("", "length <= 512", raw.length);
  const values = new Array<T_BlockResult>();
  for (const item of raw) {
    const value = decodeBlockResult(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_EffortName = string & { readonly [brand]: "Preferences.EffortName" };

export function isEffortName(raw: unknown): raw is T_EffortName {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 16;
}
export function makeEffortName(raw: unknown): T_EffortName | Refusal {
  return isEffortName(raw) ? raw : new Refusal("", "EffortName", raw);
}

export function decodeEffortName(raw: unknown): T_EffortName | Refusal {
  return makeEffortName(raw);
}

export type T_Candidate = { readonly provider: T_Id; readonly family: T_Id; readonly effort: T_EffortName };

export function decodeCandidate(raw: unknown): T_Candidate | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["provider", "family", "effort"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "provider")) return new Refusal("provider", "required");
  const v_provider = decodeId(raw["provider"]);
  if (v_provider instanceof Refusal) return v_provider.at("provider");
  if (!Object.hasOwn(raw, "family")) return new Refusal("family", "required");
  const v_family = decodeId(raw["family"]);
  if (v_family instanceof Refusal) return v_family.at("family");
  if (!Object.hasOwn(raw, "effort")) return new Refusal("effort", "required");
  const v_effort = decodeEffortName(raw["effort"]);
  if (v_effort instanceof Refusal) return v_effort.at("effort");
  return { provider: v_provider, family: v_family, effort: v_effort };
}

export type T_Candidates = readonly T_Candidate[];

export function decodeCandidates(raw: unknown): T_Candidates | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 6) return new Refusal("", "length <= 6", raw.length);
  const values = new Array<T_Candidate>();
  for (const item of raw) {
    const value = decodeCandidate(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Tiers = { readonly routine: T_Candidates; readonly high: T_Candidates; readonly design: T_Candidates; readonly analysis: T_Candidates };

export function decodeTiers(raw: unknown): T_Tiers | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["routine", "high", "design", "analysis"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "routine")) return new Refusal("routine", "required");
  const v_routine = decodeCandidates(raw["routine"]);
  if (v_routine instanceof Refusal) return v_routine.at("routine");
  if (!Object.hasOwn(raw, "high")) return new Refusal("high", "required");
  const v_high = decodeCandidates(raw["high"]);
  if (v_high instanceof Refusal) return v_high.at("high");
  if (!Object.hasOwn(raw, "design")) return new Refusal("design", "required");
  const v_design = decodeCandidates(raw["design"]);
  if (v_design instanceof Refusal) return v_design.at("design");
  if (!Object.hasOwn(raw, "analysis")) return new Refusal("analysis", "required");
  const v_analysis = decodeCandidates(raw["analysis"]);
  if (v_analysis instanceof Refusal) return v_analysis.at("analysis");
  return { routine: v_routine, high: v_high, design: v_design, analysis: v_analysis };
}

export type T_Percent = number & { readonly [brand]: "Preferences.Percent" };

export function isPercent(raw: unknown): raw is T_Percent {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 100;
}
export function makePercent(raw: unknown): T_Percent | Refusal {
  return isPercent(raw) ? raw : new Refusal("", "Percent", raw);
}

export function decodePercent(raw: unknown): T_Percent | Refusal {
  return makePercent(raw);
}

export type T_Conserve = { readonly routine: T_Candidates };

export function decodeConserve(raw: unknown): T_Conserve | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["routine"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "routine")) return new Refusal("routine", "required");
  const v_routine = decodeCandidates(raw["routine"]);
  if (v_routine instanceof Refusal) return v_routine.at("routine");
  return { routine: v_routine };
}

export type T_RoundLimit = number & { readonly [brand]: "Preferences.RoundLimit" };

export function isRoundLimit(raw: unknown): raw is T_RoundLimit {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 1 && raw <= 3;
}
export function makeRoundLimit(raw: unknown): T_RoundLimit | Refusal {
  return isRoundLimit(raw) ? raw : new Refusal("", "RoundLimit", raw);
}

export function decodeRoundLimit(raw: unknown): T_RoundLimit | Refusal {
  return makeRoundLimit(raw);
}

export type T_Rounds = { readonly high_max: T_RoundLimit };

export function decodeRounds(raw: unknown): T_Rounds | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["high_max"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "high_max")) return new Refusal("high_max", "required");
  const v_high_max = decodeRoundLimit(raw["high_max"]);
  if (v_high_max instanceof Refusal) return v_high_max.at("high_max");
  return { high_max: v_high_max };
}

export type T_Slug = string & { readonly [brand]: "Preferences.Slug" };

export function isSlug(raw: unknown): raw is T_Slug {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 36 && "abcdefghijklmnopqrstuvwxyz0123456789_-".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "abcdefghijklmnopqrstuvwxyz0123456789_-".includes(c));
}
export function makeSlug(raw: unknown): T_Slug | Refusal {
  return isSlug(raw) ? raw : new Refusal("", "Slug", raw);
}

export function decodeSlug(raw: unknown): T_Slug | Refusal {
  return makeSlug(raw);
}

export type T_Slugs = readonly T_Slug[];

export function decodeSlugs(raw: unknown): T_Slugs | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 12) return new Refusal("", "length <= 12", raw.length);
  const values = new Array<T_Slug>();
  for (const item of raw) {
    const value = decodeSlug(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Review = { readonly tiers: T_Tiers; readonly quota_conserve_threshold_percent: T_Percent; readonly quota_conserve_tiers: T_Conserve; readonly avoid_same_family: T_Flag; readonly explicit_only: T_Candidates; readonly availability_fallback_order: T_Providers; readonly rounds: T_Rounds; readonly default_skip_categories: T_Slugs; readonly default_high_risk_areas: T_Slugs };

export function decodeReview(raw: unknown): T_Review | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tiers", "quota_conserve_threshold_percent", "quota_conserve_tiers", "avoid_same_family", "explicit_only", "availability_fallback_order", "rounds", "default_skip_categories", "default_high_risk_areas"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tiers")) return new Refusal("tiers", "required");
  const v_tiers = decodeTiers(raw["tiers"]);
  if (v_tiers instanceof Refusal) return v_tiers.at("tiers");
  if (!Object.hasOwn(raw, "quota_conserve_threshold_percent")) return new Refusal("quota_conserve_threshold_percent", "required");
  const v_quota_conserve_threshold_percent = decodePercent(raw["quota_conserve_threshold_percent"]);
  if (v_quota_conserve_threshold_percent instanceof Refusal) return v_quota_conserve_threshold_percent.at("quota_conserve_threshold_percent");
  if (!Object.hasOwn(raw, "quota_conserve_tiers")) return new Refusal("quota_conserve_tiers", "required");
  const v_quota_conserve_tiers = decodeConserve(raw["quota_conserve_tiers"]);
  if (v_quota_conserve_tiers instanceof Refusal) return v_quota_conserve_tiers.at("quota_conserve_tiers");
  if (!Object.hasOwn(raw, "avoid_same_family")) return new Refusal("avoid_same_family", "required");
  const v_avoid_same_family = decodeFlag(raw["avoid_same_family"]);
  if (v_avoid_same_family instanceof Refusal) return v_avoid_same_family.at("avoid_same_family");
  if (!Object.hasOwn(raw, "explicit_only")) return new Refusal("explicit_only", "required");
  const v_explicit_only = decodeCandidates(raw["explicit_only"]);
  if (v_explicit_only instanceof Refusal) return v_explicit_only.at("explicit_only");
  if (!Object.hasOwn(raw, "availability_fallback_order")) return new Refusal("availability_fallback_order", "required");
  const v_availability_fallback_order = decodeProviders(raw["availability_fallback_order"]);
  if (v_availability_fallback_order instanceof Refusal) return v_availability_fallback_order.at("availability_fallback_order");
  if (!Object.hasOwn(raw, "rounds")) return new Refusal("rounds", "required");
  const v_rounds = decodeRounds(raw["rounds"]);
  if (v_rounds instanceof Refusal) return v_rounds.at("rounds");
  if (!Object.hasOwn(raw, "default_skip_categories")) return new Refusal("default_skip_categories", "required");
  const v_default_skip_categories = decodeSlugs(raw["default_skip_categories"]);
  if (v_default_skip_categories instanceof Refusal) return v_default_skip_categories.at("default_skip_categories");
  if (!Object.hasOwn(raw, "default_high_risk_areas")) return new Refusal("default_high_risk_areas", "required");
  const v_default_high_risk_areas = decodeSlugs(raw["default_high_risk_areas"]);
  if (v_default_high_risk_areas instanceof Refusal) return v_default_high_risk_areas.at("default_high_risk_areas");
  return { tiers: v_tiers, quota_conserve_threshold_percent: v_quota_conserve_threshold_percent, quota_conserve_tiers: v_quota_conserve_tiers, avoid_same_family: v_avoid_same_family, explicit_only: v_explicit_only, availability_fallback_order: v_availability_fallback_order, rounds: v_rounds, default_skip_categories: v_default_skip_categories, default_high_risk_areas: v_default_high_risk_areas };
}

export type T_Executors = { readonly simple: T_Candidates; readonly standard: T_Candidates; readonly complex: T_Candidates };

export function decodeExecutors(raw: unknown): T_Executors | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["simple", "standard", "complex"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "simple")) return new Refusal("simple", "required");
  const v_simple = decodeCandidates(raw["simple"]);
  if (v_simple instanceof Refusal) return v_simple.at("simple");
  if (!Object.hasOwn(raw, "standard")) return new Refusal("standard", "required");
  const v_standard = decodeCandidates(raw["standard"]);
  if (v_standard instanceof Refusal) return v_standard.at("standard");
  if (!Object.hasOwn(raw, "complex")) return new Refusal("complex", "required");
  const v_complex = decodeCandidates(raw["complex"]);
  if (v_complex instanceof Refusal) return v_complex.at("complex");
  return { simple: v_simple, standard: v_standard, complex: v_complex };
}

export type T_Parallel = number & { readonly [brand]: "Preferences.Parallel" };

export function isParallel(raw: unknown): raw is T_Parallel {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 1 && raw <= 12;
}
export function makeParallel(raw: unknown): T_Parallel | Refusal {
  return isParallel(raw) ? raw : new Refusal("", "Parallel", raw);
}

export function decodeParallel(raw: unknown): T_Parallel | Refusal {
  return makeParallel(raw);
}

export type T_Delegation = { readonly executors: T_Executors; readonly explicit_only: T_Candidates; readonly keep_in_planner: T_Slugs; readonly quota_min_remaining_percent: T_Percent; readonly default_max_parallel: T_Parallel; readonly availability_fallback: T_Id; readonly post_delivery_review: T_Id };

export function decodeDelegation(raw: unknown): T_Delegation | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["executors", "explicit_only", "keep_in_planner", "quota_min_remaining_percent", "default_max_parallel", "availability_fallback", "post_delivery_review"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "executors")) return new Refusal("executors", "required");
  const v_executors = decodeExecutors(raw["executors"]);
  if (v_executors instanceof Refusal) return v_executors.at("executors");
  if (!Object.hasOwn(raw, "explicit_only")) return new Refusal("explicit_only", "required");
  const v_explicit_only = decodeCandidates(raw["explicit_only"]);
  if (v_explicit_only instanceof Refusal) return v_explicit_only.at("explicit_only");
  if (!Object.hasOwn(raw, "keep_in_planner")) return new Refusal("keep_in_planner", "required");
  const v_keep_in_planner = decodeSlugs(raw["keep_in_planner"]);
  if (v_keep_in_planner instanceof Refusal) return v_keep_in_planner.at("keep_in_planner");
  if (!Object.hasOwn(raw, "quota_min_remaining_percent")) return new Refusal("quota_min_remaining_percent", "required");
  const v_quota_min_remaining_percent = decodePercent(raw["quota_min_remaining_percent"]);
  if (v_quota_min_remaining_percent instanceof Refusal) return v_quota_min_remaining_percent.at("quota_min_remaining_percent");
  if (!Object.hasOwn(raw, "default_max_parallel")) return new Refusal("default_max_parallel", "required");
  const v_default_max_parallel = decodeParallel(raw["default_max_parallel"]);
  if (v_default_max_parallel instanceof Refusal) return v_default_max_parallel.at("default_max_parallel");
  if (!Object.hasOwn(raw, "availability_fallback")) return new Refusal("availability_fallback", "required");
  const v_availability_fallback = decodeId(raw["availability_fallback"]);
  if (v_availability_fallback instanceof Refusal) return v_availability_fallback.at("availability_fallback");
  if (!Object.hasOwn(raw, "post_delivery_review")) return new Refusal("post_delivery_review", "required");
  const v_post_delivery_review = decodeId(raw["post_delivery_review"]);
  if (v_post_delivery_review instanceof Refusal) return v_post_delivery_review.at("post_delivery_review");
  return { executors: v_executors, explicit_only: v_explicit_only, keep_in_planner: v_keep_in_planner, quota_min_remaining_percent: v_quota_min_remaining_percent, default_max_parallel: v_default_max_parallel, availability_fallback: v_availability_fallback, post_delivery_review: v_post_delivery_review };
}

export type T_Configs = { readonly review: T_Review; readonly delegation: T_Delegation };

export function decodeConfigs(raw: unknown): T_Configs | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["review", "delegation"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "review")) return new Refusal("review", "required");
  const v_review = decodeReview(raw["review"]);
  if (v_review instanceof Refusal) return v_review.at("review");
  if (!Object.hasOwn(raw, "delegation")) return new Refusal("delegation", "required");
  const v_delegation = decodeDelegation(raw["delegation"]);
  if (v_delegation instanceof Refusal) return v_delegation.at("delegation");
  return { review: v_review, delegation: v_delegation };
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

export type T_Digest = string & { readonly [brand]: "Preferences.Digest" };

export function isDigest(raw: unknown): raw is T_Digest {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 80;
}
export function makeDigest(raw: unknown): T_Digest | Refusal {
  return isDigest(raw) ? raw : new Refusal("", "Digest", raw);
}

export function decodeDigest(raw: unknown): T_Digest | Refusal {
  return makeDigest(raw);
}

export type T_Markdown = string & { readonly [brand]: "Preferences.Markdown" };

export function isMarkdown(raw: unknown): raw is T_Markdown {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 4096;
}
export function makeMarkdown(raw: unknown): T_Markdown | Refusal {
  return isMarkdown(raw) ? raw : new Refusal("", "Markdown", raw);
}

export function decodeMarkdown(raw: unknown): T_Markdown | Refusal {
  return makeMarkdown(raw);
}

export type T_Skill = { readonly id: T_Id; readonly description: T_Description; readonly config_group: T_Id; readonly digest: T_Digest; readonly skill_md: T_Markdown };

export function decodeSkill(raw: unknown): T_Skill | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "description", "config_group", "digest", "skill_md"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "description")) return new Refusal("description", "required");
  const v_description = decodeDescription(raw["description"]);
  if (v_description instanceof Refusal) return v_description.at("description");
  if (!Object.hasOwn(raw, "config_group")) return new Refusal("config_group", "required");
  const v_config_group = decodeId(raw["config_group"]);
  if (v_config_group instanceof Refusal) return v_config_group.at("config_group");
  if (!Object.hasOwn(raw, "digest")) return new Refusal("digest", "required");
  const v_digest = decodeDigest(raw["digest"]);
  if (v_digest instanceof Refusal) return v_digest.at("digest");
  if (!Object.hasOwn(raw, "skill_md")) return new Refusal("skill_md", "required");
  const v_skill_md = decodeMarkdown(raw["skill_md"]);
  if (v_skill_md instanceof Refusal) return v_skill_md.at("skill_md");
  return { id: v_id, description: v_description, config_group: v_config_group, digest: v_digest, skill_md: v_skill_md };
}

export type T_Directory = readonly T_Skill[];

export function decodeDirectory(raw: unknown): T_Directory | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 8) return new Refusal("", "length <= 8", raw.length);
  const values = new Array<T_Skill>();
  for (const item of raw) {
    const value = decodeSkill(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_DocumentReply = { readonly provider_model: T_Description; readonly degraded_reason?: T_Id; readonly degraded_message?: T_Description; readonly results: T_BlockResults };

export function decodeDocumentReply(raw: unknown): T_DocumentReply | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["provider_model", "degraded_reason", "degraded_message", "results"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "provider_model")) return new Refusal("provider_model", "required");
  const v_provider_model = decodeDescription(raw["provider_model"]);
  if (v_provider_model instanceof Refusal) return v_provider_model.at("provider_model");
  const v_degraded_reason = Object.hasOwn(raw, "degraded_reason") ? decodeId(raw["degraded_reason"]) : undefined;
  if (v_degraded_reason instanceof Refusal) return v_degraded_reason.at("degraded_reason");
  const v_degraded_message = Object.hasOwn(raw, "degraded_message") ? decodeDescription(raw["degraded_message"]) : undefined;
  if (v_degraded_message instanceof Refusal) return v_degraded_message.at("degraded_message");
  if (!Object.hasOwn(raw, "results")) return new Refusal("results", "required");
  const v_results = decodeBlockResults(raw["results"]);
  if (v_results instanceof Refusal) return v_results.at("results");
  return { provider_model: v_provider_model, ...(v_degraded_reason === undefined ? {} : { degraded_reason: v_degraded_reason }), ...(v_degraded_message === undefined ? {} : { degraded_message: v_degraded_message }), results: v_results };
}

export type T_SourceBlocks = readonly T_BlockInput[];

export function decodeSourceBlocks(raw: unknown): T_SourceBlocks | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 512) return new Refusal("", "length <= 512", raw.length);
  const values = new Array<T_BlockInput>();
  for (const item of raw) {
    const value = decodeBlockInput(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Documents = { readonly retry?: T_Id; readonly target_lang: T_Id; readonly blocks: T_SourceBlocks };

export function decodeDocuments(raw: unknown): T_Documents | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["retry", "target_lang", "blocks"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_retry = Object.hasOwn(raw, "retry") ? decodeId(raw["retry"]) : undefined;
  if (v_retry instanceof Refusal) return v_retry.at("retry");
  if (!Object.hasOwn(raw, "target_lang")) return new Refusal("target_lang", "required");
  const v_target_lang = decodeId(raw["target_lang"]);
  if (v_target_lang instanceof Refusal) return v_target_lang.at("target_lang");
  if (!Object.hasOwn(raw, "blocks")) return new Refusal("blocks", "required");
  const v_blocks = decodeSourceBlocks(raw["blocks"]);
  if (v_blocks instanceof Refusal) return v_blocks.at("blocks");
  return { ...(v_retry === undefined ? {} : { retry: v_retry }), target_lang: v_target_lang, blocks: v_blocks };
}

export type T_Reader = { readonly enabled: T_Flag; readonly default_mode: T_Id; readonly target_lang: T_Id; readonly reasoning_effort: T_Id; readonly model_name: T_Id };

export function decodeReader(raw: unknown): T_Reader | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["enabled", "default_mode", "target_lang", "reasoning_effort", "model_name"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "enabled")) return new Refusal("enabled", "required");
  const v_enabled = decodeFlag(raw["enabled"]);
  if (v_enabled instanceof Refusal) return v_enabled.at("enabled");
  if (!Object.hasOwn(raw, "default_mode")) return new Refusal("default_mode", "required");
  const v_default_mode = decodeId(raw["default_mode"]);
  if (v_default_mode instanceof Refusal) return v_default_mode.at("default_mode");
  if (!Object.hasOwn(raw, "target_lang")) return new Refusal("target_lang", "required");
  const v_target_lang = decodeId(raw["target_lang"]);
  if (v_target_lang instanceof Refusal) return v_target_lang.at("target_lang");
  if (!Object.hasOwn(raw, "reasoning_effort")) return new Refusal("reasoning_effort", "required");
  const v_reasoning_effort = decodeId(raw["reasoning_effort"]);
  if (v_reasoning_effort instanceof Refusal) return v_reasoning_effort.at("reasoning_effort");
  if (!Object.hasOwn(raw, "model_name")) return new Refusal("model_name", "required");
  const v_model_name = decodeId(raw["model_name"]);
  if (v_model_name instanceof Refusal) return v_model_name.at("model_name");
  return { enabled: v_enabled, default_mode: v_default_mode, target_lang: v_target_lang, reasoning_effort: v_reasoning_effort, model_name: v_model_name };
}

export type T_ReaderView = { readonly dataset: T_Id; readonly revision: T_Count; readonly values: T_Reader; readonly route_hash: T_Id; readonly daily_tokens_used: T_Count; readonly daily_token_budget: T_Count; readonly total_rows: T_Count; readonly total_bytes: T_Count; readonly deleted_rows?: T_Count };

export function decodeReaderView(raw: unknown): T_ReaderView | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["dataset", "revision", "values", "route_hash", "daily_tokens_used", "daily_token_budget", "total_rows", "total_bytes", "deleted_rows"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "dataset")) return new Refusal("dataset", "required");
  const v_dataset = decodeId(raw["dataset"]);
  if (v_dataset instanceof Refusal) return v_dataset.at("dataset");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  if (!Object.hasOwn(raw, "values")) return new Refusal("values", "required");
  const v_values = decodeReader(raw["values"]);
  if (v_values instanceof Refusal) return v_values.at("values");
  if (!Object.hasOwn(raw, "route_hash")) return new Refusal("route_hash", "required");
  const v_route_hash = decodeId(raw["route_hash"]);
  if (v_route_hash instanceof Refusal) return v_route_hash.at("route_hash");
  if (!Object.hasOwn(raw, "daily_tokens_used")) return new Refusal("daily_tokens_used", "required");
  const v_daily_tokens_used = decodeCount(raw["daily_tokens_used"]);
  if (v_daily_tokens_used instanceof Refusal) return v_daily_tokens_used.at("daily_tokens_used");
  if (!Object.hasOwn(raw, "daily_token_budget")) return new Refusal("daily_token_budget", "required");
  const v_daily_token_budget = decodeCount(raw["daily_token_budget"]);
  if (v_daily_token_budget instanceof Refusal) return v_daily_token_budget.at("daily_token_budget");
  if (!Object.hasOwn(raw, "total_rows")) return new Refusal("total_rows", "required");
  const v_total_rows = decodeCount(raw["total_rows"]);
  if (v_total_rows instanceof Refusal) return v_total_rows.at("total_rows");
  if (!Object.hasOwn(raw, "total_bytes")) return new Refusal("total_bytes", "required");
  const v_total_bytes = decodeCount(raw["total_bytes"]);
  if (v_total_bytes instanceof Refusal) return v_total_bytes.at("total_bytes");
  const v_deleted_rows = Object.hasOwn(raw, "deleted_rows") ? decodeCount(raw["deleted_rows"]) : undefined;
  if (v_deleted_rows instanceof Refusal) return v_deleted_rows.at("deleted_rows");
  return { dataset: v_dataset, revision: v_revision, values: v_values, route_hash: v_route_hash, daily_tokens_used: v_daily_tokens_used, daily_token_budget: v_daily_token_budget, total_rows: v_total_rows, total_bytes: v_total_bytes, ...(v_deleted_rows === undefined ? {} : { deleted_rows: v_deleted_rows }) };
}

export type T_ReaderWrite = { readonly dataset: T_Id; readonly operation: T_Id; readonly expected_revision: T_Count; readonly values: T_Reader };

export function decodeReaderWrite(raw: unknown): T_ReaderWrite | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["dataset", "operation", "expected_revision", "values"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "dataset")) return new Refusal("dataset", "required");
  const v_dataset = decodeId(raw["dataset"]);
  if (v_dataset instanceof Refusal) return v_dataset.at("dataset");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "expected_revision")) return new Refusal("expected_revision", "required");
  const v_expected_revision = decodeCount(raw["expected_revision"]);
  if (v_expected_revision instanceof Refusal) return v_expected_revision.at("expected_revision");
  if (!Object.hasOwn(raw, "values")) return new Refusal("values", "required");
  const v_values = decodeReader(raw["values"]);
  if (v_values instanceof Refusal) return v_values.at("values");
  return { dataset: v_dataset, operation: v_operation, expected_revision: v_expected_revision, values: v_values };
}

export type T_SessionRules = { readonly codex_preset?: T_Id; readonly antigravity_preset?: T_Id; readonly memory_tools?: T_Flag; readonly memory_recall?: T_Flag; readonly enabled?: T_Flag; readonly self_calls?: T_Flag; readonly targets?: T_Providers; readonly preferred?: T_Id; readonly per_turn?: T_Count };

export function decodeSessionRules(raw: unknown): T_SessionRules | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["codex_preset", "antigravity_preset", "memory_tools", "memory_recall", "enabled", "self_calls", "targets", "preferred", "per_turn"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_codex_preset = Object.hasOwn(raw, "codex_preset") ? decodeId(raw["codex_preset"]) : undefined;
  if (v_codex_preset instanceof Refusal) return v_codex_preset.at("codex_preset");
  const v_antigravity_preset = Object.hasOwn(raw, "antigravity_preset") ? decodeId(raw["antigravity_preset"]) : undefined;
  if (v_antigravity_preset instanceof Refusal) return v_antigravity_preset.at("antigravity_preset");
  const v_memory_tools = Object.hasOwn(raw, "memory_tools") ? decodeFlag(raw["memory_tools"]) : undefined;
  if (v_memory_tools instanceof Refusal) return v_memory_tools.at("memory_tools");
  const v_memory_recall = Object.hasOwn(raw, "memory_recall") ? decodeFlag(raw["memory_recall"]) : undefined;
  if (v_memory_recall instanceof Refusal) return v_memory_recall.at("memory_recall");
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
  return { ...(v_codex_preset === undefined ? {} : { codex_preset: v_codex_preset }), ...(v_antigravity_preset === undefined ? {} : { antigravity_preset: v_antigravity_preset }), ...(v_memory_tools === undefined ? {} : { memory_tools: v_memory_tools }), ...(v_memory_recall === undefined ? {} : { memory_recall: v_memory_recall }), ...(v_enabled === undefined ? {} : { enabled: v_enabled }), ...(v_self_calls === undefined ? {} : { self_calls: v_self_calls }), ...(v_targets === undefined ? {} : { targets: v_targets }), ...(v_preferred === undefined ? {} : { preferred: v_preferred }), ...(v_per_turn === undefined ? {} : { per_turn: v_per_turn }) };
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

export type T_SkillPatch = { readonly review?: T_Review; readonly delegation?: T_Delegation };

export function decodeSkillPatch(raw: unknown): T_SkillPatch | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["review", "delegation"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_review = Object.hasOwn(raw, "review") ? decodeReview(raw["review"]) : undefined;
  if (v_review instanceof Refusal) return v_review.at("review");
  const v_delegation = Object.hasOwn(raw, "delegation") ? decodeDelegation(raw["delegation"]) : undefined;
  if (v_delegation instanceof Refusal) return v_delegation.at("delegation");
  return { ...(v_review === undefined ? {} : { review: v_review }), ...(v_delegation === undefined ? {} : { delegation: v_delegation }) };
}

export type T_SkillRead = { readonly dataset: T_Id; readonly revision: T_Count; readonly configs: T_Configs; readonly defaults: T_Configs; readonly skills: T_Directory };

export function decodeSkillRead(raw: unknown): T_SkillRead | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["dataset", "revision", "configs", "defaults", "skills"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "dataset")) return new Refusal("dataset", "required");
  const v_dataset = decodeId(raw["dataset"]);
  if (v_dataset instanceof Refusal) return v_dataset.at("dataset");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  if (!Object.hasOwn(raw, "configs")) return new Refusal("configs", "required");
  const v_configs = decodeConfigs(raw["configs"]);
  if (v_configs instanceof Refusal) return v_configs.at("configs");
  if (!Object.hasOwn(raw, "defaults")) return new Refusal("defaults", "required");
  const v_defaults = decodeConfigs(raw["defaults"]);
  if (v_defaults instanceof Refusal) return v_defaults.at("defaults");
  if (!Object.hasOwn(raw, "skills")) return new Refusal("skills", "required");
  const v_skills = decodeDirectory(raw["skills"]);
  if (v_skills instanceof Refusal) return v_skills.at("skills");
  return { dataset: v_dataset, revision: v_revision, configs: v_configs, defaults: v_defaults, skills: v_skills };
}
