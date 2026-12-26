// Generated from contract.tsp. Do not edit.
export class Refusal {
  readonly refused: true = true;
}
export const refusal: Refusal = new Refusal();
export function record(raw: unknown): raw is Readonly<Record<string, unknown>> {
  return typeof raw === "object" && raw !== null && !Array.isArray(raw)
    && (Object.getPrototypeOf(raw) === Object.prototype || Object.getPrototypeOf(raw) === null);
}

export function array(raw: unknown): raw is readonly unknown[] { return Array.isArray(raw); }

export declare const brand: unique symbol;

export type T_AccountTag = "account_cache";

export function decodeAccountTag(raw: unknown): T_AccountTag | Refusal {
  return raw === "account_cache" ? raw : refusal;
}

export type T_Label = string & { readonly [brand]: "Reports.Label" };

export function isLabel(raw: unknown): raw is T_Label {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 200;
}
export function makeLabel(raw: unknown): T_Label | Refusal {
  return isLabel(raw) ? raw : refusal;
}

export function decodeLabel(raw: unknown): T_Label | Refusal {
  return makeLabel(raw);
}

export type T_Time = number & { readonly [brand]: "Reports.Time" };

export function isTime(raw: unknown): raw is T_Time {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeTime(raw: unknown): T_Time | Refusal {
  return isTime(raw) ? raw : refusal;
}

export function decodeTime(raw: unknown): T_Time | Refusal {
  return makeTime(raw);
}

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_Name = T_Label | null;

export function decodeName(raw: unknown): T_Name | Refusal {
  return raw === null ? null : decodeLabel(raw);
}

export type T_Count = T_Time | null;

export function decodeCount(raw: unknown): T_Count | Refusal {
  return raw === null ? null : decodeTime(raw);
}

export type T_CacheRow = { readonly turn_end_seq: T_Time; readonly occurred_at_ms: T_Time; readonly model: T_Name; readonly stop_reason: T_Label; readonly prompt_origin: T_Label; readonly idle_gap_ms: T_Count; readonly renewed: T_Flag; readonly compacted: T_Flag; readonly usage_observed: T_Flag; readonly inclusive_input_tokens: T_Count; readonly cached_read_tokens: T_Count; readonly cache_write_tokens: T_Count; readonly other_uncached_input_tokens: T_Count; readonly output_tokens: T_Count; readonly reasoning_tokens: T_Count; readonly accounting_source: T_Label; readonly resume_cause?: T_Label; readonly break_segment?: T_Label };

export function decodeCacheRow(raw: unknown): T_CacheRow | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["turn_end_seq", "occurred_at_ms", "model", "stop_reason", "prompt_origin", "idle_gap_ms", "renewed", "compacted", "usage_observed", "inclusive_input_tokens", "cached_read_tokens", "cache_write_tokens", "other_uncached_input_tokens", "output_tokens", "reasoning_tokens", "accounting_source", "resume_cause", "break_segment"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "turn_end_seq")) return refusal;
  const v_turn_end_seq = decodeTime(raw["turn_end_seq"]);
  if (v_turn_end_seq instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "occurred_at_ms")) return refusal;
  const v_occurred_at_ms = decodeTime(raw["occurred_at_ms"]);
  if (v_occurred_at_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "model")) return refusal;
  const v_model = decodeName(raw["model"]);
  if (v_model instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "stop_reason")) return refusal;
  const v_stop_reason = decodeLabel(raw["stop_reason"]);
  if (v_stop_reason instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "prompt_origin")) return refusal;
  const v_prompt_origin = decodeLabel(raw["prompt_origin"]);
  if (v_prompt_origin instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "idle_gap_ms")) return refusal;
  const v_idle_gap_ms = decodeCount(raw["idle_gap_ms"]);
  if (v_idle_gap_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "renewed")) return refusal;
  const v_renewed = decodeFlag(raw["renewed"]);
  if (v_renewed instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "compacted")) return refusal;
  const v_compacted = decodeFlag(raw["compacted"]);
  if (v_compacted instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "usage_observed")) return refusal;
  const v_usage_observed = decodeFlag(raw["usage_observed"]);
  if (v_usage_observed instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "inclusive_input_tokens")) return refusal;
  const v_inclusive_input_tokens = decodeCount(raw["inclusive_input_tokens"]);
  if (v_inclusive_input_tokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cached_read_tokens")) return refusal;
  const v_cached_read_tokens = decodeCount(raw["cached_read_tokens"]);
  if (v_cached_read_tokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cache_write_tokens")) return refusal;
  const v_cache_write_tokens = decodeCount(raw["cache_write_tokens"]);
  if (v_cache_write_tokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "other_uncached_input_tokens")) return refusal;
  const v_other_uncached_input_tokens = decodeCount(raw["other_uncached_input_tokens"]);
  if (v_other_uncached_input_tokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "output_tokens")) return refusal;
  const v_output_tokens = decodeCount(raw["output_tokens"]);
  if (v_output_tokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "reasoning_tokens")) return refusal;
  const v_reasoning_tokens = decodeCount(raw["reasoning_tokens"]);
  if (v_reasoning_tokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "accounting_source")) return refusal;
  const v_accounting_source = decodeLabel(raw["accounting_source"]);
  if (v_accounting_source instanceof Refusal) return refusal;
  const v_resume_cause = Object.hasOwn(raw, "resume_cause") ? decodeLabel(raw["resume_cause"]) : undefined;
  if (v_resume_cause instanceof Refusal) return refusal;
  const v_break_segment = Object.hasOwn(raw, "break_segment") ? decodeLabel(raw["break_segment"]) : undefined;
  if (v_break_segment instanceof Refusal) return refusal;
  return { turn_end_seq: v_turn_end_seq, occurred_at_ms: v_occurred_at_ms, model: v_model, stop_reason: v_stop_reason, prompt_origin: v_prompt_origin, idle_gap_ms: v_idle_gap_ms, renewed: v_renewed, compacted: v_compacted, usage_observed: v_usage_observed, inclusive_input_tokens: v_inclusive_input_tokens, cached_read_tokens: v_cached_read_tokens, cache_write_tokens: v_cache_write_tokens, other_uncached_input_tokens: v_other_uncached_input_tokens, output_tokens: v_output_tokens, reasoning_tokens: v_reasoning_tokens, accounting_source: v_accounting_source, ...(v_resume_cause === undefined ? {} : { resume_cause: v_resume_cause }), ...(v_break_segment === undefined ? {} : { break_segment: v_break_segment }) };
}

export type T_CacheRows = readonly T_CacheRow[];

