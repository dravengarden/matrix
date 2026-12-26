// Generated from contract.tsp. Do not edit.
export * from "./contract.part2.generated.ts";
import { Refusal, array, refusal, type T_Rank, decodeRank, record, type T_LockTag, decodeLockTag, type T_Time, decodeTime, type T_Label, decodeLabel, type T_Labels, decodeLabels, type T_Maybe, decodeMaybe, type T_Level, decodeLevel, type T_OptionalTime, decodeOptionalTime, type T_Flag, decodeFlag, type T_Family, decodeFamily, type T_Coverage, decodeCoverage, type T_DigestAnswer, decodeDigestAnswer, type T_OverviewAnswer, decodeOverviewAnswer, type T_CatalogAnswer, decodeCatalogAnswer, type T_TraceAnswer, decodeTraceAnswer, type T_IncidentAnswer, decodeIncidentAnswer, type T_UiAnswer, decodeUiAnswer, type T_FindAnswer, decodeFindAnswer, type T_JournalAnswer, decodeJournalAnswer, type T_QueryAnswer, decodeQueryAnswer, brand, type T_CatalogTag, decodeCatalogTag, type T_Sources, decodeSources, type T_Notice, decodeNotice, type T_Status, decodeStatus, type T_DigestTag, decodeDigestTag, type T_Builds, decodeBuilds, type T_Dimensions, decodeDimensions, type T_Rollups, decodeRollups, type T_UiCoverage, decodeUiCoverage, type T_IncidentRows, decodeIncidentRows } from "./contract.part2.generated.ts";


export type T_Ranks = readonly T_Rank[];

export function decodeRanks(raw: unknown): T_Ranks | Refusal {
  if (!array(raw) || raw.length > 256) return refusal;
  const values = new Array<T_Rank>();
  for (const item of raw) {
    const value = decodeRank(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_LocksAnswer = { readonly tag: T_LockTag; readonly value: T_Ranks };

export function decodeLocksAnswer(raw: unknown): T_LocksAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeLockTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeRanks(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_PageTag = "anomaly_page";

export function decodePageTag(raw: unknown): T_PageTag | Refusal {
  return raw === "anomaly_page" ? raw : refusal;
}

export type T_Range = { readonly from_ms: T_Time; readonly to_ms: T_Time; readonly duration_ms: T_Time; readonly bucket_ms: T_Time; readonly source: T_Label; readonly window: T_Label; readonly canonical: T_Label };

export function decodeRange(raw: unknown): T_Range | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["from_ms", "to_ms", "duration_ms", "bucket_ms", "source", "window", "canonical"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "from_ms")) return refusal;
  const v_from_ms = decodeTime(raw["from_ms"]);
  if (v_from_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "to_ms")) return refusal;
  const v_to_ms = decodeTime(raw["to_ms"]);
  if (v_to_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "duration_ms")) return refusal;
  const v_duration_ms = decodeTime(raw["duration_ms"]);
  if (v_duration_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "bucket_ms")) return refusal;
  const v_bucket_ms = decodeTime(raw["bucket_ms"]);
  if (v_bucket_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "source")) return refusal;
  const v_source = decodeLabel(raw["source"]);
  if (v_source instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "window")) return refusal;
  const v_window = decodeLabel(raw["window"]);
  if (v_window instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "canonical")) return refusal;
  const v_canonical = decodeLabel(raw["canonical"]);
  if (v_canonical instanceof Refusal) return refusal;
  return { from_ms: v_from_ms, to_ms: v_to_ms, duration_ms: v_duration_ms, bucket_ms: v_bucket_ms, source: v_source, window: v_window, canonical: v_canonical };
}

export type T_MaybeLabels = T_Labels | null;

export function decodeMaybeLabels(raw: unknown): T_MaybeLabels | Refusal {
  return raw === null ? null : decodeLabels(raw);
}

export type T_UiFilters = { readonly domain: T_MaybeLabels; readonly code: T_Maybe; readonly code_prefix: T_Maybe; readonly level: T_MaybeLabels; readonly surface: T_MaybeLabels; readonly build: T_MaybeLabels; readonly trace_id: T_Maybe };

