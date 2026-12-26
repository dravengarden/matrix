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

export type T_CompareTag = "compare";

export function decodeCompareTag(raw: unknown): T_CompareTag | Refusal {
  return raw === "compare" ? raw : refusal;
}

export type T_Label = string & { readonly [brand]: "EvalViews.Label" };

export function isLabel(raw: unknown): raw is T_Label {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 512;
}
export function makeLabel(raw: unknown): T_Label | Refusal {
  return isLabel(raw) ? raw : refusal;
}

export function decodeLabel(raw: unknown): T_Label | Refusal {
  return makeLabel(raw);
}

export type T_Value = number & { readonly [brand]: "EvalViews.Value" };

export function isValue(raw: unknown): raw is T_Value {
  return typeof raw === "number" && Number.isFinite(raw);
}
export function makeValue(raw: unknown): T_Value | Refusal {
  return isValue(raw) ? raw : refusal;
}

export function decodeValue(raw: unknown): T_Value | Refusal {
  return makeValue(raw);
}

export type T_Point = T_Value | null;

export function decodePoint(raw: unknown): T_Point | Refusal {
  return raw === null ? null : decodeValue(raw);
}

export type T_Limits = readonly T_Value[];

export function decodeLimits(raw: unknown): T_Limits | Refusal {
  if (!array(raw) || raw.length > 2) return refusal;
  const values = new Array<T_Value>();
  for (const item of raw) {
    const value = decodeValue(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Interval = T_Limits | null;

export function decodeInterval(raw: unknown): T_Interval | Refusal {
  return raw === null ? null : decodeLimits(raw);
}

export type T_Maybe = T_Label | null;

export function decodeMaybe(raw: unknown): T_Maybe | Refusal {
  return raw === null ? null : decodeLabel(raw);
}

export type T_Time = number & { readonly [brand]: "EvalViews.Time" };

export function isTime(raw: unknown): raw is T_Time {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeTime(raw: unknown): T_Time | Refusal {
  return isTime(raw) ? raw : refusal;
}

export function decodeTime(raw: unknown): T_Time | Refusal {
  return makeTime(raw);
}

export type T_Excluded = { readonly no_session_identity: T_Time; readonly measure_absent: T_Time };

export function decodeExcluded(raw: unknown): T_Excluded | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["no_session_identity", "measure_absent"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "no_session_identity")) return refusal;
  const v_no_session_identity = decodeTime(raw["no_session_identity"]);
  if (v_no_session_identity instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "measure_absent")) return refusal;
  const v_measure_absent = decodeTime(raw["measure_absent"]);
  if (v_measure_absent instanceof Refusal) return refusal;
  return { no_session_identity: v_no_session_identity, measure_absent: v_measure_absent };
}

export type T_Summary = { readonly estimate: T_Point; readonly ci: T_Interval; readonly ci_method: T_Maybe; readonly ci_unavailable: T_Maybe; readonly n_units: T_Time; readonly n_events: T_Time; readonly excluded: T_Excluded };

export function decodeSummary(raw: unknown): T_Summary | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["estimate", "ci", "ci_method", "ci_unavailable", "n_units", "n_events", "excluded"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "estimate")) return refusal;
  const v_estimate = decodePoint(raw["estimate"]);
  if (v_estimate instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "ci")) return refusal;
  const v_ci = decodeInterval(raw["ci"]);
  if (v_ci instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "ci_method")) return refusal;
  const v_ci_method = decodeMaybe(raw["ci_method"]);
  if (v_ci_method instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "ci_unavailable")) return refusal;
  const v_ci_unavailable = decodeMaybe(raw["ci_unavailable"]);
  if (v_ci_unavailable instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "n_units")) return refusal;
  const v_n_units = decodeTime(raw["n_units"]);
  if (v_n_units instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "n_events")) return refusal;
  const v_n_events = decodeTime(raw["n_events"]);
  if (v_n_events instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "excluded")) return refusal;
  const v_excluded = decodeExcluded(raw["excluded"]);
  if (v_excluded instanceof Refusal) return refusal;
  return { estimate: v_estimate, ci: v_ci, ci_method: v_ci_method, ci_unavailable: v_ci_unavailable, n_units: v_n_units, n_events: v_n_events, excluded: v_excluded };
}