export function decodeCacheRows(raw: unknown): T_CacheRows | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_CacheRow>();
  for (const item of raw) {
    const value = decodeCacheRow(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_AccountCache = { readonly tag: T_AccountTag; readonly provider: T_Label; readonly provider_account_id: T_Label; readonly window: T_Label; readonly from_ms: T_Time; readonly to_ms: T_Time; readonly backfill_complete: T_Flag; readonly turns: T_CacheRows };

export function decodeAccountCache(raw: unknown): T_AccountCache | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "provider", "provider_account_id", "window", "from_ms", "to_ms", "backfill_complete", "turns"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeAccountTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "provider")) return refusal;
  const v_provider = decodeLabel(raw["provider"]);
  if (v_provider instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "provider_account_id")) return refusal;
  const v_provider_account_id = decodeLabel(raw["provider_account_id"]);
  if (v_provider_account_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "window")) return refusal;
  const v_window = decodeLabel(raw["window"]);
  if (v_window instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "from_ms")) return refusal;
  const v_from_ms = decodeTime(raw["from_ms"]);
  if (v_from_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "to_ms")) return refusal;
  const v_to_ms = decodeTime(raw["to_ms"]);
  if (v_to_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "backfill_complete")) return refusal;
  const v_backfill_complete = decodeFlag(raw["backfill_complete"]);
  if (v_backfill_complete instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "turns")) return refusal;
  const v_turns = decodeCacheRows(raw["turns"]);
  if (v_turns instanceof Refusal) return refusal;
  return { tag: v_tag, provider: v_provider, provider_account_id: v_provider_account_id, window: v_window, from_ms: v_from_ms, to_ms: v_to_ms, backfill_complete: v_backfill_complete, turns: v_turns };
}

export type T_Rate = number & { readonly [brand]: "Reports.Rate" };

export function isRate(raw: unknown): raw is T_Rate {
  return typeof raw === "number" && Number.isFinite(raw);
}
export function makeRate(raw: unknown): T_Rate | Refusal {
  return isRate(raw) ? raw : refusal;
}

export function decodeRate(raw: unknown): T_Rate | Refusal {
  return makeRate(raw);
}

export type T_Ratio = T_Rate | null;

export function decodeRatio(raw: unknown): T_Ratio | Refusal {
  return raw === null ? null : decodeRate(raw);
}

export type T_CacheTotals = { readonly total_turns: T_Time; readonly eligible_turns: T_Time; readonly observed_usage_turns: T_Time; readonly observed_cache_turns: T_Time; readonly observed_cache_write_turns: T_Time; readonly renewed_turns: T_Time; readonly compacted_turns: T_Time; readonly inclusive_input_tokens: T_Count; readonly observed_cache_input_tokens: T_Count; readonly cached_read_tokens: T_Count; readonly cache_write_tokens: T_Count; readonly uncached_input_tokens: T_Count; readonly other_uncached_input_tokens: T_Count; readonly output_tokens: T_Count; readonly reasoning_tokens: T_Count; readonly cached_input_share: T_Ratio; readonly uncached_input_share: T_Ratio; readonly totals_saturated: T_Flag };

export function decodeCacheTotals(raw: unknown): T_CacheTotals | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["total_turns", "eligible_turns", "observed_usage_turns", "observed_cache_turns", "observed_cache_write_turns", "renewed_turns", "compacted_turns", "inclusive_input_tokens", "observed_cache_input_tokens", "cached_read_tokens", "cache_write_tokens", "uncached_input_tokens", "other_uncached_input_tokens", "output_tokens", "reasoning_tokens", "cached_input_share", "uncached_input_share", "totals_saturated"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "total_turns")) return refusal;
  const v_total_turns = decodeTime(raw["total_turns"]);
  if (v_total_turns instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "eligible_turns")) return refusal;
  const v_eligible_turns = decodeTime(raw["eligible_turns"]);
  if (v_eligible_turns instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "observed_usage_turns")) return refusal;
  const v_observed_usage_turns = decodeTime(raw["observed_usage_turns"]);
  if (v_observed_usage_turns instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "observed_cache_turns")) return refusal;
  const v_observed_cache_turns = decodeTime(raw["observed_cache_turns"]);
  if (v_observed_cache_turns instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "observed_cache_write_turns")) return refusal;
  const v_observed_cache_write_turns = decodeTime(raw["observed_cache_write_turns"]);
  if (v_observed_cache_write_turns instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "renewed_turns")) return refusal;
  const v_renewed_turns = decodeTime(raw["renewed_turns"]);
  if (v_renewed_turns instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "compacted_turns")) return refusal;
  const v_compacted_turns = decodeTime(raw["compacted_turns"]);
  if (v_compacted_turns instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "inclusive_input_tokens")) return refusal;
  const v_inclusive_input_tokens = decodeCount(raw["inclusive_input_tokens"]);
  if (v_inclusive_input_tokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "observed_cache_input_tokens")) return refusal;
  const v_observed_cache_input_tokens = decodeCount(raw["observed_cache_input_tokens"]);
  if (v_observed_cache_input_tokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cached_read_tokens")) return refusal;
  const v_cached_read_tokens = decodeCount(raw["cached_read_tokens"]);
  if (v_cached_read_tokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cache_write_tokens")) return refusal;
  const v_cache_write_tokens = decodeCount(raw["cache_write_tokens"]);
  if (v_cache_write_tokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "uncached_input_tokens")) return refusal;
  const v_uncached_input_tokens = decodeCount(raw["uncached_input_tokens"]);
  if (v_uncached_input_tokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "other_uncached_input_tokens")) return refusal;
  const v_other_uncached_input_tokens = decodeCount(raw["other_uncached_input_tokens"]);
  if (v_other_uncached_input_tokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "output_tokens")) return refusal;
  const v_output_tokens = decodeCount(raw["output_tokens"]);
  if (v_output_tokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "reasoning_tokens")) return refusal;
  const v_reasoning_tokens = decodeCount(raw["reasoning_tokens"]);
  if (v_reasoning_tokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cached_input_share")) return refusal;
  const v_cached_input_share = decodeRatio(raw["cached_input_share"]);
  if (v_cached_input_share instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "uncached_input_share")) return refusal;
  const v_uncached_input_share = decodeRatio(raw["uncached_input_share"]);
  if (v_uncached_input_share instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "totals_saturated")) return refusal;
  const v_totals_saturated = decodeFlag(raw["totals_saturated"]);
  if (v_totals_saturated instanceof Refusal) return refusal;
  return { total_turns: v_total_turns, eligible_turns: v_eligible_turns, observed_usage_turns: v_observed_usage_turns, observed_cache_turns: v_observed_cache_turns, observed_cache_write_turns: v_observed_cache_write_turns, renewed_turns: v_renewed_turns, compacted_turns: v_compacted_turns, inclusive_input_tokens: v_inclusive_input_tokens, observed_cache_input_tokens: v_observed_cache_input_tokens, cached_read_tokens: v_cached_read_tokens, cache_write_tokens: v_cache_write_tokens, uncached_input_tokens: v_uncached_input_tokens, other_uncached_input_tokens: v_other_uncached_input_tokens, output_tokens: v_output_tokens, reasoning_tokens: v_reasoning_tokens, cached_input_share: v_cached_input_share, uncached_input_share: v_uncached_input_share, totals_saturated: v_totals_saturated };
}