export function decodeUiFilters(raw: unknown): T_UiFilters | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["domain", "code", "code_prefix", "level", "surface", "build", "trace_id"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "domain")) return refusal;
  const v_domain = decodeMaybeLabels(raw["domain"]);
  if (v_domain instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "code")) return refusal;
  const v_code = decodeMaybe(raw["code"]);
  if (v_code instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "code_prefix")) return refusal;
  const v_code_prefix = decodeMaybe(raw["code_prefix"]);
  if (v_code_prefix instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "level")) return refusal;
  const v_level = decodeMaybeLabels(raw["level"]);
  if (v_level instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "surface")) return refusal;
  const v_surface = decodeMaybeLabels(raw["surface"]);
  if (v_surface instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "build")) return refusal;
  const v_build = decodeMaybeLabels(raw["build"]);
  if (v_build instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "trace_id")) return refusal;
  const v_trace_id = decodeMaybe(raw["trace_id"]);
  if (v_trace_id instanceof Refusal) return refusal;
  return { domain: v_domain, code: v_code, code_prefix: v_code_prefix, level: v_level, surface: v_surface, build: v_build, trace_id: v_trace_id };
}

export type T_Resolved = { readonly window: T_Range; readonly filters: T_UiFilters; readonly limit: T_Time };

export function decodeResolved(raw: unknown): T_Resolved | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["window", "filters", "limit"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "window")) return refusal;
  const v_window = decodeRange(raw["window"]);
  if (v_window instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "filters")) return refusal;
  const v_filters = decodeUiFilters(raw["filters"]);
  if (v_filters instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "limit")) return refusal;
  const v_limit = decodeTime(raw["limit"]);
  if (v_limit instanceof Refusal) return refusal;
  return { window: v_window, filters: v_filters, limit: v_limit };
}

export type T_Item = { readonly ts_ms: T_Time; readonly code: T_Label; readonly domain: T_Label; readonly level: T_Level; readonly surface: T_Label; readonly build: T_Label; readonly trace_id?: T_Label; readonly summary: T_Label };

export function decodeItem(raw: unknown): T_Item | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["ts_ms", "code", "domain", "level", "surface", "build", "trace_id", "summary"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "ts_ms")) return refusal;
  const v_ts_ms = decodeTime(raw["ts_ms"]);
  if (v_ts_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "code")) return refusal;
  const v_code = decodeLabel(raw["code"]);
  if (v_code instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "domain")) return refusal;
  const v_domain = decodeLabel(raw["domain"]);
  if (v_domain instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "level")) return refusal;
  const v_level = decodeLevel(raw["level"]);
  if (v_level instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "surface")) return refusal;
  const v_surface = decodeLabel(raw["surface"]);
  if (v_surface instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "build")) return refusal;
  const v_build = decodeLabel(raw["build"]);
  if (v_build instanceof Refusal) return refusal;
  const v_trace_id = Object.hasOwn(raw, "trace_id") ? decodeLabel(raw["trace_id"]) : undefined;
  if (v_trace_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "summary")) return refusal;
  const v_summary = decodeLabel(raw["summary"]);
  if (v_summary instanceof Refusal) return refusal;
  return { ts_ms: v_ts_ms, code: v_code, domain: v_domain, level: v_level, surface: v_surface, build: v_build, ...(v_trace_id === undefined ? {} : { trace_id: v_trace_id }), summary: v_summary };
}

export type T_Items = readonly T_Item[];