export type T_Change = { readonly estimate: T_Point; readonly ci: T_Interval; readonly ci_unavailable: T_Maybe };

export function decodeChange(raw: unknown): T_Change | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["estimate", "ci", "ci_unavailable"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "estimate")) return refusal;
  const v_estimate = decodePoint(raw["estimate"]);
  if (v_estimate instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "ci")) return refusal;
  const v_ci = decodeInterval(raw["ci"]);
  if (v_ci instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "ci_unavailable")) return refusal;
  const v_ci_unavailable = decodeMaybe(raw["ci_unavailable"]);
  if (v_ci_unavailable instanceof Refusal) return refusal;
  return { estimate: v_estimate, ci: v_ci, ci_unavailable: v_ci_unavailable };
}

export type T_At = T_Time | null;

export function decodeAt(raw: unknown): T_At | Refusal {
  return raw === null ? null : decodeTime(raw);
}

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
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

export type T_Budget = { readonly points: T_Time; readonly exhausted: T_Labels };

export function decodeBudget(raw: unknown): T_Budget | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["points", "exhausted"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "points")) return refusal;
  const v_points = decodeTime(raw["points"]);
  if (v_points instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "exhausted")) return refusal;
  const v_exhausted = decodeLabels(raw["exhausted"]);
  if (v_exhausted instanceof Refusal) return refusal;
  return { points: v_points, exhausted: v_exhausted };
}

export type T_Comparison = { readonly schema: T_Label; readonly a: T_Summary; readonly b: T_Summary; readonly difference: T_Change; readonly relative: T_Change; readonly shared_units: T_At; readonly observational: T_Flag; readonly budget: T_Budget };

export function decodeComparison(raw: unknown): T_Comparison | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["schema", "a", "b", "difference", "relative", "shared_units", "observational", "budget"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "schema")) return refusal;
  const v_schema = decodeLabel(raw["schema"]);
  if (v_schema instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "a")) return refusal;
  const v_a = decodeSummary(raw["a"]);
  if (v_a instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "b")) return refusal;
  const v_b = decodeSummary(raw["b"]);
  if (v_b instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "difference")) return refusal;
  const v_difference = decodeChange(raw["difference"]);
  if (v_difference instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "relative")) return refusal;
  const v_relative = decodeChange(raw["relative"]);
  if (v_relative instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "shared_units")) return refusal;
  const v_shared_units = decodeAt(raw["shared_units"]);
  if (v_shared_units instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "observational")) return refusal;
  const v_observational = decodeFlag(raw["observational"]);
  if (v_observational instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "budget")) return refusal;
  const v_budget = decodeBudget(raw["budget"]);
  if (v_budget instanceof Refusal) return refusal;
  return { schema: v_schema, a: v_a, b: v_b, difference: v_difference, relative: v_relative, shared_units: v_shared_units, observational: v_observational, budget: v_budget };
}

export type T_Compared = { readonly tag: T_CompareTag; readonly value: T_Comparison };

