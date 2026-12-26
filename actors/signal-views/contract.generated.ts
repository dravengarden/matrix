// Generated from contract.tsp. Do not edit.
export * from "./contract.part2.generated.ts";
import { Refusal, record, refusal, type T_Time, decodeTime, type T_Counter, decodeCounter, array, type T_Flag, decodeFlag, type T_Label, decodeLabel, type T_CatalogTag, decodeCatalogTag, type T_Family, decodeFamily, type T_Labels, decodeLabels, type T_Maybe, decodeMaybe, type T_Sources, decodeSources, type T_OptionalTime, decodeOptionalTime, type T_Notice, decodeNotice, type T_Status, decodeStatus, type T_DigestTag, decodeDigestTag, type T_Builds, decodeBuilds, type T_Dimensions, decodeDimensions, type T_OverviewTag, decodeOverviewTag, type T_Span, decodeSpan, type T_TraceTag, decodeTraceTag, type T_IncidentsTag, decodeIncidentsTag, type T_IncidentRows, decodeIncidentRows, type T_UiTag, decodeUiTag, type T_Rollups, decodeRollups, type T_FindTag, decodeFindTag, type T_Anomalies, decodeAnomalies, type T_JournalTag, decodeJournalTag, type T_QueryTag, decodeQueryTag, type T_Verdict, decodeVerdict, type T_LockTag, decodeLockTag } from "./contract.part2.generated.ts";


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

export type T_Overview = { readonly tag: T_OverviewTag; readonly filters: T_Filters; readonly window: T_Window; readonly bucket_ms: T_Time; readonly include_trends: T_Flag };

export function decodeOverview(raw: unknown): T_Overview | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "filters", "window", "bucket_ms", "include_trends"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeOverviewTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "filters")) return refusal;
  const v_filters = decodeFilters(raw["filters"]);
  if (v_filters instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "window")) return refusal;
  const v_window = decodeWindow(raw["window"]);
  if (v_window instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "bucket_ms")) return refusal;
  const v_bucket_ms = decodeTime(raw["bucket_ms"]);
  if (v_bucket_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "include_trends")) return refusal;
  const v_include_trends = decodeFlag(raw["include_trends"]);
  if (v_include_trends instanceof Refusal) return refusal;
  return { tag: v_tag, filters: v_filters, window: v_window, bucket_ms: v_bucket_ms, include_trends: v_include_trends };
}

export type T_Scoped = { readonly row: T_Span; readonly binding: T_Maybe };

export function decodeScoped(raw: unknown): T_Scoped | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["row", "binding"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "row")) return refusal;
  const v_row = decodeSpan(raw["row"]);
  if (v_row instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "binding")) return refusal;
  const v_binding = decodeMaybe(raw["binding"]);
  if (v_binding instanceof Refusal) return refusal;
  return { row: v_row, binding: v_binding };
}

export type T_ScopedRows = readonly T_Scoped[];

export function decodeScopedRows(raw: unknown): T_ScopedRows | Refusal {
  if (!array(raw) || raw.length > 512) return refusal;
  const values = new Array<T_Scoped>();
  for (const item of raw) {
    const value = decodeScoped(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Trace = { readonly tag: T_TraceTag; readonly spans: T_ScopedRows };

export function decodeTrace(raw: unknown): T_Trace | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "spans"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeTraceTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "spans")) return refusal;
  const v_spans = decodeScopedRows(raw["spans"]);
  if (v_spans instanceof Refusal) return refusal;
  return { tag: v_tag, spans: v_spans };
}

export type T_Incidents = { readonly tag: T_IncidentsTag; readonly from_ms: T_Time; readonly to_ms: T_Time; readonly floor_inside_window: T_Flag; readonly rows: T_IncidentRows };

export function decodeIncidents(raw: unknown): T_Incidents | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "from_ms", "to_ms", "floor_inside_window", "rows"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeIncidentsTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "from_ms")) return refusal;
  const v_from_ms = decodeTime(raw["from_ms"]);
  if (v_from_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "to_ms")) return refusal;
  const v_to_ms = decodeTime(raw["to_ms"]);
  if (v_to_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "floor_inside_window")) return refusal;
  const v_floor_inside_window = decodeFlag(raw["floor_inside_window"]);
  if (v_floor_inside_window instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "rows")) return refusal;
  const v_rows = decodeIncidentRows(raw["rows"]);
  if (v_rows instanceof Refusal) return refusal;
  return { tag: v_tag, from_ms: v_from_ms, to_ms: v_to_ms, floor_inside_window: v_floor_inside_window, rows: v_rows };
}

export type T_Ui = { readonly tag: T_UiTag; readonly rows: T_Rollups };

export function decodeUi(raw: unknown): T_Ui | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "rows"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeUiTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "rows")) return refusal;
  const v_rows = decodeRollups(raw["rows"]);
  if (v_rows instanceof Refusal) return refusal;
  return { tag: v_tag, rows: v_rows };
}

