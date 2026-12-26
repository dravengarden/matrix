// Generated from contract.tsp. Do not edit.
export * from "./contract.part1.generated.ts";
import { Refusal, record, refusal, type T_Label, decodeLabel, type T_ScoreRows, decodeScoreRows, array, type T_Budget, decodeBudget, type T_OverviewTag, decodeOverviewTag, type T_Time, decodeTime, type T_Point, decodePoint, type T_Maybe, decodeMaybe, type T_At, decodeAt, type T_Compared, decodeCompared, type T_Measured, decodeMeasured, type T_DrillAnswer, decodeDrillAnswer, brand, type T_CompareTag, decodeCompareTag, type T_Window, decodeWindow, type T_MetricTag, decodeMetricTag, type T_Flag, decodeFlag, type T_DrillTag, decodeDrillTag, type T_Direction, decodeDirection } from "./contract.part1.generated.ts";


export type T_Domain = { readonly domain: T_Label; readonly metrics: T_ScoreRows };

export function decodeDomain(raw: unknown): T_Domain | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["domain", "metrics"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "domain")) return refusal;
  const v_domain = decodeLabel(raw["domain"]);
  if (v_domain instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "metrics")) return refusal;
  const v_metrics = decodeScoreRows(raw["metrics"]);
  if (v_metrics instanceof Refusal) return refusal;
  return { domain: v_domain, metrics: v_metrics };
}

export type T_Domains = readonly T_Domain[];

export function decodeDomains(raw: unknown): T_Domains | Refusal {
  if (!array(raw) || raw.length > 512) return refusal;
  const values = new Array<T_Domain>();
  for (const item of raw) {
    const value = decodeDomain(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_OverviewBody = { readonly schema: T_Label; readonly domains: T_Domains; readonly budget: T_Budget };

export function decodeOverviewBody(raw: unknown): T_OverviewBody | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["schema", "domains", "budget"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "schema")) return refusal;
  const v_schema = decodeLabel(raw["schema"]);
  if (v_schema instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "domains")) return refusal;
  const v_domains = decodeDomains(raw["domains"]);
  if (v_domains instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "budget")) return refusal;
  const v_budget = decodeBudget(raw["budget"]);
  if (v_budget instanceof Refusal) return refusal;
  return { schema: v_schema, domains: v_domains, budget: v_budget };
}

export type T_OverviewAnswer = { readonly tag: T_OverviewTag; readonly value: T_OverviewBody };

export function decodeOverviewAnswer(raw: unknown): T_OverviewAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeOverviewTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeOverviewBody(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_HealthTag = "health";

export function decodeHealthTag(raw: unknown): T_HealthTag | Refusal {
  return raw === "health" ? raw : refusal;
}

export type T_LaneSummary = { readonly lane: T_Label; readonly family: T_Label; readonly emitted: T_Time; readonly dropped: T_Time; readonly lag_ms_p95: T_Point };

export function decodeLaneSummary(raw: unknown): T_LaneSummary | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["lane", "family", "emitted", "dropped", "lag_ms_p95"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "lane")) return refusal;
  const v_lane = decodeLabel(raw["lane"]);
  if (v_lane instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "family")) return refusal;
  const v_family = decodeLabel(raw["family"]);
  if (v_family instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "emitted")) return refusal;
  const v_emitted = decodeTime(raw["emitted"]);
  if (v_emitted instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "dropped")) return refusal;
  const v_dropped = decodeTime(raw["dropped"]);
  if (v_dropped instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "lag_ms_p95")) return refusal;
  const v_lag_ms_p95 = decodePoint(raw["lag_ms_p95"]);
  if (v_lag_ms_p95 instanceof Refusal) return refusal;
  return { lane: v_lane, family: v_family, emitted: v_emitted, dropped: v_dropped, lag_ms_p95: v_lag_ms_p95 };
}

export type T_LaneSummaries = readonly T_LaneSummary[];

