// Generated from contract.tsp. Do not edit.
export * from "./contract.part3.generated.ts";
import { Refusal, record, refusal, type T_OverviewTag, decodeOverviewTag, type T_Filters, decodeFilters, type T_Window, decodeWindow, type T_Time, decodeTime, type T_Flag, decodeFlag, type T_OverviewSections, decodeOverviewSections, type T_Span, decodeSpan, type T_Maybe, decodeMaybe, array, type T_TraceTag, decodeTraceTag, type T_IncidentsTag, decodeIncidentsTag, type T_IncidentRows, decodeIncidentRows, type T_UiTag, decodeUiTag, type T_Rollups, decodeRollups, type T_FindTag, decodeFindTag, type T_Anomalies, decodeAnomalies, type T_Labels, decodeLabels, type T_OptionalTime, decodeOptionalTime, type T_Label, decodeLabel, type T_JournalTag, decodeJournalTag, type T_QueryTag, decodeQueryTag, type T_Verdict, decodeVerdict, type T_LockTag, decodeLockTag, type T_PageTag, decodePageTag, type T_Resolved, decodeResolved, type T_Items, decodeItems, type T_TargetTag, decodeTargetTag, type T_Family, decodeFamily, type T_Digest, decodeDigest, type T_Catalog, decodeCatalog } from "./contract.part3.generated.ts";


export type T_Overview = { readonly tag: T_OverviewTag; readonly filters: T_Filters; readonly window: T_Window; readonly bucket_ms: T_Time; readonly include_trends: T_Flag; readonly sections?: T_OverviewSections };

export function decodeOverview(raw: unknown): T_Overview | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "filters", "window", "bucket_ms", "include_trends", "sections"];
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
  const v_sections = Object.hasOwn(raw, "sections") ? decodeOverviewSections(raw["sections"]) : undefined;
  if (v_sections instanceof Refusal) return refusal;
  return { tag: v_tag, filters: v_filters, window: v_window, bucket_ms: v_bucket_ms, include_trends: v_include_trends, ...(v_sections === undefined ? {} : { sections: v_sections }) };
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

export type T_Query = { readonly tag: T_QueryTag; readonly kind: T_Operation; readonly stat: T_Stat; readonly current: T_Window; readonly baseline?: T_Window; readonly baseline_build?: T_Label; readonly step_ms?: T_Time; readonly pilot: T_Flag; readonly budget_status?: T_Verdict; readonly metrics: T_Labels; readonly filters: T_Filters; readonly platform?: T_Labels; readonly oldest_ms?: T_Time; readonly newest_ms?: T_Time };

export function decodeQuery(raw: unknown): T_Query | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "kind", "stat", "current", "baseline", "baseline_build", "step_ms", "pilot", "budget_status", "metrics", "filters", "platform", "oldest_ms", "newest_ms"];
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
  const v_platform = Object.hasOwn(raw, "platform") ? decodeLabels(raw["platform"]) : undefined;
  if (v_platform instanceof Refusal) return refusal;
  const v_oldest_ms = Object.hasOwn(raw, "oldest_ms") ? decodeTime(raw["oldest_ms"]) : undefined;
  if (v_oldest_ms instanceof Refusal) return refusal;
  const v_newest_ms = Object.hasOwn(raw, "newest_ms") ? decodeTime(raw["newest_ms"]) : undefined;
  if (v_newest_ms instanceof Refusal) return refusal;
  return { tag: v_tag, kind: v_kind, stat: v_stat, current: v_current, ...(v_baseline === undefined ? {} : { baseline: v_baseline }), ...(v_baseline_build === undefined ? {} : { baseline_build: v_baseline_build }), ...(v_step_ms === undefined ? {} : { step_ms: v_step_ms }), pilot: v_pilot, ...(v_budget_status === undefined ? {} : { budget_status: v_budget_status }), metrics: v_metrics, filters: v_filters, ...(v_platform === undefined ? {} : { platform: v_platform }), ...(v_oldest_ms === undefined ? {} : { oldest_ms: v_oldest_ms }), ...(v_newest_ms === undefined ? {} : { newest_ms: v_newest_ms }) };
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