export function decodeItems(raw: unknown): T_Items | Refusal {
  if (!array(raw) || raw.length > 100) return refusal;
  const values = new Array<T_Item>();
  for (const item of raw) {
    const value = decodeItem(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_PageValue = { readonly schema: T_Label; readonly window: T_Label; readonly from_ms: T_Time; readonly to_ms: T_Time; readonly resolved_query: T_Resolved; readonly items: T_Items; readonly oldest_record_ms: T_OptionalTime; readonly retention_limited: T_Flag; readonly truncated: T_Flag; readonly issues: T_Labels; readonly omitted_items: T_Time; readonly next_cursor: T_Maybe; readonly next_hint?: T_Label };

export function decodePageValue(raw: unknown): T_PageValue | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["schema", "window", "from_ms", "to_ms", "resolved_query", "items", "oldest_record_ms", "retention_limited", "truncated", "issues", "omitted_items", "next_cursor", "next_hint"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "schema")) return refusal;
  const v_schema = decodeLabel(raw["schema"]);
  if (v_schema instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "window")) return refusal;
  const v_window = decodeLabel(raw["window"]);
  if (v_window instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "from_ms")) return refusal;
  const v_from_ms = decodeTime(raw["from_ms"]);
  if (v_from_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "to_ms")) return refusal;
  const v_to_ms = decodeTime(raw["to_ms"]);
  if (v_to_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "resolved_query")) return refusal;
  const v_resolved_query = decodeResolved(raw["resolved_query"]);
  if (v_resolved_query instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "items")) return refusal;
  const v_items = decodeItems(raw["items"]);
  if (v_items instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "oldest_record_ms")) return refusal;
  const v_oldest_record_ms = decodeOptionalTime(raw["oldest_record_ms"]);
  if (v_oldest_record_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "retention_limited")) return refusal;
  const v_retention_limited = decodeFlag(raw["retention_limited"]);
  if (v_retention_limited instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "truncated")) return refusal;
  const v_truncated = decodeFlag(raw["truncated"]);
  if (v_truncated instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "issues")) return refusal;
  const v_issues = decodeLabels(raw["issues"]);
  if (v_issues instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "omitted_items")) return refusal;
  const v_omitted_items = decodeTime(raw["omitted_items"]);
  if (v_omitted_items instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "next_cursor")) return refusal;
  const v_next_cursor = decodeMaybe(raw["next_cursor"]);
  if (v_next_cursor instanceof Refusal) return refusal;
  const v_next_hint = Object.hasOwn(raw, "next_hint") ? decodeLabel(raw["next_hint"]) : undefined;
  if (v_next_hint instanceof Refusal) return refusal;
  return { schema: v_schema, window: v_window, from_ms: v_from_ms, to_ms: v_to_ms, resolved_query: v_resolved_query, items: v_items, oldest_record_ms: v_oldest_record_ms, retention_limited: v_retention_limited, truncated: v_truncated, issues: v_issues, omitted_items: v_omitted_items, next_cursor: v_next_cursor, ...(v_next_hint === undefined ? {} : { next_hint: v_next_hint }) };
}

export type T_PageAnswer = { readonly tag: T_PageTag; readonly value: T_PageValue };

export function decodePageAnswer(raw: unknown): T_PageAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodePageTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodePageValue(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_TargetTag = "targets";

export function decodeTargetTag(raw: unknown): T_TargetTag | Refusal {
  return raw === "targets" ? raw : refusal;
}

export type T_Target = { readonly id: T_Label; readonly availability: T_Label; readonly scan: T_Label; readonly reason?: T_Label };

export function decodeTarget(raw: unknown): T_Target | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "availability", "scan", "reason"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "availability")) return refusal;
  const v_availability = decodeLabel(raw["availability"]);
  if (v_availability instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "scan")) return refusal;
  const v_scan = decodeLabel(raw["scan"]);
  if (v_scan instanceof Refusal) return refusal;
  const v_reason = Object.hasOwn(raw, "reason") ? decodeLabel(raw["reason"]) : undefined;
  if (v_reason instanceof Refusal) return refusal;
  return { id: v_id, availability: v_availability, scan: v_scan, ...(v_reason === undefined ? {} : { reason: v_reason }) };
}

export type T_TargetRows = readonly T_Target[];

export function decodeTargetRows(raw: unknown): T_TargetRows | Refusal {
  if (!array(raw) || raw.length > 8) return refusal;
  const values = new Array<T_Target>();
  for (const item of raw) {
    const value = decodeTarget(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Provider = { readonly population: T_Family; readonly acquisition: T_Label; readonly generation: T_Maybe };

export function decodeProvider(raw: unknown): T_Provider | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["population", "acquisition", "generation"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "population")) return refusal;
  const v_population = decodeFamily(raw["population"]);
  if (v_population instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "acquisition")) return refusal;
  const v_acquisition = decodeLabel(raw["acquisition"]);
  if (v_acquisition instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "generation")) return refusal;
  const v_generation = decodeMaybe(raw["generation"]);
  if (v_generation instanceof Refusal) return refusal;
  return { population: v_population, acquisition: v_acquisition, generation: v_generation };
}