export function decodeLaneSummaries(raw: unknown): T_LaneSummaries | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_LaneSummary>();
  for (const item of raw) {
    const value = decodeLaneSummary(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Progress = { readonly family: T_Label; readonly cursor_age_ms: T_Time; readonly rows_projected: T_Time; readonly last_error_code: T_Maybe };

export function decodeProgress(raw: unknown): T_Progress | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["family", "cursor_age_ms", "rows_projected", "last_error_code"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "family")) return refusal;
  const v_family = decodeLabel(raw["family"]);
  if (v_family instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cursor_age_ms")) return refusal;
  const v_cursor_age_ms = decodeTime(raw["cursor_age_ms"]);
  if (v_cursor_age_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "rows_projected")) return refusal;
  const v_rows_projected = decodeTime(raw["rows_projected"]);
  if (v_rows_projected instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "last_error_code")) return refusal;
  const v_last_error_code = decodeMaybe(raw["last_error_code"]);
  if (v_last_error_code instanceof Refusal) return refusal;
  return { family: v_family, cursor_age_ms: v_cursor_age_ms, rows_projected: v_rows_projected, last_error_code: v_last_error_code };
}

export type T_ProgressRows = readonly T_Progress[];

export function decodeProgressRows(raw: unknown): T_ProgressRows | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Progress>();
  for (const item of raw) {
    const value = decodeProgress(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Capture = { readonly emitted_total: T_Time; readonly dropped_total: T_Time; readonly emitted_24h: T_Time; readonly dropped_24h: T_Time };

export function decodeCapture(raw: unknown): T_Capture | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["emitted_total", "dropped_total", "emitted_24h", "dropped_24h"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "emitted_total")) return refusal;
  const v_emitted_total = decodeTime(raw["emitted_total"]);
  if (v_emitted_total instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "dropped_total")) return refusal;
  const v_dropped_total = decodeTime(raw["dropped_total"]);
  if (v_dropped_total instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "emitted_24h")) return refusal;
  const v_emitted_24h = decodeTime(raw["emitted_24h"]);
  if (v_emitted_24h instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "dropped_24h")) return refusal;
  const v_dropped_24h = decodeTime(raw["dropped_24h"]);
  if (v_dropped_24h instanceof Refusal) return refusal;
  return { emitted_total: v_emitted_total, dropped_total: v_dropped_total, emitted_24h: v_emitted_24h, dropped_24h: v_dropped_24h };
}

export type T_HealthBody = { readonly schema: T_Label; readonly lanes_24h: T_LaneSummaries; readonly projectors: T_ProgressRows; readonly capture: T_Capture; readonly oldest_unsent_age_ms: T_At };

export function decodeHealthBody(raw: unknown): T_HealthBody | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["schema", "lanes_24h", "projectors", "capture", "oldest_unsent_age_ms"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "schema")) return refusal;
  const v_schema = decodeLabel(raw["schema"]);
  if (v_schema instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "lanes_24h")) return refusal;
  const v_lanes_24h = decodeLaneSummaries(raw["lanes_24h"]);
  if (v_lanes_24h instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "projectors")) return refusal;
  const v_projectors = decodeProgressRows(raw["projectors"]);
  if (v_projectors instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "capture")) return refusal;
  const v_capture = decodeCapture(raw["capture"]);
  if (v_capture instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "oldest_unsent_age_ms")) return refusal;
  const v_oldest_unsent_age_ms = decodeAt(raw["oldest_unsent_age_ms"]);
  if (v_oldest_unsent_age_ms instanceof Refusal) return refusal;
  return { schema: v_schema, lanes_24h: v_lanes_24h, projectors: v_projectors, capture: v_capture, oldest_unsent_age_ms: v_oldest_unsent_age_ms };
}

export type T_HealthAnswer = { readonly tag: T_HealthTag; readonly value: T_HealthBody };

export function decodeHealthAnswer(raw: unknown): T_HealthAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeHealthTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeHealthBody(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_Answer = T_Compared | T_Measured | T_DrillAnswer | T_OverviewAnswer | T_HealthAnswer;

export function decodeAnswer(raw: unknown): T_Answer | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "compare": return decodeCompared(raw);
    case "metric": return decodeMeasured(raw);
    case "drilldown": return decodeDrillAnswer(raw);
    case "overview": return decodeOverviewAnswer(raw);
    case "health": return decodeHealthAnswer(raw);
    default: return refusal;
  }
}