export function decodeCompared(raw: unknown): T_Compared | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeCompareTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeComparison(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_MetricTag = "metric";

export function decodeMetricTag(raw: unknown): T_MetricTag | Refusal {
  return raw === "metric" ? raw : refusal;
}

export type T_SeriesPoint = { readonly bucket_start_ms: T_Time; readonly estimate: T_Point; readonly ci: T_Interval; readonly ci_unavailable: T_Maybe; readonly n_units: T_Time; readonly partial: T_Flag };

export function decodeSeriesPoint(raw: unknown): T_SeriesPoint | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["bucket_start_ms", "estimate", "ci", "ci_unavailable", "n_units", "partial"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "bucket_start_ms")) return refusal;
  const v_bucket_start_ms = decodeTime(raw["bucket_start_ms"]);
  if (v_bucket_start_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "estimate")) return refusal;
  const v_estimate = decodePoint(raw["estimate"]);
  if (v_estimate instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "ci")) return refusal;
  const v_ci = decodeInterval(raw["ci"]);
  if (v_ci instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "ci_unavailable")) return refusal;
  const v_ci_unavailable = decodeMaybe(raw["ci_unavailable"]);
  if (v_ci_unavailable instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "n_units")) return refusal;
  const v_n_units = decodeTime(raw["n_units"]);
  if (v_n_units instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "partial")) return refusal;
  const v_partial = decodeFlag(raw["partial"]);
  if (v_partial instanceof Refusal) return refusal;
  return { bucket_start_ms: v_bucket_start_ms, estimate: v_estimate, ci: v_ci, ci_unavailable: v_ci_unavailable, n_units: v_n_units, partial: v_partial };
}

export type T_Points = readonly T_SeriesPoint[];

export function decodePoints(raw: unknown): T_Points | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_SeriesPoint>();
  for (const item of raw) {
    const value = decodeSeriesPoint(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Series = { readonly stratum: T_Maybe; readonly points: T_Points };

export function decodeSeries(raw: unknown): T_Series | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["stratum", "points"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "stratum")) return refusal;
  const v_stratum = decodeMaybe(raw["stratum"]);
  if (v_stratum instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "points")) return refusal;
  const v_points = decodePoints(raw["points"]);
  if (v_points instanceof Refusal) return refusal;
  return { stratum: v_stratum, points: v_points };
}

export type T_Lines = readonly T_Series[];

export function decodeLines(raw: unknown): T_Lines | Refusal {
  if (!array(raw) || raw.length > 9) return refusal;
  const values = new Array<T_Series>();
  for (const item of raw) {
    const value = decodeSeries(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Bar = { readonly lower: T_Value; readonly upper: T_Value; readonly count: T_Time };

export function decodeBar(raw: unknown): T_Bar | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["lower", "upper", "count"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "lower")) return refusal;
  const v_lower = decodeValue(raw["lower"]);
  if (v_lower instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "upper")) return refusal;
  const v_upper = decodeValue(raw["upper"]);
  if (v_upper instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "count")) return refusal;
  const v_count = decodeTime(raw["count"]);
  if (v_count instanceof Refusal) return refusal;
  return { lower: v_lower, upper: v_upper, count: v_count };
}

export type T_Bars = readonly T_Bar[];

export function decodeBars(raw: unknown): T_Bars | Refusal {
  if (!array(raw) || raw.length > 65) return refusal;
  const values = new Array<T_Bar>();
  for (const item of raw) {
    const value = decodeBar(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Cumulative = { readonly upper: T_Value; readonly p: T_Value };

export function decodeCumulative(raw: unknown): T_Cumulative | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["upper", "p"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "upper")) return refusal;
  const v_upper = decodeValue(raw["upper"]);
  if (v_upper instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "p")) return refusal;
  const v_p = decodeValue(raw["p"]);
  if (v_p instanceof Refusal) return refusal;
  return { upper: v_upper, p: v_p };
}

export type T_Ecdf = readonly T_Cumulative[];

export function decodeEcdf(raw: unknown): T_Ecdf | Refusal {
  if (!array(raw) || raw.length > 65) return refusal;
  const values = new Array<T_Cumulative>();
  for (const item of raw) {
    const value = decodeCumulative(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Distribution = { readonly measure: T_Label; readonly resolution: T_Label; readonly buckets: T_Bars; readonly ecdf: T_Ecdf };

export function decodeDistribution(raw: unknown): T_Distribution | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["measure", "resolution", "buckets", "ecdf"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "measure")) return refusal;
  const v_measure = decodeLabel(raw["measure"]);
  if (v_measure instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "resolution")) return refusal;
  const v_resolution = decodeLabel(raw["resolution"]);
  if (v_resolution instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "buckets")) return refusal;
  const v_buckets = decodeBars(raw["buckets"]);
  if (v_buckets instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "ecdf")) return refusal;
  const v_ecdf = decodeEcdf(raw["ecdf"]);
  if (v_ecdf instanceof Refusal) return refusal;
  return { measure: v_measure, resolution: v_resolution, buckets: v_buckets, ecdf: v_ecdf };
}