export type T_Resources = readonly T_Provider[];

export function decodeResources(raw: unknown): T_Resources | Refusal {
  if (!array(raw) || raw.length > 2) return refusal;
  const values = new Array<T_Provider>();
  for (const item of raw) {
    const value = decodeProvider(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_TargetValue = { readonly targets: T_TargetRows; readonly omitted_targets: T_Time; readonly providers: T_Resources; readonly coverage?: T_Coverage; readonly allow_cursor: T_Flag };

export function decodeTargetValue(raw: unknown): T_TargetValue | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["targets", "omitted_targets", "providers", "coverage", "allow_cursor"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "targets")) return refusal;
  const v_targets = decodeTargetRows(raw["targets"]);
  if (v_targets instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "omitted_targets")) return refusal;
  const v_omitted_targets = decodeTime(raw["omitted_targets"]);
  if (v_omitted_targets instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "providers")) return refusal;
  const v_providers = decodeResources(raw["providers"]);
  if (v_providers instanceof Refusal) return refusal;
  const v_coverage = Object.hasOwn(raw, "coverage") ? decodeCoverage(raw["coverage"]) : undefined;
  if (v_coverage instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "allow_cursor")) return refusal;
  const v_allow_cursor = decodeFlag(raw["allow_cursor"]);
  if (v_allow_cursor instanceof Refusal) return refusal;
  return { targets: v_targets, omitted_targets: v_omitted_targets, providers: v_providers, ...(v_coverage === undefined ? {} : { coverage: v_coverage }), allow_cursor: v_allow_cursor };
}

export type T_TargetAnswer = { readonly tag: T_TargetTag; readonly value: T_TargetValue };

export function decodeTargetAnswer(raw: unknown): T_TargetAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeTargetTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeTargetValue(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_Answer = T_DigestAnswer | T_OverviewAnswer | T_CatalogAnswer | T_TraceAnswer | T_IncidentAnswer | T_UiAnswer | T_FindAnswer | T_JournalAnswer | T_QueryAnswer | T_LocksAnswer | T_PageAnswer | T_TargetAnswer;

export function decodeAnswer(raw: unknown): T_Answer | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "digest": return decodeDigestAnswer(raw);
    case "overview": return decodeOverviewAnswer(raw);
    case "catalog": return decodeCatalogAnswer(raw);
    case "spans": return decodeTraceAnswer(raw);
    case "incidents": return decodeIncidentAnswer(raw);
    case "ui": return decodeUiAnswer(raw);
    case "find": return decodeFindAnswer(raw);
    case "journal": return decodeJournalAnswer(raw);
    case "latency": return decodeQueryAnswer(raw);
    case "locks": return decodeLocksAnswer(raw);
    case "anomaly_page": return decodePageAnswer(raw);
    case "targets": return decodeTargetAnswer(raw);
    default: return refusal;
  }
}

export type T_Counter = number & { readonly [brand]: "SignalViews.Counter" };

export function isCounter(raw: unknown): raw is T_Counter {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 1000000;
}
export function makeCounter(raw: unknown): T_Counter | Refusal {
  return isCounter(raw) ? raw : refusal;
}

export function decodeCounter(raw: unknown): T_Counter | Refusal {
  return makeCounter(raw);
}

export type T_Batch = { readonly page: T_Time; readonly sequence: T_Counter; readonly begun: T_Counter; readonly begun_before: T_Counter; readonly ended: T_Counter; readonly dropped_active: T_Counter; readonly dropped_active_before: T_Counter; readonly dropped_buffer: T_Counter; readonly dropped_buffer_before: T_Counter; readonly pending: T_Counter; readonly pending_before: T_Counter };