export type T_Bits = number & { readonly [brand]: "EvalViews.Bits" };

export function isBits(raw: unknown): raw is T_Bits {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 64;
}
export function makeBits(raw: unknown): T_Bits | Refusal {
  return isBits(raw) ? raw : refusal;
}

export function decodeBits(raw: unknown): T_Bits | Refusal {
  return makeBits(raw);
}

export type T_Bin = { readonly bits: T_Bits; readonly count: T_Time };

export function decodeBin(raw: unknown): T_Bin | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["bits", "count"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "bits")) return refusal;
  const v_bits = decodeBits(raw["bits"]);
  if (v_bits instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "count")) return refusal;
  const v_count = decodeTime(raw["count"]);
  if (v_count instanceof Refusal) return refusal;
  return { bits: v_bits, count: v_count };
}

export type T_Signed = number & { readonly [brand]: "EvalViews.Signed" };

export function isSigned(raw: unknown): raw is T_Signed {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= -9007199254740991 && raw <= 9007199254740991;
}
export function makeSigned(raw: unknown): T_Signed | Refusal {
  return isSigned(raw) ? raw : refusal;
}

export function decodeSigned(raw: unknown): T_Signed | Refusal {
  return makeSigned(raw);
}

export type T_Histogram = readonly T_Bin[];

export function decodeHistogram(raw: unknown): T_Histogram | Refusal {
  if (!array(raw) || raw.length > 65) return refusal;
  const values = new Array<T_Bin>();
  for (const item of raw) {
    const value = decodeBin(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Unit = { readonly key: T_Time; readonly numerator: T_Signed; readonly denominator: T_Signed; readonly bins?: T_Histogram };

export function decodeUnit(raw: unknown): T_Unit | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["key", "numerator", "denominator", "bins"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "key")) return refusal;
  const v_key = decodeTime(raw["key"]);
  if (v_key instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "numerator")) return refusal;
  const v_numerator = decodeSigned(raw["numerator"]);
  if (v_numerator instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "denominator")) return refusal;
  const v_denominator = decodeSigned(raw["denominator"]);
  if (v_denominator instanceof Refusal) return refusal;
  const v_bins = Object.hasOwn(raw, "bins") ? decodeHistogram(raw["bins"]) : undefined;
  if (v_bins instanceof Refusal) return refusal;
  return { key: v_key, numerator: v_numerator, denominator: v_denominator, ...(v_bins === undefined ? {} : { bins: v_bins }) };
}

export type T_Units = readonly T_Unit[];

export function decodeUnits(raw: unknown): T_Units | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Unit>();
  for (const item of raw) {
    const value = decodeUnit(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Word = number & { readonly [brand]: "EvalViews.Word" };

export function isWord(raw: unknown): raw is T_Word {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 4294967295;
}
export function makeWord(raw: unknown): T_Word | Refusal {
  return isWord(raw) ? raw : refusal;
}

export function decodeWord(raw: unknown): T_Word | Refusal {
  return makeWord(raw);
}

export type T_Seed = { readonly lo: T_Word; readonly hi: T_Word };

export function decodeSeed(raw: unknown): T_Seed | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["lo", "hi"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "lo")) return refusal;
  const v_lo = decodeWord(raw["lo"]);
  if (v_lo instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "hi")) return refusal;
  const v_hi = decodeWord(raw["hi"]);
  if (v_hi instanceof Refusal) return refusal;
  return { lo: v_lo, hi: v_hi };
}

export type T_Cell = { readonly units: T_Units; readonly events: T_Time; readonly missing: T_Time; readonly excluded: T_Time; readonly seed?: T_Seed };