export type T_DistributionAnswer = T_Distribution | null;

export function decodeDistributionAnswer(raw: unknown): T_DistributionAnswer | Refusal {
  return raw === null ? null : decodeDistribution(raw);
}

export type T_Window = { readonly from_ms: T_Time; readonly to_ms: T_Time };

export function decodeWindow(raw: unknown): T_Window | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["from_ms", "to_ms"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "from_ms")) return refusal;
  const v_from_ms = decodeTime(raw["from_ms"]);
  if (v_from_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "to_ms")) return refusal;
  const v_to_ms = decodeTime(raw["to_ms"]);
  if (v_to_ms instanceof Refusal) return refusal;
  return { from_ms: v_from_ms, to_ms: v_to_ms };
}

export type T_LimitPoint = { readonly bucket_start_ms: T_Time; readonly value: T_Point; readonly lcl: T_Point; readonly ucl: T_Point; readonly signal: T_Flag };

export function decodeLimitPoint(raw: unknown): T_LimitPoint | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["bucket_start_ms", "value", "lcl", "ucl", "signal"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "bucket_start_ms")) return refusal;
  const v_bucket_start_ms = decodeTime(raw["bucket_start_ms"]);
  if (v_bucket_start_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodePoint(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "lcl")) return refusal;
  const v_lcl = decodePoint(raw["lcl"]);
  if (v_lcl instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "ucl")) return refusal;
  const v_ucl = decodePoint(raw["ucl"]);
  if (v_ucl instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "signal")) return refusal;
  const v_signal = decodeFlag(raw["signal"]);
  if (v_signal instanceof Refusal) return refusal;
  return { bucket_start_ms: v_bucket_start_ms, value: v_value, lcl: v_lcl, ucl: v_ucl, signal: v_signal };
}

export type T_ControlPoints = readonly T_LimitPoint[];

export function decodeControlPoints(raw: unknown): T_ControlPoints | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_LimitPoint>();
  for (const item of raw) {
    const value = decodeLimitPoint(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Control = { readonly method: T_Label; readonly baseline: T_Window; readonly center: T_Value; readonly points: T_ControlPoints; readonly observational: T_Flag };

export function decodeControl(raw: unknown): T_Control | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["method", "baseline", "center", "points", "observational"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "method")) return refusal;
  const v_method = decodeLabel(raw["method"]);
  if (v_method instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "baseline")) return refusal;
  const v_baseline = decodeWindow(raw["baseline"]);
  if (v_baseline instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "center")) return refusal;
  const v_center = decodeValue(raw["center"]);
  if (v_center instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "points")) return refusal;
  const v_points = decodeControlPoints(raw["points"]);
  if (v_points instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "observational")) return refusal;
  const v_observational = decodeFlag(raw["observational"]);
  if (v_observational instanceof Refusal) return refusal;
  return { method: v_method, baseline: v_baseline, center: v_center, points: v_points, observational: v_observational };
}

export type T_ControlAnswer = T_Control | null;

export function decodeControlAnswer(raw: unknown): T_ControlAnswer | Refusal {
  return raw === null ? null : decodeControl(raw);
}

export type T_MetricBody = { readonly schema: T_Label; readonly summary: T_Summary; readonly series: T_Lines; readonly distribution: T_DistributionAnswer; readonly control: T_ControlAnswer; readonly control_unavailable: T_Maybe; readonly budget: T_Budget };