export type T_ModelCache = { readonly model: T_Label; readonly totals: T_CacheTotals };

export function decodeModelCache(raw: unknown): T_ModelCache | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["model", "totals"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "model")) return refusal;
  const v_model = decodeLabel(raw["model"]);
  if (v_model instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "totals")) return refusal;
  const v_totals = decodeCacheTotals(raw["totals"]);
  if (v_totals instanceof Refusal) return refusal;
  return { model: v_model, totals: v_totals };
}

export type T_Models = readonly T_ModelCache[];

export function decodeModels(raw: unknown): T_Models | Refusal {
  if (!array(raw) || raw.length > 16) return refusal;
  const values = new Array<T_ModelCache>();
  for (const item of raw) {
    const value = decodeModelCache(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Counts = Readonly<Record<string, T_Time>>;

export function decodeCounts(raw: unknown): T_Counts | Refusal {
  if (!record(raw) || Object.keys(raw).length > 4096) return refusal;
  const values: Record<string, T_Time> = {};
  for (const key of Object.keys(raw)) {
    if (Object.hasOwn(Object.prototype, key) || !key.isWellFormed() || Array.from(key).length > 200) return refusal;
    const value = decodeTime(raw[key]);
    if (value instanceof Refusal) return refusal;
    values[key] = value;
  }
  return values;
}

export type T_Coverage = { readonly accounting_source: T_Label; readonly granularity: T_Label; readonly backfill_complete: T_Flag; readonly oldest_fact_ms: T_Count; readonly newest_fact_ms: T_Count; readonly usage_coverage_ratio: T_Ratio; readonly cache_coverage_ratio: T_Ratio };

export function decodeCoverage(raw: unknown): T_Coverage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["accounting_source", "granularity", "backfill_complete", "oldest_fact_ms", "newest_fact_ms", "usage_coverage_ratio", "cache_coverage_ratio"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "accounting_source")) return refusal;
  const v_accounting_source = decodeLabel(raw["accounting_source"]);
  if (v_accounting_source instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "granularity")) return refusal;
  const v_granularity = decodeLabel(raw["granularity"]);
  if (v_granularity instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "backfill_complete")) return refusal;
  const v_backfill_complete = decodeFlag(raw["backfill_complete"]);
  if (v_backfill_complete instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "oldest_fact_ms")) return refusal;
  const v_oldest_fact_ms = decodeCount(raw["oldest_fact_ms"]);
  if (v_oldest_fact_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "newest_fact_ms")) return refusal;
  const v_newest_fact_ms = decodeCount(raw["newest_fact_ms"]);
  if (v_newest_fact_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "usage_coverage_ratio")) return refusal;
  const v_usage_coverage_ratio = decodeRatio(raw["usage_coverage_ratio"]);
  if (v_usage_coverage_ratio instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cache_coverage_ratio")) return refusal;
  const v_cache_coverage_ratio = decodeRatio(raw["cache_coverage_ratio"]);
  if (v_cache_coverage_ratio instanceof Refusal) return refusal;
  return { accounting_source: v_accounting_source, granularity: v_granularity, backfill_complete: v_backfill_complete, oldest_fact_ms: v_oldest_fact_ms, newest_fact_ms: v_newest_fact_ms, usage_coverage_ratio: v_usage_coverage_ratio, cache_coverage_ratio: v_cache_coverage_ratio };
}

export type T_AccountReport = { readonly tag: T_AccountTag; readonly provider: T_Label; readonly provider_account_id: T_Label; readonly window: T_Label; readonly from_ms: T_Time; readonly to_ms: T_Time; readonly totals: T_CacheTotals; readonly by_model: T_Models; readonly resume_causes?: T_Counts; readonly coverage: T_Coverage };

export function decodeAccountReport(raw: unknown): T_AccountReport | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "provider", "provider_account_id", "window", "from_ms", "to_ms", "totals", "by_model", "resume_causes", "coverage"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeAccountTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "provider")) return refusal;
  const v_provider = decodeLabel(raw["provider"]);
  if (v_provider instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "provider_account_id")) return refusal;
  const v_provider_account_id = decodeLabel(raw["provider_account_id"]);
  if (v_provider_account_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "window")) return refusal;
  const v_window = decodeLabel(raw["window"]);
  if (v_window instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "from_ms")) return refusal;
  const v_from_ms = decodeTime(raw["from_ms"]);
  if (v_from_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "to_ms")) return refusal;
  const v_to_ms = decodeTime(raw["to_ms"]);
  if (v_to_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "totals")) return refusal;
  const v_totals = decodeCacheTotals(raw["totals"]);
  if (v_totals instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "by_model")) return refusal;
  const v_by_model = decodeModels(raw["by_model"]);
  if (v_by_model instanceof Refusal) return refusal;
  const v_resume_causes = Object.hasOwn(raw, "resume_causes") ? decodeCounts(raw["resume_causes"]) : undefined;
  if (v_resume_causes instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "coverage")) return refusal;
  const v_coverage = decodeCoverage(raw["coverage"]);
  if (v_coverage instanceof Refusal) return refusal;
  return { tag: v_tag, provider: v_provider, provider_account_id: v_provider_account_id, window: v_window, from_ms: v_from_ms, to_ms: v_to_ms, totals: v_totals, by_model: v_by_model, ...(v_resume_causes === undefined ? {} : { resume_causes: v_resume_causes }), coverage: v_coverage };
}

export type T_ActivityTag = "activity";

export function decodeActivityTag(raw: unknown): T_ActivityTag | Refusal {
  return raw === "activity" ? raw : refusal;
}

export type T_Labels = readonly T_Label[];