export function decodeCell(raw: unknown): T_Cell | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["units", "events", "missing", "excluded", "seed"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "units")) return refusal;
  const v_units = decodeUnits(raw["units"]);
  if (v_units instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "events")) return refusal;
  const v_events = decodeTime(raw["events"]);
  if (v_events instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "missing")) return refusal;
  const v_missing = decodeTime(raw["missing"]);
  if (v_missing instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "excluded")) return refusal;
  const v_excluded = decodeTime(raw["excluded"]);
  if (v_excluded instanceof Refusal) return refusal;
  const v_seed = Object.hasOwn(raw, "seed") ? decodeSeed(raw["seed"]) : undefined;
  if (v_seed instanceof Refusal) return refusal;
  return { units: v_units, events: v_events, missing: v_missing, excluded: v_excluded, ...(v_seed === undefined ? {} : { seed: v_seed }) };
}

export type T_Total = T_Cell | null;

export function decodeTotal(raw: unknown): T_Total | Refusal {
  return raw === null ? null : decodeCell(raw);
}

export type T_Bucket = { readonly at: T_Time; readonly cell: T_Total };

export function decodeBucket(raw: unknown): T_Bucket | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["at", "cell"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "at")) return refusal;
  const v_at = decodeTime(raw["at"]);
  if (v_at instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cell")) return refusal;
  const v_cell = decodeTotal(raw["cell"]);
  if (v_cell instanceof Refusal) return refusal;
  return { at: v_at, cell: v_cell };
}

export type T_Buckets = readonly T_Bucket[];

export function decodeBuckets(raw: unknown): T_Buckets | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Bucket>();
  for (const item of raw) {
    const value = decodeBucket(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Statistic = "ratio" | "proportion" | "mean_per_unit" | "quantile";

export function decodeStatistic(raw: unknown): T_Statistic | Refusal {
  return raw === "ratio" || raw === "proportion" || raw === "mean_per_unit" || raw === "quantile" ? raw : refusal;
}

export type T_Metric = { readonly id: T_Label; readonly statistic: T_Statistic; readonly min_units: T_Time; readonly quantile?: T_Time; readonly scale?: T_Time };

export function decodeMetric(raw: unknown): T_Metric | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "statistic", "min_units", "quantile", "scale"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "statistic")) return refusal;
  const v_statistic = decodeStatistic(raw["statistic"]);
  if (v_statistic instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "min_units")) return refusal;
  const v_min_units = decodeTime(raw["min_units"]);
  if (v_min_units instanceof Refusal) return refusal;
  const v_quantile = Object.hasOwn(raw, "quantile") ? decodeTime(raw["quantile"]) : undefined;
  if (v_quantile instanceof Refusal) return refusal;
  const v_scale = Object.hasOwn(raw, "scale") ? decodeTime(raw["scale"]) : undefined;
  if (v_scale instanceof Refusal) return refusal;
  return { id: v_id, statistic: v_statistic, min_units: v_min_units, ...(v_quantile === undefined ? {} : { quantile: v_quantile }), ...(v_scale === undefined ? {} : { scale: v_scale }) };
}

export type T_Compare = { readonly tag: T_CompareTag; readonly metric: T_Metric; readonly a: T_Total; readonly b: T_Total; readonly seed?: T_Seed; readonly remaining: T_Time };

export function decodeCompare(raw: unknown): T_Compare | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "metric", "a", "b", "seed", "remaining"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeCompareTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "metric")) return refusal;
  const v_metric = decodeMetric(raw["metric"]);
  if (v_metric instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "a")) return refusal;
  const v_a = decodeTotal(raw["a"]);
  if (v_a instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "b")) return refusal;
  const v_b = decodeTotal(raw["b"]);
  if (v_b instanceof Refusal) return refusal;
  const v_seed = Object.hasOwn(raw, "seed") ? decodeSeed(raw["seed"]) : undefined;
  if (v_seed instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "remaining")) return refusal;
  const v_remaining = decodeTime(raw["remaining"]);
  if (v_remaining instanceof Refusal) return refusal;
  return { tag: v_tag, metric: v_metric, a: v_a, b: v_b, ...(v_seed === undefined ? {} : { seed: v_seed }), remaining: v_remaining };
}

export type T_Group = { readonly value: T_Maybe; readonly buckets: T_Buckets };

export function decodeGroup(raw: unknown): T_Group | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["value", "buckets"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeMaybe(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "buckets")) return refusal;
  const v_buckets = decodeBuckets(raw["buckets"]);
  if (v_buckets instanceof Refusal) return refusal;
  return { value: v_value, buckets: v_buckets };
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