export function decodeMetricBody(raw: unknown): T_MetricBody | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["schema", "summary", "series", "distribution", "control", "control_unavailable", "budget"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "schema")) return refusal;
  const v_schema = decodeLabel(raw["schema"]);
  if (v_schema instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "summary")) return refusal;
  const v_summary = decodeSummary(raw["summary"]);
  if (v_summary instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "series")) return refusal;
  const v_series = decodeLines(raw["series"]);
  if (v_series instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "distribution")) return refusal;
  const v_distribution = decodeDistributionAnswer(raw["distribution"]);
  if (v_distribution instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "control")) return refusal;
  const v_control = decodeControlAnswer(raw["control"]);
  if (v_control instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "control_unavailable")) return refusal;
  const v_control_unavailable = decodeMaybe(raw["control_unavailable"]);
  if (v_control_unavailable instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "budget")) return refusal;
  const v_budget = decodeBudget(raw["budget"]);
  if (v_budget instanceof Refusal) return refusal;
  return { schema: v_schema, summary: v_summary, series: v_series, distribution: v_distribution, control: v_control, control_unavailable: v_control_unavailable, budget: v_budget };
}

export type T_Measured = { readonly tag: T_MetricTag; readonly value: T_MetricBody };

export function decodeMeasured(raw: unknown): T_Measured | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeMetricTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeMetricBody(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_DrillTag = "drilldown";

export function decodeDrillTag(raw: unknown): T_DrillTag | Refusal {
  return raw === "drilldown" ? raw : refusal;
}

export type T_Row = { readonly value: T_Maybe; readonly estimate: T_Point; readonly ci: T_Interval; readonly ci_unavailable: T_Maybe; readonly shrunk: T_Point; readonly shrunk_unavailable: T_Maybe; readonly n_units: T_Time; readonly n_events: T_Time; readonly excess_share: T_Point };

export function decodeRow(raw: unknown): T_Row | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["value", "estimate", "ci", "ci_unavailable", "shrunk", "shrunk_unavailable", "n_units", "n_events", "excess_share"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeMaybe(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "estimate")) return refusal;
  const v_estimate = decodePoint(raw["estimate"]);
  if (v_estimate instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "ci")) return refusal;
  const v_ci = decodeInterval(raw["ci"]);
  if (v_ci instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "ci_unavailable")) return refusal;
  const v_ci_unavailable = decodeMaybe(raw["ci_unavailable"]);
  if (v_ci_unavailable instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "shrunk")) return refusal;
  const v_shrunk = decodePoint(raw["shrunk"]);
  if (v_shrunk instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "shrunk_unavailable")) return refusal;
  const v_shrunk_unavailable = decodeMaybe(raw["shrunk_unavailable"]);
  if (v_shrunk_unavailable instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "n_units")) return refusal;
  const v_n_units = decodeTime(raw["n_units"]);
  if (v_n_units instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "n_events")) return refusal;
  const v_n_events = decodeTime(raw["n_events"]);
  if (v_n_events instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "excess_share")) return refusal;
  const v_excess_share = decodePoint(raw["excess_share"]);
  if (v_excess_share instanceof Refusal) return refusal;
  return { value: v_value, estimate: v_estimate, ci: v_ci, ci_unavailable: v_ci_unavailable, shrunk: v_shrunk, shrunk_unavailable: v_shrunk_unavailable, n_units: v_n_units, n_events: v_n_events, excess_share: v_excess_share };
}

export type T_Rows = readonly T_Row[];

export function decodeRows(raw: unknown): T_Rows | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Row>();
  for (const item of raw) {
    const value = decodeRow(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Breakdown = { readonly schema: T_Label; readonly rows: T_Rows; readonly budget: T_Budget };

export function decodeBreakdown(raw: unknown): T_Breakdown | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["schema", "rows", "budget"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "schema")) return refusal;
  const v_schema = decodeLabel(raw["schema"]);
  if (v_schema instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "rows")) return refusal;
  const v_rows = decodeRows(raw["rows"]);
  if (v_rows instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "budget")) return refusal;
  const v_budget = decodeBudget(raw["budget"]);
  if (v_budget instanceof Refusal) return refusal;
  return { schema: v_schema, rows: v_rows, budget: v_budget };
}