export type T_Page = { readonly tag: T_PageTag; readonly resolved_query: T_Resolved; readonly items: T_Items; readonly cursors: T_Labels; readonly oldest_record_ms: T_OptionalTime; readonly issues: T_Labels; readonly truncated: T_Flag; readonly omitted_items: T_Time };

export function decodePage(raw: unknown): T_Page | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "resolved_query", "items", "cursors", "oldest_record_ms", "issues", "truncated", "omitted_items"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodePageTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "resolved_query")) return refusal;
  const v_resolved_query = decodeResolved(raw["resolved_query"]);
  if (v_resolved_query instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "items")) return refusal;
  const v_items = decodeItems(raw["items"]);
  if (v_items instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cursors")) return refusal;
  const v_cursors = decodeLabels(raw["cursors"]);
  if (v_cursors instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "oldest_record_ms")) return refusal;
  const v_oldest_record_ms = decodeOptionalTime(raw["oldest_record_ms"]);
  if (v_oldest_record_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "issues")) return refusal;
  const v_issues = decodeLabels(raw["issues"]);
  if (v_issues instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "truncated")) return refusal;
  const v_truncated = decodeFlag(raw["truncated"]);
  if (v_truncated instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "omitted_items")) return refusal;
  const v_omitted_items = decodeTime(raw["omitted_items"]);
  if (v_omitted_items instanceof Refusal) return refusal;
  return { tag: v_tag, resolved_query: v_resolved_query, items: v_items, cursors: v_cursors, oldest_record_ms: v_oldest_record_ms, issues: v_issues, truncated: v_truncated, omitted_items: v_omitted_items };
}

export type T_Targets = { readonly tag: T_TargetTag; readonly machines: T_Labels; readonly known: T_Labels; readonly connected: T_Labels; readonly inventory: T_Flag; readonly catalog: T_Flag; readonly population: T_Family; readonly scan: T_Label; readonly reason: T_Maybe; readonly can_continue: T_Flag };

export function decodeTargets(raw: unknown): T_Targets | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "machines", "known", "connected", "inventory", "catalog", "population", "scan", "reason", "can_continue"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeTargetTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "machines")) return refusal;
  const v_machines = decodeLabels(raw["machines"]);
  if (v_machines instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "known")) return refusal;
  const v_known = decodeLabels(raw["known"]);
  if (v_known instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "connected")) return refusal;
  const v_connected = decodeLabels(raw["connected"]);
  if (v_connected instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "inventory")) return refusal;
  const v_inventory = decodeFlag(raw["inventory"]);
  if (v_inventory instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "catalog")) return refusal;
  const v_catalog = decodeFlag(raw["catalog"]);
  if (v_catalog instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "population")) return refusal;
  const v_population = decodeFamily(raw["population"]);
  if (v_population instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "scan")) return refusal;
  const v_scan = decodeLabel(raw["scan"]);
  if (v_scan instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "reason")) return refusal;
  const v_reason = decodeMaybe(raw["reason"]);
  if (v_reason instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "can_continue")) return refusal;
  const v_can_continue = decodeFlag(raw["can_continue"]);
  if (v_can_continue instanceof Refusal) return refusal;
  return { tag: v_tag, machines: v_machines, known: v_known, connected: v_connected, inventory: v_inventory, catalog: v_catalog, population: v_population, scan: v_scan, reason: v_reason, can_continue: v_can_continue };
}

export type T_Fact = T_Digest | T_Overview | T_Catalog | T_Trace | T_Incidents | T_Ui | T_Find | T_Journal | T_Query | T_Locks | T_Page | T_Targets;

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
    case "anomaly_page": return decodePage(raw);
    case "targets": return decodeTargets(raw);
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