export function decodeLabels(raw: unknown): T_Labels | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Label>();
  for (const item of raw) {
    const value = decodeLabel(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Filters = { readonly agents: T_Labels; readonly modelFamilies: T_Labels };

export function decodeFilters(raw: unknown): T_Filters | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["agents", "modelFamilies"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "agents")) return refusal;
  const v_agents = decodeLabels(raw["agents"]);
  if (v_agents instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "modelFamilies")) return refusal;
  const v_modelFamilies = decodeLabels(raw["modelFamilies"]);
  if (v_modelFamilies instanceof Refusal) return refusal;
  return { agents: v_agents, modelFamilies: v_modelFamilies };
}

export type T_Producer = { readonly machine: T_Label; readonly agent: T_Label; readonly lastSequence: T_Time; readonly lastReceivedAtMs: T_Time };

export function decodeProducer(raw: unknown): T_Producer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["machine", "agent", "lastSequence", "lastReceivedAtMs"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "machine")) return refusal;
  const v_machine = decodeLabel(raw["machine"]);
  if (v_machine instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "agent")) return refusal;
  const v_agent = decodeLabel(raw["agent"]);
  if (v_agent instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "lastSequence")) return refusal;
  const v_lastSequence = decodeTime(raw["lastSequence"]);
  if (v_lastSequence instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "lastReceivedAtMs")) return refusal;
  const v_lastReceivedAtMs = decodeTime(raw["lastReceivedAtMs"]);
  if (v_lastReceivedAtMs instanceof Refusal) return refusal;
  return { machine: v_machine, agent: v_agent, lastSequence: v_lastSequence, lastReceivedAtMs: v_lastReceivedAtMs };
}

export type T_Producers = readonly T_Producer[];