export function decodeBatch(raw: unknown): T_Batch | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["page", "sequence", "begun", "begun_before", "ended", "dropped_active", "dropped_active_before", "dropped_buffer", "dropped_buffer_before", "pending", "pending_before"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "page")) return refusal;
  const v_page = decodeTime(raw["page"]);
  if (v_page instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "sequence")) return refusal;
  const v_sequence = decodeCounter(raw["sequence"]);
  if (v_sequence instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "begun")) return refusal;
  const v_begun = decodeCounter(raw["begun"]);
  if (v_begun instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "begun_before")) return refusal;
  const v_begun_before = decodeCounter(raw["begun_before"]);
  if (v_begun_before instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "ended")) return refusal;
  const v_ended = decodeCounter(raw["ended"]);
  if (v_ended instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "dropped_active")) return refusal;
  const v_dropped_active = decodeCounter(raw["dropped_active"]);
  if (v_dropped_active instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "dropped_active_before")) return refusal;
  const v_dropped_active_before = decodeCounter(raw["dropped_active_before"]);
  if (v_dropped_active_before instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "dropped_buffer")) return refusal;
  const v_dropped_buffer = decodeCounter(raw["dropped_buffer"]);
  if (v_dropped_buffer instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "dropped_buffer_before")) return refusal;
  const v_dropped_buffer_before = decodeCounter(raw["dropped_buffer_before"]);
  if (v_dropped_buffer_before instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "pending")) return refusal;
  const v_pending = decodeCounter(raw["pending"]);
  if (v_pending instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "pending_before")) return refusal;
  const v_pending_before = decodeCounter(raw["pending_before"]);
  if (v_pending_before instanceof Refusal) return refusal;
  return { page: v_page, sequence: v_sequence, begun: v_begun, begun_before: v_begun_before, ended: v_ended, dropped_active: v_dropped_active, dropped_active_before: v_dropped_active_before, dropped_buffer: v_dropped_buffer, dropped_buffer_before: v_dropped_buffer_before, pending: v_pending, pending_before: v_pending_before };
}

export type T_Buckets = readonly T_Counter[];

export function decodeBuckets(raw: unknown): T_Buckets | Refusal {
  if (!array(raw) || raw.length > 22) return refusal;
  const values = new Array<T_Counter>();
  for (const item of raw) {
    const value = decodeCounter(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Providers = { readonly controller_logs: T_Flag; readonly frontend_latency: T_Flag; readonly frontend_pilot_scope: T_Label; readonly ui_anomalies: T_Flag; readonly incidents: T_Flag };

export function decodeProviders(raw: unknown): T_Providers | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["controller_logs", "frontend_latency", "frontend_pilot_scope", "ui_anomalies", "incidents"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "controller_logs")) return refusal;
  const v_controller_logs = decodeFlag(raw["controller_logs"]);
  if (v_controller_logs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "frontend_latency")) return refusal;
  const v_frontend_latency = decodeFlag(raw["frontend_latency"]);
  if (v_frontend_latency instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "frontend_pilot_scope")) return refusal;
  const v_frontend_pilot_scope = decodeLabel(raw["frontend_pilot_scope"]);
  if (v_frontend_pilot_scope instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "ui_anomalies")) return refusal;
  const v_ui_anomalies = decodeFlag(raw["ui_anomalies"]);
  if (v_ui_anomalies instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "incidents")) return refusal;
  const v_incidents = decodeFlag(raw["incidents"]);
  if (v_incidents instanceof Refusal) return refusal;
  return { controller_logs: v_controller_logs, frontend_latency: v_frontend_latency, frontend_pilot_scope: v_frontend_pilot_scope, ui_anomalies: v_ui_anomalies, incidents: v_incidents };
}

export type T_Catalog = { readonly tag: T_CatalogTag; readonly population: T_Family; readonly source: T_Label; readonly metric_ids: T_Labels; readonly providers: T_Providers };

export function decodeCatalog(raw: unknown): T_Catalog | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "population", "source", "metric_ids", "providers"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeCatalogTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "population")) return refusal;
  const v_population = decodeFamily(raw["population"]);
  if (v_population instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "source")) return refusal;
  const v_source = decodeLabel(raw["source"]);
  if (v_source instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "metric_ids")) return refusal;
  const v_metric_ids = decodeLabels(raw["metric_ids"]);
  if (v_metric_ids instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "providers")) return refusal;
  const v_providers = decodeProviders(raw["providers"]);
  if (v_providers instanceof Refusal) return refusal;
  return { tag: v_tag, population: v_population, source: v_source, metric_ids: v_metric_ids, providers: v_providers };
}

export type T_Signal = { readonly key: T_Label; readonly code: T_Label; readonly submitted_code: T_Maybe; readonly source: T_Label; readonly path: T_Label; readonly count: T_Time; readonly failures: T_Time; readonly lost: T_Time };