export type T_Find = { readonly tag: T_FindTag; readonly items: T_Anomalies; readonly omitted_items: T_Time; readonly issues: T_Labels; readonly oldest_record_ms: T_OptionalTime; readonly truncated: T_Flag; readonly retention_limited: T_Flag };

export function decodeFind(raw: unknown): T_Find | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "items", "omitted_items", "issues", "oldest_record_ms", "truncated", "retention_limited"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeFindTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "items")) return refusal;
  const v_items = decodeAnomalies(raw["items"]);
  if (v_items instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "omitted_items")) return refusal;
  const v_omitted_items = decodeTime(raw["omitted_items"]);
  if (v_omitted_items instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "issues")) return refusal;
  const v_issues = decodeLabels(raw["issues"]);
  if (v_issues instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "oldest_record_ms")) return refusal;
  const v_oldest_record_ms = decodeOptionalTime(raw["oldest_record_ms"]);
  if (v_oldest_record_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "truncated")) return refusal;
  const v_truncated = decodeFlag(raw["truncated"]);
  if (v_truncated instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "retention_limited")) return refusal;
  const v_retention_limited = decodeFlag(raw["retention_limited"]);
  if (v_retention_limited instanceof Refusal) return refusal;
  return { tag: v_tag, items: v_items, omitted_items: v_omitted_items, issues: v_issues, oldest_record_ms: v_oldest_record_ms, truncated: v_truncated, retention_limited: v_retention_limited };
}

export type T_JournalRow = { readonly at_ms: T_Time; readonly code: T_Label; readonly severity: T_Label; readonly session_id: T_Maybe };

export function decodeJournalRow(raw: unknown): T_JournalRow | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["at_ms", "code", "severity", "session_id"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "at_ms")) return refusal;
  const v_at_ms = decodeTime(raw["at_ms"]);
  if (v_at_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "code")) return refusal;
  const v_code = decodeLabel(raw["code"]);
  if (v_code instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "severity")) return refusal;
  const v_severity = decodeLabel(raw["severity"]);
  if (v_severity instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "session_id")) return refusal;
  const v_session_id = decodeMaybe(raw["session_id"]);
  if (v_session_id instanceof Refusal) return refusal;
  return { at_ms: v_at_ms, code: v_code, severity: v_severity, session_id: v_session_id };
}

export type T_JournalRows = readonly T_JournalRow[];

export function decodeJournalRows(raw: unknown): T_JournalRows | Refusal {
  if (!array(raw) || raw.length > 201) return refusal;
  const values = new Array<T_JournalRow>();
  for (const item of raw) {
    const value = decodeJournalRow(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Journal = { readonly tag: T_JournalTag; readonly rows: T_JournalRows; readonly from_ms: T_Time; readonly to_ms: T_Time; readonly code: T_Maybe; readonly floor_inside_window: T_Flag };

export function decodeJournal(raw: unknown): T_Journal | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "rows", "from_ms", "to_ms", "code", "floor_inside_window"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeJournalTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "rows")) return refusal;
  const v_rows = decodeJournalRows(raw["rows"]);
  if (v_rows instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "from_ms")) return refusal;
  const v_from_ms = decodeTime(raw["from_ms"]);
  if (v_from_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "to_ms")) return refusal;
  const v_to_ms = decodeTime(raw["to_ms"]);
  if (v_to_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "code")) return refusal;
  const v_code = decodeMaybe(raw["code"]);
  if (v_code instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "floor_inside_window")) return refusal;
  const v_floor_inside_window = decodeFlag(raw["floor_inside_window"]);
  if (v_floor_inside_window instanceof Refusal) return refusal;
  return { tag: v_tag, rows: v_rows, from_ms: v_from_ms, to_ms: v_to_ms, code: v_code, floor_inside_window: v_floor_inside_window };
}

export type T_Operation = "top" | "series" | "compare" | "find";

export function decodeOperation(raw: unknown): T_Operation | Refusal {
  return raw === "top" || raw === "series" || raw === "compare" || raw === "find" ? raw : refusal;
}

export type T_Stat = "count" | "p95" | "sum";

export function decodeStat(raw: unknown): T_Stat | Refusal {
  return raw === "count" || raw === "p95" || raw === "sum" ? raw : refusal;
}

export type T_Query = { readonly tag: T_QueryTag; readonly kind: T_Operation; readonly stat: T_Stat; readonly current: T_Window; readonly baseline?: T_Window; readonly baseline_build?: T_Label; readonly step_ms?: T_Time; readonly pilot: T_Flag; readonly budget_status?: T_Verdict; readonly metrics: T_Labels; readonly filters: T_Filters };