export function decodeProducers(raw: unknown): T_Producers | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Producer>();
  for (const item of raw) {
    const value = decodeProducer(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Purpose = "interactive" | "cache_keepalive";

export function decodePurpose(raw: unknown): T_Purpose | Refusal {
  return raw === "interactive" || raw === "cache_keepalive" ? raw : refusal;
}

export type T_Usage = { readonly occurred_at_ms: T_Time; readonly sequence: T_Time; readonly machine_id: T_Label; readonly agent: T_Label; readonly model: T_Name; readonly resolved_model: T_Name; readonly model_family: T_Label; readonly model_revision: T_Name; readonly request_role: T_Label; readonly status: T_Time; readonly schema_version: T_Time; readonly operation: T_Label; readonly protocol: T_Label; readonly client_protocol: T_Label; readonly upstream_protocol: T_Label; readonly translation_mode: T_Label; readonly thinking_mode: T_Label; readonly reasoning_effort: T_Label; readonly session_attribution: T_Label; readonly traffic_source: T_Label; readonly gateway_build: T_Name; readonly cache_observation: T_Label; readonly request_purpose: T_Purpose; readonly lineage: T_Count; readonly boot: T_Count; readonly static_prefix: T_Count; readonly request_prefix: T_Count; readonly input_tokens?: T_Time; readonly output_tokens?: T_Time; readonly reasoning_tokens?: T_Time; readonly cache_hit_tokens?: T_Time; readonly cache_miss_tokens?: T_Time; readonly usage_observed?: T_Flag; readonly completed?: T_Flag; readonly streaming?: T_Flag; readonly duration_ms?: T_Time; readonly request_bytes?: T_Time; readonly input_item_count?: T_Time; readonly tool_count?: T_Time; readonly system_block_count?: T_Time; readonly has_previous_response_id?: T_Flag; readonly compatibility_fixes?: T_Time; readonly cache_keepalive_outcome?: T_Label; readonly cache_keepalive_interval_ms?: T_Time; readonly cache_keepalive_source_age_ms?: T_Time; readonly search_requests?: T_Time; readonly fetch_requests?: T_Time };

export function decodeUsage(raw: unknown): T_Usage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["occurred_at_ms", "sequence", "machine_id", "agent", "model", "resolved_model", "model_family", "model_revision", "request_role", "status", "schema_version", "operation", "protocol", "client_protocol", "upstream_protocol", "translation_mode", "thinking_mode", "reasoning_effort", "session_attribution", "traffic_source", "gateway_build", "cache_observation", "request_purpose", "lineage", "boot", "static_prefix", "request_prefix", "input_tokens", "output_tokens", "reasoning_tokens", "cache_hit_tokens", "cache_miss_tokens", "usage_observed", "completed", "streaming", "duration_ms", "request_bytes", "input_item_count", "tool_count", "system_block_count", "has_previous_response_id", "compatibility_fixes", "cache_keepalive_outcome", "cache_keepalive_interval_ms", "cache_keepalive_source_age_ms", "search_requests", "fetch_requests"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "occurred_at_ms")) return refusal;
  const v_occurred_at_ms = decodeTime(raw["occurred_at_ms"]);
  if (v_occurred_at_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "sequence")) return refusal;
  const v_sequence = decodeTime(raw["sequence"]);
  if (v_sequence instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "machine_id")) return refusal;
  const v_machine_id = decodeLabel(raw["machine_id"]);
  if (v_machine_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "agent")) return refusal;
  const v_agent = decodeLabel(raw["agent"]);
  if (v_agent instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "model")) return refusal;
  const v_model = decodeName(raw["model"]);
  if (v_model instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "resolved_model")) return refusal;
  const v_resolved_model = decodeName(raw["resolved_model"]);
  if (v_resolved_model instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "model_family")) return refusal;
  const v_model_family = decodeLabel(raw["model_family"]);
  if (v_model_family instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "model_revision")) return refusal;
  const v_model_revision = decodeName(raw["model_revision"]);
  if (v_model_revision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "request_role")) return refusal;
  const v_request_role = decodeLabel(raw["request_role"]);
  if (v_request_role instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "status")) return refusal;
  const v_status = decodeTime(raw["status"]);
  if (v_status instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "schema_version")) return refusal;
  const v_schema_version = decodeTime(raw["schema_version"]);
  if (v_schema_version instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "operation")) return refusal;
  const v_operation = decodeLabel(raw["operation"]);
  if (v_operation instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "protocol")) return refusal;
  const v_protocol = decodeLabel(raw["protocol"]);
  if (v_protocol instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "client_protocol")) return refusal;
  const v_client_protocol = decodeLabel(raw["client_protocol"]);
  if (v_client_protocol instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "upstream_protocol")) return refusal;
  const v_upstream_protocol = decodeLabel(raw["upstream_protocol"]);
  if (v_upstream_protocol instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "translation_mode")) return refusal;
  const v_translation_mode = decodeLabel(raw["translation_mode"]);
  if (v_translation_mode instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "thinking_mode")) return refusal;
  const v_thinking_mode = decodeLabel(raw["thinking_mode"]);
  if (v_thinking_mode instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "reasoning_effort")) return refusal;
  const v_reasoning_effort = decodeLabel(raw["reasoning_effort"]);
  if (v_reasoning_effort instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "session_attribution")) return refusal;
  const v_session_attribution = decodeLabel(raw["session_attribution"]);
  if (v_session_attribution instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "traffic_source")) return refusal;
  const v_traffic_source = decodeLabel(raw["traffic_source"]);
  if (v_traffic_source instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "gateway_build")) return refusal;
  const v_gateway_build = decodeName(raw["gateway_build"]);
  if (v_gateway_build instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cache_observation")) return refusal;
  const v_cache_observation = decodeLabel(raw["cache_observation"]);
  if (v_cache_observation instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "request_purpose")) return refusal;
  const v_request_purpose = decodePurpose(raw["request_purpose"]);
  if (v_request_purpose instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "lineage")) return refusal;
  const v_lineage = decodeCount(raw["lineage"]);
  if (v_lineage instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "boot")) return refusal;
  const v_boot = decodeCount(raw["boot"]);
  if (v_boot instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "static_prefix")) return refusal;
  const v_static_prefix = decodeCount(raw["static_prefix"]);
  if (v_static_prefix instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "request_prefix")) return refusal;
  const v_request_prefix = decodeCount(raw["request_prefix"]);
  if (v_request_prefix instanceof Refusal) return refusal;
  const v_input_tokens = Object.hasOwn(raw, "input_tokens") ? decodeTime(raw["input_tokens"]) : undefined;
  if (v_input_tokens instanceof Refusal) return refusal;
  const v_output_tokens = Object.hasOwn(raw, "output_tokens") ? decodeTime(raw["output_tokens"]) : undefined;
  if (v_output_tokens instanceof Refusal) return refusal;
  const v_reasoning_tokens = Object.hasOwn(raw, "reasoning_tokens") ? decodeTime(raw["reasoning_tokens"]) : undefined;
  if (v_reasoning_tokens instanceof Refusal) return refusal;
  const v_cache_hit_tokens = Object.hasOwn(raw, "cache_hit_tokens") ? decodeTime(raw["cache_hit_tokens"]) : undefined;
  if (v_cache_hit_tokens instanceof Refusal) return refusal;
  const v_cache_miss_tokens = Object.hasOwn(raw, "cache_miss_tokens") ? decodeTime(raw["cache_miss_tokens"]) : undefined;
  if (v_cache_miss_tokens instanceof Refusal) return refusal;
  const v_usage_observed = Object.hasOwn(raw, "usage_observed") ? decodeFlag(raw["usage_observed"]) : undefined;
  if (v_usage_observed instanceof Refusal) return refusal;
  const v_completed = Object.hasOwn(raw, "completed") ? decodeFlag(raw["completed"]) : undefined;
  if (v_completed instanceof Refusal) return refusal;
  const v_streaming = Object.hasOwn(raw, "streaming") ? decodeFlag(raw["streaming"]) : undefined;
  if (v_streaming instanceof Refusal) return refusal;
  const v_duration_ms = Object.hasOwn(raw, "duration_ms") ? decodeTime(raw["duration_ms"]) : undefined;
  if (v_duration_ms instanceof Refusal) return refusal;
  const v_request_bytes = Object.hasOwn(raw, "request_bytes") ? decodeTime(raw["request_bytes"]) : undefined;
  if (v_request_bytes instanceof Refusal) return refusal;
  const v_input_item_count = Object.hasOwn(raw, "input_item_count") ? decodeTime(raw["input_item_count"]) : undefined;
  if (v_input_item_count instanceof Refusal) return refusal;
  const v_tool_count = Object.hasOwn(raw, "tool_count") ? decodeTime(raw["tool_count"]) : undefined;
  if (v_tool_count instanceof Refusal) return refusal;
  const v_system_block_count = Object.hasOwn(raw, "system_block_count") ? decodeTime(raw["system_block_count"]) : undefined;
  if (v_system_block_count instanceof Refusal) return refusal;
  const v_has_previous_response_id = Object.hasOwn(raw, "has_previous_response_id") ? decodeFlag(raw["has_previous_response_id"]) : undefined;
  if (v_has_previous_response_id instanceof Refusal) return refusal;
  const v_compatibility_fixes = Object.hasOwn(raw, "compatibility_fixes") ? decodeTime(raw["compatibility_fixes"]) : undefined;
  if (v_compatibility_fixes instanceof Refusal) return refusal;
  const v_cache_keepalive_outcome = Object.hasOwn(raw, "cache_keepalive_outcome") ? decodeLabel(raw["cache_keepalive_outcome"]) : undefined;
  if (v_cache_keepalive_outcome instanceof Refusal) return refusal;
  const v_cache_keepalive_interval_ms = Object.hasOwn(raw, "cache_keepalive_interval_ms") ? decodeTime(raw["cache_keepalive_interval_ms"]) : undefined;
  if (v_cache_keepalive_interval_ms instanceof Refusal) return refusal;
  const v_cache_keepalive_source_age_ms = Object.hasOwn(raw, "cache_keepalive_source_age_ms") ? decodeTime(raw["cache_keepalive_source_age_ms"]) : undefined;
  if (v_cache_keepalive_source_age_ms instanceof Refusal) return refusal;
  const v_search_requests = Object.hasOwn(raw, "search_requests") ? decodeTime(raw["search_requests"]) : undefined;
  if (v_search_requests instanceof Refusal) return refusal;
  const v_fetch_requests = Object.hasOwn(raw, "fetch_requests") ? decodeTime(raw["fetch_requests"]) : undefined;
  if (v_fetch_requests instanceof Refusal) return refusal;
  return { occurred_at_ms: v_occurred_at_ms, sequence: v_sequence, machine_id: v_machine_id, agent: v_agent, model: v_model, resolved_model: v_resolved_model, model_family: v_model_family, model_revision: v_model_revision, request_role: v_request_role, status: v_status, schema_version: v_schema_version, operation: v_operation, protocol: v_protocol, client_protocol: v_client_protocol, upstream_protocol: v_upstream_protocol, translation_mode: v_translation_mode, thinking_mode: v_thinking_mode, reasoning_effort: v_reasoning_effort, session_attribution: v_session_attribution, traffic_source: v_traffic_source, gateway_build: v_gateway_build, cache_observation: v_cache_observation, request_purpose: v_request_purpose, lineage: v_lineage, boot: v_boot, static_prefix: v_static_prefix, request_prefix: v_request_prefix, ...(v_input_tokens === undefined ? {} : { input_tokens: v_input_tokens }), ...(v_output_tokens === undefined ? {} : { output_tokens: v_output_tokens }), ...(v_reasoning_tokens === undefined ? {} : { reasoning_tokens: v_reasoning_tokens }), ...(v_cache_hit_tokens === undefined ? {} : { cache_hit_tokens: v_cache_hit_tokens }), ...(v_cache_miss_tokens === undefined ? {} : { cache_miss_tokens: v_cache_miss_tokens }), ...(v_usage_observed === undefined ? {} : { usage_observed: v_usage_observed }), ...(v_completed === undefined ? {} : { completed: v_completed }), ...(v_streaming === undefined ? {} : { streaming: v_streaming }), ...(v_duration_ms === undefined ? {} : { duration_ms: v_duration_ms }), ...(v_request_bytes === undefined ? {} : { request_bytes: v_request_bytes }), ...(v_input_item_count === undefined ? {} : { input_item_count: v_input_item_count }), ...(v_tool_count === undefined ? {} : { tool_count: v_tool_count }), ...(v_system_block_count === undefined ? {} : { system_block_count: v_system_block_count }), ...(v_has_previous_response_id === undefined ? {} : { has_previous_response_id: v_has_previous_response_id }), ...(v_compatibility_fixes === undefined ? {} : { compatibility_fixes: v_compatibility_fixes }), ...(v_cache_keepalive_outcome === undefined ? {} : { cache_keepalive_outcome: v_cache_keepalive_outcome }), ...(v_cache_keepalive_interval_ms === undefined ? {} : { cache_keepalive_interval_ms: v_cache_keepalive_interval_ms }), ...(v_cache_keepalive_source_age_ms === undefined ? {} : { cache_keepalive_source_age_ms: v_cache_keepalive_source_age_ms }), ...(v_search_requests === undefined ? {} : { search_requests: v_search_requests }), ...(v_fetch_requests === undefined ? {} : { fetch_requests: v_fetch_requests }) };
}