export function decodeSignal(raw: unknown): T_Signal | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["key", "code", "submitted_code", "source", "path", "count", "failures", "lost"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "key")) return refusal;
  const v_key = decodeLabel(raw["key"]);
  if (v_key instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "code")) return refusal;
  const v_code = decodeLabel(raw["code"]);
  if (v_code instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "submitted_code")) return refusal;
  const v_submitted_code = decodeMaybe(raw["submitted_code"]);
  if (v_submitted_code instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "source")) return refusal;
  const v_source = decodeLabel(raw["source"]);
  if (v_source instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "path")) return refusal;
  const v_path = decodeLabel(raw["path"]);
  if (v_path instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "count")) return refusal;
  const v_count = decodeTime(raw["count"]);
  if (v_count instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "failures")) return refusal;
  const v_failures = decodeTime(raw["failures"]);
  if (v_failures instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "lost")) return refusal;
  const v_lost = decodeTime(raw["lost"]);
  if (v_lost instanceof Refusal) return refusal;
  return { key: v_key, code: v_code, submitted_code: v_submitted_code, source: v_source, path: v_path, count: v_count, failures: v_failures, lost: v_lost };
}

export type T_Signals = readonly T_Signal[];

export function decodeSignals(raw: unknown): T_Signals | Refusal {
  if (!array(raw) || raw.length > 3072) return refusal;
  const values = new Array<T_Signal>();
  for (const item of raw) {
    const value = decodeSignal(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Day = { readonly day: T_Time; readonly rows: T_Signals; readonly coverage: T_Sources; readonly settled_at_ms: T_OptionalTime; readonly expected_sources: T_Labels; readonly notice: T_Notice };

export function decodeDay(raw: unknown): T_Day | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["day", "rows", "coverage", "settled_at_ms", "expected_sources", "notice"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "day")) return refusal;
  const v_day = decodeTime(raw["day"]);
  if (v_day instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "rows")) return refusal;
  const v_rows = decodeSignals(raw["rows"]);
  if (v_rows instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "coverage")) return refusal;
  const v_coverage = decodeSources(raw["coverage"]);
  if (v_coverage instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "settled_at_ms")) return refusal;
  const v_settled_at_ms = decodeOptionalTime(raw["settled_at_ms"]);
  if (v_settled_at_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "expected_sources")) return refusal;
  const v_expected_sources = decodeLabels(raw["expected_sources"]);
  if (v_expected_sources instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "notice")) return refusal;
  const v_notice = decodeNotice(raw["notice"]);
  if (v_notice instanceof Refusal) return refusal;
  return { day: v_day, rows: v_rows, coverage: v_coverage, settled_at_ms: v_settled_at_ms, expected_sources: v_expected_sources, notice: v_notice };
}

export type T_Days = readonly T_Day[];

export function decodeDays(raw: unknown): T_Days | Refusal {
  if (!array(raw) || raw.length > 45) return refusal;
  const values = new Array<T_Day>();
  for (const item of raw) {
    const value = decodeDay(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Entry = { readonly key: T_Label; readonly code: T_Label; readonly submitted_code: T_Maybe; readonly status: T_Status; readonly reopened: T_Flag };

export function decodeEntry(raw: unknown): T_Entry | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["key", "code", "submitted_code", "status", "reopened"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "key")) return refusal;
  const v_key = decodeLabel(raw["key"]);
  if (v_key instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "code")) return refusal;
  const v_code = decodeLabel(raw["code"]);
  if (v_code instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "submitted_code")) return refusal;
  const v_submitted_code = decodeMaybe(raw["submitted_code"]);
  if (v_submitted_code instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "status")) return refusal;
  const v_status = decodeStatus(raw["status"]);
  if (v_status instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "reopened")) return refusal;
  const v_reopened = decodeFlag(raw["reopened"]);
  if (v_reopened instanceof Refusal) return refusal;
  return { key: v_key, code: v_code, submitted_code: v_submitted_code, status: v_status, reopened: v_reopened };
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

export type T_Disposition = "fix" | "budget" | "other";

export function decodeDisposition(raw: unknown): T_Disposition | Refusal {
  return raw === "fix" || raw === "budget" || raw === "other" ? raw : refusal;
}