export function decodeQuery(raw: unknown): T_Query | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "kind", "stat", "current", "baseline", "baseline_build", "step_ms", "pilot", "budget_status", "metrics", "filters"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeQueryTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "kind")) return refusal;
  const v_kind = decodeOperation(raw["kind"]);
  if (v_kind instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "stat")) return refusal;
  const v_stat = decodeStat(raw["stat"]);
  if (v_stat instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "current")) return refusal;
  const v_current = decodeWindow(raw["current"]);
  if (v_current instanceof Refusal) return refusal;
  const v_baseline = Object.hasOwn(raw, "baseline") ? decodeWindow(raw["baseline"]) : undefined;
  if (v_baseline instanceof Refusal) return refusal;
  const v_baseline_build = Object.hasOwn(raw, "baseline_build") ? decodeLabel(raw["baseline_build"]) : undefined;
  if (v_baseline_build instanceof Refusal) return refusal;
  const v_step_ms = Object.hasOwn(raw, "step_ms") ? decodeTime(raw["step_ms"]) : undefined;
  if (v_step_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "pilot")) return refusal;
  const v_pilot = decodeFlag(raw["pilot"]);
  if (v_pilot instanceof Refusal) return refusal;
  const v_budget_status = Object.hasOwn(raw, "budget_status") ? decodeVerdict(raw["budget_status"]) : undefined;
  if (v_budget_status instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "metrics")) return refusal;
  const v_metrics = decodeLabels(raw["metrics"]);
  if (v_metrics instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "filters")) return refusal;
  const v_filters = decodeFilters(raw["filters"]);
  if (v_filters instanceof Refusal) return refusal;
  return { tag: v_tag, kind: v_kind, stat: v_stat, current: v_current, ...(v_baseline === undefined ? {} : { baseline: v_baseline }), ...(v_baseline_build === undefined ? {} : { baseline_build: v_baseline_build }), ...(v_step_ms === undefined ? {} : { step_ms: v_step_ms }), pilot: v_pilot, ...(v_budget_status === undefined ? {} : { budget_status: v_budget_status }), metrics: v_metrics, filters: v_filters };
}

export type T_LockGroup = { readonly pool: T_Label; readonly fingerprint: T_Label; readonly count: T_Time; readonly sum_ns: T_Time };

export function decodeLockGroup(raw: unknown): T_LockGroup | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["pool", "fingerprint", "count", "sum_ns"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "pool")) return refusal;
  const v_pool = decodeLabel(raw["pool"]);
  if (v_pool instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "fingerprint")) return refusal;
  const v_fingerprint = decodeLabel(raw["fingerprint"]);
  if (v_fingerprint instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "count")) return refusal;
  const v_count = decodeTime(raw["count"]);
  if (v_count instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "sum_ns")) return refusal;
  const v_sum_ns = decodeTime(raw["sum_ns"]);
  if (v_sum_ns instanceof Refusal) return refusal;
  return { pool: v_pool, fingerprint: v_fingerprint, count: v_count, sum_ns: v_sum_ns };
}

export type T_LockGroups = readonly T_LockGroup[];

export function decodeLockGroups(raw: unknown): T_LockGroups | Refusal {
  if (!array(raw) || raw.length > 256) return refusal;
  const values = new Array<T_LockGroup>();
  for (const item of raw) {
    const value = decodeLockGroup(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Locks = { readonly tag: T_LockTag; readonly metric: T_Label; readonly stat: T_Stat; readonly groups: T_LockGroups; readonly complete: T_Flag };

export function decodeLocks(raw: unknown): T_Locks | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "metric", "stat", "groups", "complete"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeLockTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "metric")) return refusal;
  const v_metric = decodeLabel(raw["metric"]);
  if (v_metric instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "stat")) return refusal;
  const v_stat = decodeStat(raw["stat"]);
  if (v_stat instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "groups")) return refusal;
  const v_groups = decodeLockGroups(raw["groups"]);
  if (v_groups instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "complete")) return refusal;
  const v_complete = decodeFlag(raw["complete"]);
  if (v_complete instanceof Refusal) return refusal;
  return { tag: v_tag, metric: v_metric, stat: v_stat, groups: v_groups, complete: v_complete };
}

export type T_Fact = T_Digest | T_Overview | T_Catalog | T_Trace | T_Incidents | T_Ui | T_Find | T_Journal | T_Query | T_Locks;

export function decodeFact(raw: unknown): T_Fact | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "digest": return decodeDigest(raw);
    case "overview": return decodeOverview(raw);
    case "catalog": return decodeCatalog(raw);
    case "spans": return decodeTrace(raw);
    case "incidents": return decodeIncidents(raw);
    case "ui": return decodeUi(raw);
    case "find": return decodeFind(raw);
    case "journal": return decodeJournal(raw);
    case "latency": return decodeQuery(raw);
    case "locks": return decodeLocks(raw);
    default: return refusal;
  }
}

export type T_Facts = readonly T_Fact[];

export function decodeFacts(raw: unknown): T_Facts | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Fact>();
  for (const item of raw) {
    const value = decodeFact(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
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