export type T_Records = readonly T_Usage[];

export function decodeRecords(raw: unknown): T_Records | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Usage>();
  for (const item of raw) {
    const value = decodeUsage(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Activity = { readonly tag: T_ActivityTag; readonly source: T_Label; readonly fromMs: T_Time; readonly toMs: T_Time; readonly filters: T_Filters; readonly producers: T_Producers; readonly records: T_Records };

export function decodeActivity(raw: unknown): T_Activity | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "source", "fromMs", "toMs", "filters", "producers", "records"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeActivityTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "source")) return refusal;
  const v_source = decodeLabel(raw["source"]);
  if (v_source instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "fromMs")) return refusal;
  const v_fromMs = decodeTime(raw["fromMs"]);
  if (v_fromMs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "toMs")) return refusal;
  const v_toMs = decodeTime(raw["toMs"]);
  if (v_toMs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "filters")) return refusal;
  const v_filters = decodeFilters(raw["filters"]);
  if (v_filters instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "producers")) return refusal;
  const v_producers = decodeProducers(raw["producers"]);
  if (v_producers instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "records")) return refusal;
  const v_records = decodeRecords(raw["records"]);
  if (v_records instanceof Refusal) return refusal;
  return { tag: v_tag, source: v_source, fromMs: v_fromMs, toMs: v_toMs, filters: v_filters, producers: v_producers, records: v_records };
}

export type T_Totals = { readonly requests: T_Time; readonly errors: T_Time; readonly blockingErrors: T_Time; readonly transientErrors: T_Time; readonly completedRequests: T_Time; readonly completionObservations: T_Time; readonly usageObservations: T_Time; readonly inputTokens: T_Time; readonly outputTokens: T_Time; readonly reasoningTokens: T_Time; readonly cacheHitTokens: T_Time; readonly cacheMissTokens: T_Time; readonly cacheObservations: T_Time; readonly explicitCacheObservations: T_Time; readonly derivedCacheObservations: T_Time; readonly absentCacheObservations: T_Time; readonly coldCacheRequests: T_Time; readonly hotCacheRequests: T_Time; readonly durationMs: T_Time; readonly durationObservations: T_Time; readonly requestBytes: T_Time; readonly requestShapeObservations: T_Time; readonly inputItemCount: T_Time; readonly toolCount: T_Time; readonly systemBlockCount: T_Time; readonly previousResponseRequests: T_Time; readonly compatibilityFixes: T_Time; readonly streamingRequests: T_Time; readonly cacheKeepaliveRequests: T_Time; readonly cacheKeepaliveHits: T_Time; readonly cacheKeepaliveMisses: T_Time; readonly cacheKeepalivePartials: T_Time; readonly cacheKeepaliveRetryableErrors: T_Time; readonly cacheKeepaliveTerminalErrors: T_Time; readonly cacheKeepalivePreemptions: T_Time; readonly cacheKeepaliveUsageObservations: T_Time; readonly cacheKeepaliveInputTokens: T_Time; readonly cacheKeepaliveOutputTokens: T_Time; readonly cacheKeepaliveReasoningTokens: T_Time; readonly cacheKeepaliveHitTokens: T_Time; readonly cacheKeepaliveMissTokens: T_Time; readonly cacheKeepaliveDurationMs: T_Time; readonly cacheKeepaliveDurationObservations: T_Time; readonly cacheKeepaliveIntervalMs: T_Time; readonly cacheKeepaliveIntervalObservations: T_Time; readonly cacheKeepaliveSourceAgeMs?: T_Time; readonly cacheKeepaliveSourceAgeObservations?: T_Time; readonly searchRequests?: T_Time; readonly fetchRequests?: T_Time };