export type T_Policy = { readonly code: T_Label; readonly assigned_to: T_Label; readonly disposition: T_Disposition; readonly budget: T_OptionalTime };

export function decodePolicy(raw: unknown): T_Policy | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["code", "assigned_to", "disposition", "budget"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "code")) return refusal;
  const v_code = decodeLabel(raw["code"]);
  if (v_code instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "assigned_to")) return refusal;
  const v_assigned_to = decodeLabel(raw["assigned_to"]);
  if (v_assigned_to instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "disposition")) return refusal;
  const v_disposition = decodeDisposition(raw["disposition"]);
  if (v_disposition instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "budget")) return refusal;
  const v_budget = decodeOptionalTime(raw["budget"]);
  if (v_budget instanceof Refusal) return refusal;
  return { code: v_code, assigned_to: v_assigned_to, disposition: v_disposition, budget: v_budget };
}

export type T_Policies = readonly T_Policy[];

export function decodePolicies(raw: unknown): T_Policies | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Policy>();
  for (const item of raw) {
    const value = decodePolicy(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Digest = { readonly tag: T_DigestTag; readonly days: T_Days; readonly triage: T_Entries; readonly policies: T_Policies; readonly builds: T_Builds; readonly scoped: T_Flag; readonly day?: T_Time; readonly limit?: T_Time; readonly offset?: T_Time };

export function decodeDigest(raw: unknown): T_Digest | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "days", "triage", "policies", "builds", "scoped", "day", "limit", "offset"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeDigestTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "days")) return refusal;
  const v_days = decodeDays(raw["days"]);
  if (v_days instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "triage")) return refusal;
  const v_triage = decodeEntries(raw["triage"]);
  if (v_triage instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "policies")) return refusal;
  const v_policies = decodePolicies(raw["policies"]);
  if (v_policies instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "builds")) return refusal;
  const v_builds = decodeBuilds(raw["builds"]);
  if (v_builds instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "scoped")) return refusal;
  const v_scoped = decodeFlag(raw["scoped"]);
  if (v_scoped instanceof Refusal) return refusal;
  const v_day = Object.hasOwn(raw, "day") ? decodeTime(raw["day"]) : undefined;
  if (v_day instanceof Refusal) return refusal;
  const v_limit = Object.hasOwn(raw, "limit") ? decodeTime(raw["limit"]) : undefined;
  if (v_limit instanceof Refusal) return refusal;
  const v_offset = Object.hasOwn(raw, "offset") ? decodeTime(raw["offset"]) : undefined;
  if (v_offset instanceof Refusal) return refusal;
  return { tag: v_tag, days: v_days, triage: v_triage, policies: v_policies, builds: v_builds, scoped: v_scoped, ...(v_day === undefined ? {} : { day: v_day }), ...(v_limit === undefined ? {} : { limit: v_limit }), ...(v_offset === undefined ? {} : { offset: v_offset }) };
}

export type T_Filters = { readonly surface: T_Labels; readonly engine: T_Labels; readonly operation: T_Labels; readonly build: T_Labels; readonly milestone: T_Labels; readonly budget_status: T_Labels };

export function decodeFilters(raw: unknown): T_Filters | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["surface", "engine", "operation", "build", "milestone", "budget_status"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "surface")) return refusal;
  const v_surface = decodeLabels(raw["surface"]);
  if (v_surface instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "engine")) return refusal;
  const v_engine = decodeLabels(raw["engine"]);
  if (v_engine instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "operation")) return refusal;
  const v_operation = decodeLabels(raw["operation"]);
  if (v_operation instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "build")) return refusal;
  const v_build = decodeLabels(raw["build"]);
  if (v_build instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "milestone")) return refusal;
  const v_milestone = decodeLabels(raw["milestone"]);
  if (v_milestone instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "budget_status")) return refusal;
  const v_budget_status = decodeLabels(raw["budget_status"]);
  if (v_budget_status instanceof Refusal) return refusal;
  return { surface: v_surface, engine: v_engine, operation: v_operation, build: v_build, milestone: v_milestone, budget_status: v_budget_status };
}

export type T_Point = { readonly at: T_Time; readonly labels: T_Dimensions; readonly buckets: T_Buckets; readonly delivery?: T_Batch };