export type T_Days = { readonly baseline: T_Window; readonly previous: T_Buckets; readonly current: T_Buckets };

export function decodeDays(raw: unknown): T_Days | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["baseline", "previous", "current"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "baseline")) return refusal;
  const v_baseline = decodeWindow(raw["baseline"]);
  if (v_baseline instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "previous")) return refusal;
  const v_previous = decodeBuckets(raw["previous"]);
  if (v_previous instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "current")) return refusal;
  const v_current = decodeBuckets(raw["current"]);
  if (v_current instanceof Refusal) return refusal;
  return { baseline: v_baseline, previous: v_previous, current: v_current };
}

export type T_NullableDays = T_Days | null;

export function decodeNullableDays(raw: unknown): T_NullableDays | Refusal {
  return raw === null ? null : decodeDays(raw);
}

export type T_SeriesQuery = { readonly tag: T_MetricTag; readonly metric: T_Metric; readonly total: T_Total; readonly remaining: T_Time; readonly groups?: T_Groups; readonly by: T_Flag; readonly window: T_Window; readonly step: T_Time; readonly watermark: T_Time; readonly distribution?: T_Label; readonly control?: T_NullableDays };

export function decodeSeriesQuery(raw: unknown): T_SeriesQuery | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "metric", "total", "remaining", "groups", "by", "window", "step", "watermark", "distribution", "control"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeMetricTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "metric")) return refusal;
  const v_metric = decodeMetric(raw["metric"]);
  if (v_metric instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "total")) return refusal;
  const v_total = decodeTotal(raw["total"]);
  if (v_total instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "remaining")) return refusal;
  const v_remaining = decodeTime(raw["remaining"]);
  if (v_remaining instanceof Refusal) return refusal;
  const v_groups = Object.hasOwn(raw, "groups") ? decodeGroups(raw["groups"]) : undefined;
  if (v_groups instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "by")) return refusal;
  const v_by = decodeFlag(raw["by"]);
  if (v_by instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "window")) return refusal;
  const v_window = decodeWindow(raw["window"]);
  if (v_window instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "step")) return refusal;
  const v_step = decodeTime(raw["step"]);
  if (v_step instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "watermark")) return refusal;
  const v_watermark = decodeTime(raw["watermark"]);
  if (v_watermark instanceof Refusal) return refusal;
  const v_distribution = Object.hasOwn(raw, "distribution") ? decodeLabel(raw["distribution"]) : undefined;
  if (v_distribution instanceof Refusal) return refusal;
  const v_control = Object.hasOwn(raw, "control") ? decodeNullableDays(raw["control"]) : undefined;
  if (v_control instanceof Refusal) return refusal;
  return { tag: v_tag, metric: v_metric, total: v_total, remaining: v_remaining, ...(v_groups === undefined ? {} : { groups: v_groups }), by: v_by, window: v_window, step: v_step, watermark: v_watermark, ...(v_distribution === undefined ? {} : { distribution: v_distribution }), ...(v_control === undefined ? {} : { control: v_control }) };
}

export type T_Stratum = { readonly value: T_Maybe; readonly cell: T_Cell };

export function decodeStratum(raw: unknown): T_Stratum | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["value", "cell"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeMaybe(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cell")) return refusal;
  const v_cell = decodeCell(raw["cell"]);
  if (v_cell instanceof Refusal) return refusal;
  return { value: v_value, cell: v_cell };
}

export type T_Strata = readonly T_Stratum[];

export function decodeStrata(raw: unknown): T_Strata | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Stratum>();
  for (const item of raw) {
    const value = decodeStratum(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Drill = { readonly tag: T_DrillTag; readonly metric: T_Metric; readonly strata: T_Strata; readonly direction: T_Direction; readonly remaining: T_Time };

export function decodeDrill(raw: unknown): T_Drill | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "metric", "strata", "direction", "remaining"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeDrillTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "metric")) return refusal;
  const v_metric = decodeMetric(raw["metric"]);
  if (v_metric instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "strata")) return refusal;
  const v_strata = decodeStrata(raw["strata"]);
  if (v_strata instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "direction")) return refusal;
  const v_direction = decodeDirection(raw["direction"]);
  if (v_direction instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "remaining")) return refusal;
  const v_remaining = decodeTime(raw["remaining"]);
  if (v_remaining instanceof Refusal) return refusal;
  return { tag: v_tag, metric: v_metric, strata: v_strata, direction: v_direction, remaining: v_remaining };
}