export type T_DrillAnswer = { readonly tag: T_DrillTag; readonly value: T_Breakdown };

export function decodeDrillAnswer(raw: unknown): T_DrillAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeDrillTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeBreakdown(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_OverviewTag = "overview";

export function decodeOverviewTag(raw: unknown): T_OverviewTag | Refusal {
  return raw === "overview" ? raw : refusal;
}

export type T_Direction = "lower_is_better" | "higher_is_better" | "neutral";

export function decodeDirection(raw: unknown): T_Direction | Refusal {
  return raw === "lower_is_better" || raw === "higher_is_better" || raw === "neutral" ? raw : refusal;
}

export type T_Coverage = { readonly projector_lag_ms: T_At; readonly capture_drop_rate: T_Point; readonly capture_scope: T_Label; readonly excluded_facts: T_Time };

export function decodeCoverage(raw: unknown): T_Coverage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["projector_lag_ms", "capture_drop_rate", "capture_scope", "excluded_facts"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "projector_lag_ms")) return refusal;
  const v_projector_lag_ms = decodeAt(raw["projector_lag_ms"]);
  if (v_projector_lag_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "capture_drop_rate")) return refusal;
  const v_capture_drop_rate = decodePoint(raw["capture_drop_rate"]);
  if (v_capture_drop_rate instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "capture_scope")) return refusal;
  const v_capture_scope = decodeLabel(raw["capture_scope"]);
  if (v_capture_scope instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "excluded_facts")) return refusal;
  const v_excluded_facts = decodeTime(raw["excluded_facts"]);
  if (v_excluded_facts instanceof Refusal) return refusal;
  return { projector_lag_ms: v_projector_lag_ms, capture_drop_rate: v_capture_drop_rate, capture_scope: v_capture_scope, excluded_facts: v_excluded_facts };
}

export type T_Delta = { readonly previous: T_Window; readonly estimate: T_Value; readonly ci: T_Interval; readonly ci_unavailable: T_Maybe; readonly relative: T_Change; readonly observational: T_Flag };

export function decodeDelta(raw: unknown): T_Delta | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["previous", "estimate", "ci", "ci_unavailable", "relative", "observational"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "previous")) return refusal;
  const v_previous = decodeWindow(raw["previous"]);
  if (v_previous instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "estimate")) return refusal;
  const v_estimate = decodeValue(raw["estimate"]);
  if (v_estimate instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "ci")) return refusal;
  const v_ci = decodeInterval(raw["ci"]);
  if (v_ci instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "ci_unavailable")) return refusal;
  const v_ci_unavailable = decodeMaybe(raw["ci_unavailable"]);
  if (v_ci_unavailable instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "relative")) return refusal;
  const v_relative = decodeChange(raw["relative"]);
  if (v_relative instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "observational")) return refusal;
  const v_observational = decodeFlag(raw["observational"]);
  if (v_observational instanceof Refusal) return refusal;
  return { previous: v_previous, estimate: v_estimate, ci: v_ci, ci_unavailable: v_ci_unavailable, relative: v_relative, observational: v_observational };
}

export type T_MaybeDelta = T_Delta | null;

export function decodeMaybeDelta(raw: unknown): T_MaybeDelta | Refusal {
  return raw === null ? null : decodeDelta(raw);
}

export type T_Spark = { readonly bucket_start_ms: T_Time; readonly estimate: T_Point; readonly partial: T_Flag };

export function decodeSpark(raw: unknown): T_Spark | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["bucket_start_ms", "estimate", "partial"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "bucket_start_ms")) return refusal;
  const v_bucket_start_ms = decodeTime(raw["bucket_start_ms"]);
  if (v_bucket_start_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "estimate")) return refusal;
  const v_estimate = decodePoint(raw["estimate"]);
  if (v_estimate instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "partial")) return refusal;
  const v_partial = decodeFlag(raw["partial"]);
  if (v_partial instanceof Refusal) return refusal;
  return { bucket_start_ms: v_bucket_start_ms, estimate: v_estimate, partial: v_partial };
}