export function decodePoint(raw: unknown): T_Point | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["at", "labels", "buckets", "delivery"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "at")) return refusal;
  const v_at = decodeTime(raw["at"]);
  if (v_at instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "labels")) return refusal;
  const v_labels = decodeDimensions(raw["labels"]);
  if (v_labels instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "buckets")) return refusal;
  const v_buckets = decodeBuckets(raw["buckets"]);
  if (v_buckets instanceof Refusal) return refusal;
  const v_delivery = Object.hasOwn(raw, "delivery") ? decodeBatch(raw["delivery"]) : undefined;
  if (v_delivery instanceof Refusal) return refusal;
  return { at: v_at, labels: v_labels, buckets: v_buckets, ...(v_delivery === undefined ? {} : { delivery: v_delivery }) };
}

export type T_Points = readonly T_Point[];

export function decodePoints(raw: unknown): T_Points | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Point>();
  for (const item of raw) {
    const value = decodePoint(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_OperationIssues = Readonly<Record<string, T_Labels>>;

export function decodeOperationIssues(raw: unknown): T_OperationIssues | Refusal {
  if (!record(raw) || Object.keys(raw).length > 16) return refusal;
  const values: Record<string, T_Labels> = {};
  for (const key of Object.keys(raw)) {
    if (Object.hasOwn(Object.prototype, key) || !key.isWellFormed() || Array.from(key).length > 200) return refusal;
    const value = decodeLabels(raw[key]);
    if (value instanceof Refusal) return refusal;
    values[key] = value;
  }
  return values;
}

export type T_Window = { readonly from_ms: T_Time; readonly to_ms: T_Time; readonly points: T_Points; readonly issues: T_Labels; readonly operation_issues: T_OperationIssues; readonly truncated: T_Flag };

export function decodeWindow(raw: unknown): T_Window | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["from_ms", "to_ms", "points", "issues", "operation_issues", "truncated"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "from_ms")) return refusal;
  const v_from_ms = decodeTime(raw["from_ms"]);
  if (v_from_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "to_ms")) return refusal;
  const v_to_ms = decodeTime(raw["to_ms"]);
  if (v_to_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "points")) return refusal;
  const v_points = decodePoints(raw["points"]);
  if (v_points instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "issues")) return refusal;
  const v_issues = decodeLabels(raw["issues"]);
  if (v_issues instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "operation_issues")) return refusal;
  const v_operation_issues = decodeOperationIssues(raw["operation_issues"]);
  if (v_operation_issues instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "truncated")) return refusal;
  const v_truncated = decodeFlag(raw["truncated"]);
  if (v_truncated instanceof Refusal) return refusal;
  return { from_ms: v_from_ms, to_ms: v_to_ms, points: v_points, issues: v_issues, operation_issues: v_operation_issues, truncated: v_truncated };
}

export type T_OverviewSections = { readonly anomalies: T_Rollups; readonly ui_anomalies: T_UiCoverage; readonly incidents: T_IncidentRows; readonly floor_inside_window: T_Flag; readonly reserved_bytes: T_Time };

export function decodeOverviewSections(raw: unknown): T_OverviewSections | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["anomalies", "ui_anomalies", "incidents", "floor_inside_window", "reserved_bytes"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "anomalies")) return refusal;
  const v_anomalies = decodeRollups(raw["anomalies"]);
  if (v_anomalies instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "ui_anomalies")) return refusal;
  const v_ui_anomalies = decodeUiCoverage(raw["ui_anomalies"]);
  if (v_ui_anomalies instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "incidents")) return refusal;
  const v_incidents = decodeIncidentRows(raw["incidents"]);
  if (v_incidents instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "floor_inside_window")) return refusal;
  const v_floor_inside_window = decodeFlag(raw["floor_inside_window"]);
  if (v_floor_inside_window instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "reserved_bytes")) return refusal;
  const v_reserved_bytes = decodeTime(raw["reserved_bytes"]);
  if (v_reserved_bytes instanceof Refusal) return refusal;
  return { anomalies: v_anomalies, ui_anomalies: v_ui_anomalies, incidents: v_incidents, floor_inside_window: v_floor_inside_window, reserved_bytes: v_reserved_bytes };
}