export type T_Times = readonly T_Time[];

export function decodeTimes(raw: unknown): T_Times | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Time>();
  for (const item of raw) {
    const value = decodeTime(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Score = { readonly metric: T_Metric; readonly domain: T_Label; readonly version: T_Time; readonly role: T_Label; readonly unit: T_Label; readonly direction: T_Direction; readonly lifecycle: T_Label; readonly current: T_Total; readonly previous: T_Total; readonly seed?: T_Seed; readonly updated: T_Times; readonly sparkline?: T_Buckets };

export function decodeScore(raw: unknown): T_Score | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["metric", "domain", "version", "role", "unit", "direction", "lifecycle", "current", "previous", "seed", "updated", "sparkline"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "metric")) return refusal;
  const v_metric = decodeMetric(raw["metric"]);
  if (v_metric instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "domain")) return refusal;
  const v_domain = decodeLabel(raw["domain"]);
  if (v_domain instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "version")) return refusal;
  const v_version = decodeTime(raw["version"]);
  if (v_version instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "role")) return refusal;
  const v_role = decodeLabel(raw["role"]);
  if (v_role instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "unit")) return refusal;
  const v_unit = decodeLabel(raw["unit"]);
  if (v_unit instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "direction")) return refusal;
  const v_direction = decodeDirection(raw["direction"]);
  if (v_direction instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "lifecycle")) return refusal;
  const v_lifecycle = decodeLabel(raw["lifecycle"]);
  if (v_lifecycle instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "current")) return refusal;
  const v_current = decodeTotal(raw["current"]);
  if (v_current instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "previous")) return refusal;
  const v_previous = decodeTotal(raw["previous"]);
  if (v_previous instanceof Refusal) return refusal;
  const v_seed = Object.hasOwn(raw, "seed") ? decodeSeed(raw["seed"]) : undefined;
  if (v_seed instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "updated")) return refusal;
  const v_updated = decodeTimes(raw["updated"]);
  if (v_updated instanceof Refusal) return refusal;
  const v_sparkline = Object.hasOwn(raw, "sparkline") ? decodeBuckets(raw["sparkline"]) : undefined;
  if (v_sparkline instanceof Refusal) return refusal;
  return { metric: v_metric, domain: v_domain, version: v_version, role: v_role, unit: v_unit, direction: v_direction, lifecycle: v_lifecycle, current: v_current, previous: v_previous, ...(v_seed === undefined ? {} : { seed: v_seed }), updated: v_updated, ...(v_sparkline === undefined ? {} : { sparkline: v_sparkline }) };
}

export type T_Scores = readonly T_Score[];

export function decodeScores(raw: unknown): T_Scores | Refusal {
  if (!array(raw) || raw.length > 512) return refusal;
  const values = new Array<T_Score>();
  for (const item of raw) {
    const value = decodeScore(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Overview = { readonly tag: T_OverviewTag; readonly scores: T_Scores; readonly previous: T_Window; readonly remaining: T_Time; readonly watermark: T_Time; readonly emitted: T_Time; readonly dropped: T_Time };

export function decodeOverview(raw: unknown): T_Overview | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "scores", "previous", "remaining", "watermark", "emitted", "dropped"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeOverviewTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "scores")) return refusal;
  const v_scores = decodeScores(raw["scores"]);
  if (v_scores instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "previous")) return refusal;
  const v_previous = decodeWindow(raw["previous"]);
  if (v_previous instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "remaining")) return refusal;
  const v_remaining = decodeTime(raw["remaining"]);
  if (v_remaining instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "watermark")) return refusal;
  const v_watermark = decodeTime(raw["watermark"]);
  if (v_watermark instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "emitted")) return refusal;
  const v_emitted = decodeTime(raw["emitted"]);
  if (v_emitted instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "dropped")) return refusal;
  const v_dropped = decodeTime(raw["dropped"]);
  if (v_dropped instanceof Refusal) return refusal;
  return { tag: v_tag, scores: v_scores, previous: v_previous, remaining: v_remaining, watermark: v_watermark, emitted: v_emitted, dropped: v_dropped };
}