export type T_Sparks = readonly T_Spark[];

export function decodeSparks(raw: unknown): T_Sparks | Refusal {
  if (!array(raw) || raw.length > 12) return refusal;
  const values = new Array<T_Spark>();
  for (const item of raw) {
    const value = decodeSpark(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_ScoreRow = { readonly metric: T_Label; readonly version: T_Time; readonly role: T_Label; readonly unit: T_Label; readonly direction: T_Direction; readonly lifecycle: T_Label; readonly estimate: T_Point; readonly ci: T_Interval; readonly ci_method: T_Maybe; readonly ci_unavailable: T_Maybe; readonly n_units: T_Time; readonly n_events: T_Time; readonly excluded: T_Excluded; readonly coverage: T_Coverage; readonly delta: T_MaybeDelta; readonly delta_unavailable: T_Maybe; readonly sparkline?: T_Sparks };

export function decodeScoreRow(raw: unknown): T_ScoreRow | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["metric", "version", "role", "unit", "direction", "lifecycle", "estimate", "ci", "ci_method", "ci_unavailable", "n_units", "n_events", "excluded", "coverage", "delta", "delta_unavailable", "sparkline"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "metric")) return refusal;
  const v_metric = decodeLabel(raw["metric"]);
  if (v_metric instanceof Refusal) return refusal;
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
  if (!Object.hasOwn(raw, "estimate")) return refusal;
  const v_estimate = decodePoint(raw["estimate"]);
  if (v_estimate instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "ci")) return refusal;
  const v_ci = decodeInterval(raw["ci"]);
  if (v_ci instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "ci_method")) return refusal;
  const v_ci_method = decodeMaybe(raw["ci_method"]);
  if (v_ci_method instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "ci_unavailable")) return refusal;
  const v_ci_unavailable = decodeMaybe(raw["ci_unavailable"]);
  if (v_ci_unavailable instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "n_units")) return refusal;
  const v_n_units = decodeTime(raw["n_units"]);
  if (v_n_units instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "n_events")) return refusal;
  const v_n_events = decodeTime(raw["n_events"]);
  if (v_n_events instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "excluded")) return refusal;
  const v_excluded = decodeExcluded(raw["excluded"]);
  if (v_excluded instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "coverage")) return refusal;
  const v_coverage = decodeCoverage(raw["coverage"]);
  if (v_coverage instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "delta")) return refusal;
  const v_delta = decodeMaybeDelta(raw["delta"]);
  if (v_delta instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "delta_unavailable")) return refusal;
  const v_delta_unavailable = decodeMaybe(raw["delta_unavailable"]);
  if (v_delta_unavailable instanceof Refusal) return refusal;
  const v_sparkline = Object.hasOwn(raw, "sparkline") ? decodeSparks(raw["sparkline"]) : undefined;
  if (v_sparkline instanceof Refusal) return refusal;
  return { metric: v_metric, version: v_version, role: v_role, unit: v_unit, direction: v_direction, lifecycle: v_lifecycle, estimate: v_estimate, ci: v_ci, ci_method: v_ci_method, ci_unavailable: v_ci_unavailable, n_units: v_n_units, n_events: v_n_events, excluded: v_excluded, coverage: v_coverage, delta: v_delta, delta_unavailable: v_delta_unavailable, ...(v_sparkline === undefined ? {} : { sparkline: v_sparkline }) };
}

export type T_ScoreRows = readonly T_ScoreRow[];

export function decodeScoreRows(raw: unknown): T_ScoreRows | Refusal {
  if (!array(raw) || raw.length > 512) return refusal;
  const values = new Array<T_ScoreRow>();
  for (const item of raw) {
    const value = decodeScoreRow(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}