export function decodeTotals(raw: unknown): T_Totals | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["requests", "errors", "blockingErrors", "transientErrors", "completedRequests", "completionObservations", "usageObservations", "inputTokens", "outputTokens", "reasoningTokens", "cacheHitTokens", "cacheMissTokens", "cacheObservations", "explicitCacheObservations", "derivedCacheObservations", "absentCacheObservations", "coldCacheRequests", "hotCacheRequests", "durationMs", "durationObservations", "requestBytes", "requestShapeObservations", "inputItemCount", "toolCount", "systemBlockCount", "previousResponseRequests", "compatibilityFixes", "streamingRequests", "cacheKeepaliveRequests", "cacheKeepaliveHits", "cacheKeepaliveMisses", "cacheKeepalivePartials", "cacheKeepaliveRetryableErrors", "cacheKeepaliveTerminalErrors", "cacheKeepalivePreemptions", "cacheKeepaliveUsageObservations", "cacheKeepaliveInputTokens", "cacheKeepaliveOutputTokens", "cacheKeepaliveReasoningTokens", "cacheKeepaliveHitTokens", "cacheKeepaliveMissTokens", "cacheKeepaliveDurationMs", "cacheKeepaliveDurationObservations", "cacheKeepaliveIntervalMs", "cacheKeepaliveIntervalObservations", "cacheKeepaliveSourceAgeMs", "cacheKeepaliveSourceAgeObservations", "searchRequests", "fetchRequests"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "requests")) return refusal;
  const v_requests = decodeTime(raw["requests"]);
  if (v_requests instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "errors")) return refusal;
  const v_errors = decodeTime(raw["errors"]);
  if (v_errors instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "blockingErrors")) return refusal;
  const v_blockingErrors = decodeTime(raw["blockingErrors"]);
  if (v_blockingErrors instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "transientErrors")) return refusal;
  const v_transientErrors = decodeTime(raw["transientErrors"]);
  if (v_transientErrors instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "completedRequests")) return refusal;
  const v_completedRequests = decodeTime(raw["completedRequests"]);
  if (v_completedRequests instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "completionObservations")) return refusal;
  const v_completionObservations = decodeTime(raw["completionObservations"]);
  if (v_completionObservations instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "usageObservations")) return refusal;
  const v_usageObservations = decodeTime(raw["usageObservations"]);
  if (v_usageObservations instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "inputTokens")) return refusal;
  const v_inputTokens = decodeTime(raw["inputTokens"]);
  if (v_inputTokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "outputTokens")) return refusal;
  const v_outputTokens = decodeTime(raw["outputTokens"]);
  if (v_outputTokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "reasoningTokens")) return refusal;
  const v_reasoningTokens = decodeTime(raw["reasoningTokens"]);
  if (v_reasoningTokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cacheHitTokens")) return refusal;
  const v_cacheHitTokens = decodeTime(raw["cacheHitTokens"]);
  if (v_cacheHitTokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cacheMissTokens")) return refusal;
  const v_cacheMissTokens = decodeTime(raw["cacheMissTokens"]);
  if (v_cacheMissTokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cacheObservations")) return refusal;
  const v_cacheObservations = decodeTime(raw["cacheObservations"]);
  if (v_cacheObservations instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "explicitCacheObservations")) return refusal;
  const v_explicitCacheObservations = decodeTime(raw["explicitCacheObservations"]);
  if (v_explicitCacheObservations instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "derivedCacheObservations")) return refusal;
  const v_derivedCacheObservations = decodeTime(raw["derivedCacheObservations"]);
  if (v_derivedCacheObservations instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "absentCacheObservations")) return refusal;
  const v_absentCacheObservations = decodeTime(raw["absentCacheObservations"]);
  if (v_absentCacheObservations instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "coldCacheRequests")) return refusal;
  const v_coldCacheRequests = decodeTime(raw["coldCacheRequests"]);
  if (v_coldCacheRequests instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "hotCacheRequests")) return refusal;
  const v_hotCacheRequests = decodeTime(raw["hotCacheRequests"]);
  if (v_hotCacheRequests instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "durationMs")) return refusal;
  const v_durationMs = decodeTime(raw["durationMs"]);
  if (v_durationMs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "durationObservations")) return refusal;
  const v_durationObservations = decodeTime(raw["durationObservations"]);
  if (v_durationObservations instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "requestBytes")) return refusal;
  const v_requestBytes = decodeTime(raw["requestBytes"]);
  if (v_requestBytes instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "requestShapeObservations")) return refusal;
  const v_requestShapeObservations = decodeTime(raw["requestShapeObservations"]);
  if (v_requestShapeObservations instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "inputItemCount")) return refusal;
  const v_inputItemCount = decodeTime(raw["inputItemCount"]);
  if (v_inputItemCount instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "toolCount")) return refusal;
  const v_toolCount = decodeTime(raw["toolCount"]);
  if (v_toolCount instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "systemBlockCount")) return refusal;
  const v_systemBlockCount = decodeTime(raw["systemBlockCount"]);
  if (v_systemBlockCount instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "previousResponseRequests")) return refusal;
  const v_previousResponseRequests = decodeTime(raw["previousResponseRequests"]);
  if (v_previousResponseRequests instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "compatibilityFixes")) return refusal;
  const v_compatibilityFixes = decodeTime(raw["compatibilityFixes"]);
  if (v_compatibilityFixes instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "streamingRequests")) return refusal;
  const v_streamingRequests = decodeTime(raw["streamingRequests"]);
  if (v_streamingRequests instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cacheKeepaliveRequests")) return refusal;
  const v_cacheKeepaliveRequests = decodeTime(raw["cacheKeepaliveRequests"]);
  if (v_cacheKeepaliveRequests instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cacheKeepaliveHits")) return refusal;
  const v_cacheKeepaliveHits = decodeTime(raw["cacheKeepaliveHits"]);
  if (v_cacheKeepaliveHits instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cacheKeepaliveMisses")) return refusal;
  const v_cacheKeepaliveMisses = decodeTime(raw["cacheKeepaliveMisses"]);
  if (v_cacheKeepaliveMisses instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cacheKeepalivePartials")) return refusal;
  const v_cacheKeepalivePartials = decodeTime(raw["cacheKeepalivePartials"]);
  if (v_cacheKeepalivePartials instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cacheKeepaliveRetryableErrors")) return refusal;
  const v_cacheKeepaliveRetryableErrors = decodeTime(raw["cacheKeepaliveRetryableErrors"]);
  if (v_cacheKeepaliveRetryableErrors instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cacheKeepaliveTerminalErrors")) return refusal;
  const v_cacheKeepaliveTerminalErrors = decodeTime(raw["cacheKeepaliveTerminalErrors"]);
  if (v_cacheKeepaliveTerminalErrors instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cacheKeepalivePreemptions")) return refusal;
  const v_cacheKeepalivePreemptions = decodeTime(raw["cacheKeepalivePreemptions"]);
  if (v_cacheKeepalivePreemptions instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cacheKeepaliveUsageObservations")) return refusal;
  const v_cacheKeepaliveUsageObservations = decodeTime(raw["cacheKeepaliveUsageObservations"]);
  if (v_cacheKeepaliveUsageObservations instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cacheKeepaliveInputTokens")) return refusal;
  const v_cacheKeepaliveInputTokens = decodeTime(raw["cacheKeepaliveInputTokens"]);
  if (v_cacheKeepaliveInputTokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cacheKeepaliveOutputTokens")) return refusal;
  const v_cacheKeepaliveOutputTokens = decodeTime(raw["cacheKeepaliveOutputTokens"]);
  if (v_cacheKeepaliveOutputTokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cacheKeepaliveReasoningTokens")) return refusal;
  const v_cacheKeepaliveReasoningTokens = decodeTime(raw["cacheKeepaliveReasoningTokens"]);
  if (v_cacheKeepaliveReasoningTokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cacheKeepaliveHitTokens")) return refusal;
  const v_cacheKeepaliveHitTokens = decodeTime(raw["cacheKeepaliveHitTokens"]);
  if (v_cacheKeepaliveHitTokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cacheKeepaliveMissTokens")) return refusal;
  const v_cacheKeepaliveMissTokens = decodeTime(raw["cacheKeepaliveMissTokens"]);
  if (v_cacheKeepaliveMissTokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cacheKeepaliveDurationMs")) return refusal;
  const v_cacheKeepaliveDurationMs = decodeTime(raw["cacheKeepaliveDurationMs"]);
  if (v_cacheKeepaliveDurationMs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cacheKeepaliveDurationObservations")) return refusal;
  const v_cacheKeepaliveDurationObservations = decodeTime(raw["cacheKeepaliveDurationObservations"]);
  if (v_cacheKeepaliveDurationObservations instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cacheKeepaliveIntervalMs")) return refusal;
  const v_cacheKeepaliveIntervalMs = decodeTime(raw["cacheKeepaliveIntervalMs"]);
  if (v_cacheKeepaliveIntervalMs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cacheKeepaliveIntervalObservations")) return refusal;
  const v_cacheKeepaliveIntervalObservations = decodeTime(raw["cacheKeepaliveIntervalObservations"]);
  if (v_cacheKeepaliveIntervalObservations instanceof Refusal) return refusal;
  const v_cacheKeepaliveSourceAgeMs = Object.hasOwn(raw, "cacheKeepaliveSourceAgeMs") ? decodeTime(raw["cacheKeepaliveSourceAgeMs"]) : undefined;
  if (v_cacheKeepaliveSourceAgeMs instanceof Refusal) return refusal;
  const v_cacheKeepaliveSourceAgeObservations = Object.hasOwn(raw, "cacheKeepaliveSourceAgeObservations") ? decodeTime(raw["cacheKeepaliveSourceAgeObservations"]) : undefined;
  if (v_cacheKeepaliveSourceAgeObservations instanceof Refusal) return refusal;
  const v_searchRequests = Object.hasOwn(raw, "searchRequests") ? decodeTime(raw["searchRequests"]) : undefined;
  if (v_searchRequests instanceof Refusal) return refusal;
  const v_fetchRequests = Object.hasOwn(raw, "fetchRequests") ? decodeTime(raw["fetchRequests"]) : undefined;
  if (v_fetchRequests instanceof Refusal) return refusal;
  return { requests: v_requests, errors: v_errors, blockingErrors: v_blockingErrors, transientErrors: v_transientErrors, completedRequests: v_completedRequests, completionObservations: v_completionObservations, usageObservations: v_usageObservations, inputTokens: v_inputTokens, outputTokens: v_outputTokens, reasoningTokens: v_reasoningTokens, cacheHitTokens: v_cacheHitTokens, cacheMissTokens: v_cacheMissTokens, cacheObservations: v_cacheObservations, explicitCacheObservations: v_explicitCacheObservations, derivedCacheObservations: v_derivedCacheObservations, absentCacheObservations: v_absentCacheObservations, coldCacheRequests: v_coldCacheRequests, hotCacheRequests: v_hotCacheRequests, durationMs: v_durationMs, durationObservations: v_durationObservations, requestBytes: v_requestBytes, requestShapeObservations: v_requestShapeObservations, inputItemCount: v_inputItemCount, toolCount: v_toolCount, systemBlockCount: v_systemBlockCount, previousResponseRequests: v_previousResponseRequests, compatibilityFixes: v_compatibilityFixes, streamingRequests: v_streamingRequests, cacheKeepaliveRequests: v_cacheKeepaliveRequests, cacheKeepaliveHits: v_cacheKeepaliveHits, cacheKeepaliveMisses: v_cacheKeepaliveMisses, cacheKeepalivePartials: v_cacheKeepalivePartials, cacheKeepaliveRetryableErrors: v_cacheKeepaliveRetryableErrors, cacheKeepaliveTerminalErrors: v_cacheKeepaliveTerminalErrors, cacheKeepalivePreemptions: v_cacheKeepalivePreemptions, cacheKeepaliveUsageObservations: v_cacheKeepaliveUsageObservations, cacheKeepaliveInputTokens: v_cacheKeepaliveInputTokens, cacheKeepaliveOutputTokens: v_cacheKeepaliveOutputTokens, cacheKeepaliveReasoningTokens: v_cacheKeepaliveReasoningTokens, cacheKeepaliveHitTokens: v_cacheKeepaliveHitTokens, cacheKeepaliveMissTokens: v_cacheKeepaliveMissTokens, cacheKeepaliveDurationMs: v_cacheKeepaliveDurationMs, cacheKeepaliveDurationObservations: v_cacheKeepaliveDurationObservations, cacheKeepaliveIntervalMs: v_cacheKeepaliveIntervalMs, cacheKeepaliveIntervalObservations: v_cacheKeepaliveIntervalObservations, ...(v_cacheKeepaliveSourceAgeMs === undefined ? {} : { cacheKeepaliveSourceAgeMs: v_cacheKeepaliveSourceAgeMs }), ...(v_cacheKeepaliveSourceAgeObservations === undefined ? {} : { cacheKeepaliveSourceAgeObservations: v_cacheKeepaliveSourceAgeObservations }), ...(v_searchRequests === undefined ? {} : { searchRequests: v_searchRequests }), ...(v_fetchRequests === undefined ? {} : { fetchRequests: v_fetchRequests }) };
}

export type T_Point = { readonly startMs: T_Time; readonly totals: T_Totals };

export function decodePoint(raw: unknown): T_Point | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["startMs", "totals"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "startMs")) return refusal;
  const v_startMs = decodeTime(raw["startMs"]);
  if (v_startMs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "totals")) return refusal;
  const v_totals = decodeTotals(raw["totals"]);
  if (v_totals instanceof Refusal) return refusal;
  return { startMs: v_startMs, totals: v_totals };
}

export type T_Timeline = readonly T_Point[];

export function decodeTimeline(raw: unknown): T_Timeline | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Point>();
  for (const item of raw) {
    const value = decodePoint(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}