export type T_NullableLag = T_Signed | null;

export function decodeNullableLag(raw: unknown): T_NullableLag | Refusal {
  return raw === null ? null : decodeSigned(raw);
}

export type T_Lane = { readonly lane: T_Label; readonly family: T_Label; readonly emitted: T_Signed; readonly dropped: T_Signed; readonly lag_ms: T_NullableLag };

export function decodeLane(raw: unknown): T_Lane | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["lane", "family", "emitted", "dropped", "lag_ms"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "lane")) return refusal;
  const v_lane = decodeLabel(raw["lane"]);
  if (v_lane instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "family")) return refusal;
  const v_family = decodeLabel(raw["family"]);
  if (v_family instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "emitted")) return refusal;
  const v_emitted = decodeSigned(raw["emitted"]);
  if (v_emitted instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "dropped")) return refusal;
  const v_dropped = decodeSigned(raw["dropped"]);
  if (v_dropped instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "lag_ms")) return refusal;
  const v_lag_ms = decodeNullableLag(raw["lag_ms"]);
  if (v_lag_ms instanceof Refusal) return refusal;
  return { lane: v_lane, family: v_family, emitted: v_emitted, dropped: v_dropped, lag_ms: v_lag_ms };
}

export type T_Lanes = readonly T_Lane[];

export function decodeLanes(raw: unknown): T_Lanes | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Lane>();
  for (const item of raw) {
    const value = decodeLane(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Projector = { readonly family: T_Label; readonly updated_at_ms: T_Time; readonly rows_projected: T_Time; readonly last_error_code: T_Maybe };

export function decodeProjector(raw: unknown): T_Projector | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["family", "updated_at_ms", "rows_projected", "last_error_code"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "family")) return refusal;
  const v_family = decodeLabel(raw["family"]);
  if (v_family instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "updated_at_ms")) return refusal;
  const v_updated_at_ms = decodeTime(raw["updated_at_ms"]);
  if (v_updated_at_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "rows_projected")) return refusal;
  const v_rows_projected = decodeTime(raw["rows_projected"]);
  if (v_rows_projected instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "last_error_code")) return refusal;
  const v_last_error_code = decodeMaybe(raw["last_error_code"]);
  if (v_last_error_code instanceof Refusal) return refusal;
  return { family: v_family, updated_at_ms: v_updated_at_ms, rows_projected: v_rows_projected, last_error_code: v_last_error_code };
}

export type T_Projectors = readonly T_Projector[];

export function decodeProjectors(raw: unknown): T_Projectors | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Projector>();
  for (const item of raw) {
    const value = decodeProjector(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Health = { readonly tag: T_HealthTag; readonly lanes: T_Lanes; readonly projectors: T_Projectors; readonly emitted: T_Time; readonly dropped: T_Time; readonly oldest: T_At };

export function decodeHealth(raw: unknown): T_Health | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "lanes", "projectors", "emitted", "dropped", "oldest"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeHealthTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "lanes")) return refusal;
  const v_lanes = decodeLanes(raw["lanes"]);
  if (v_lanes instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "projectors")) return refusal;
  const v_projectors = decodeProjectors(raw["projectors"]);
  if (v_projectors instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "emitted")) return refusal;
  const v_emitted = decodeTime(raw["emitted"]);
  if (v_emitted instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "dropped")) return refusal;
  const v_dropped = decodeTime(raw["dropped"]);
  if (v_dropped instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "oldest")) return refusal;
  const v_oldest = decodeAt(raw["oldest"]);
  if (v_oldest instanceof Refusal) return refusal;
  return { tag: v_tag, lanes: v_lanes, projectors: v_projectors, emitted: v_emitted, dropped: v_dropped, oldest: v_oldest };
}
