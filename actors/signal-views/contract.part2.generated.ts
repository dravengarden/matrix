// Generated from contract.tsp. Do not edit.
export * from "./contract.part1.generated.ts";
import { Refusal, record, refusal, type T_Quality, decodeQuality, type T_Flag, decodeFlag, type T_Labels, decodeLabels, type T_Counts, decodeCounts, type T_Time, decodeTime, type T_Slos, decodeSlos, type T_Summary, decodeSummary, type T_Regressions, decodeRegressions, type T_Label, decodeLabel, type T_Rollups, decodeRollups, type T_UiCoverage, decodeUiCoverage, type T_IncidentRows, decodeIncidentRows, type T_OverviewTag, decodeOverviewTag, array, type T_Maybe, decodeMaybe, type T_OptionalTime, decodeOptionalTime, type T_Dimensions, decodeDimensions, type T_Measure, decodeMeasure, type T_Verdict, decodeVerdict, type T_Ratio, decodeRatio } from "./contract.part1.generated.ts";


export type T_Performance = { readonly coverage_status: T_Quality; readonly local_query_complete: T_Flag; readonly issues: T_Labels; readonly status_counts: T_Counts; readonly matched_slo_rows: T_Time; readonly omitted_slo_rows: T_Time; readonly response_budget_exhausted: T_Flag; readonly truncated: T_Flag; readonly slo_rows: T_Slos; readonly build_comparison: T_Summary; readonly build_regressions: T_Regressions; readonly omitted_build_regressions: T_Time; readonly unobserved_page_tail: T_Label; readonly next_hint?: T_Label; readonly anomaly_rollups: T_Rollups; readonly omitted_anomaly_rollups: T_Time; readonly ui_anomalies?: T_UiCoverage; readonly runtime_incidents: T_IncidentRows; readonly runtime_incidents_truncated: T_Flag; readonly omitted_runtime_incidents: T_Time };

export function decodePerformance(raw: unknown): T_Performance | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["coverage_status", "local_query_complete", "issues", "status_counts", "matched_slo_rows", "omitted_slo_rows", "response_budget_exhausted", "truncated", "slo_rows", "build_comparison", "build_regressions", "omitted_build_regressions", "unobserved_page_tail", "next_hint", "anomaly_rollups", "omitted_anomaly_rollups", "ui_anomalies", "runtime_incidents", "runtime_incidents_truncated", "omitted_runtime_incidents"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "coverage_status")) return refusal;
  const v_coverage_status = decodeQuality(raw["coverage_status"]);
  if (v_coverage_status instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "local_query_complete")) return refusal;
  const v_local_query_complete = decodeFlag(raw["local_query_complete"]);
  if (v_local_query_complete instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "issues")) return refusal;
  const v_issues = decodeLabels(raw["issues"]);
  if (v_issues instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "status_counts")) return refusal;
  const v_status_counts = decodeCounts(raw["status_counts"]);
  if (v_status_counts instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "matched_slo_rows")) return refusal;
  const v_matched_slo_rows = decodeTime(raw["matched_slo_rows"]);
  if (v_matched_slo_rows instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "omitted_slo_rows")) return refusal;
  const v_omitted_slo_rows = decodeTime(raw["omitted_slo_rows"]);
  if (v_omitted_slo_rows instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "response_budget_exhausted")) return refusal;
  const v_response_budget_exhausted = decodeFlag(raw["response_budget_exhausted"]);
  if (v_response_budget_exhausted instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "truncated")) return refusal;
  const v_truncated = decodeFlag(raw["truncated"]);
  if (v_truncated instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "slo_rows")) return refusal;
  const v_slo_rows = decodeSlos(raw["slo_rows"]);
  if (v_slo_rows instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "build_comparison")) return refusal;
  const v_build_comparison = decodeSummary(raw["build_comparison"]);
  if (v_build_comparison instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "build_regressions")) return refusal;
  const v_build_regressions = decodeRegressions(raw["build_regressions"]);
  if (v_build_regressions instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "omitted_build_regressions")) return refusal;
  const v_omitted_build_regressions = decodeTime(raw["omitted_build_regressions"]);
  if (v_omitted_build_regressions instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "unobserved_page_tail")) return refusal;
  const v_unobserved_page_tail = decodeLabel(raw["unobserved_page_tail"]);
  if (v_unobserved_page_tail instanceof Refusal) return refusal;
  const v_next_hint = Object.hasOwn(raw, "next_hint") ? decodeLabel(raw["next_hint"]) : undefined;
  if (v_next_hint instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "anomaly_rollups")) return refusal;
  const v_anomaly_rollups = decodeRollups(raw["anomaly_rollups"]);
  if (v_anomaly_rollups instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "omitted_anomaly_rollups")) return refusal;
  const v_omitted_anomaly_rollups = decodeTime(raw["omitted_anomaly_rollups"]);
  if (v_omitted_anomaly_rollups instanceof Refusal) return refusal;
  const v_ui_anomalies = Object.hasOwn(raw, "ui_anomalies") ? decodeUiCoverage(raw["ui_anomalies"]) : undefined;
  if (v_ui_anomalies instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "runtime_incidents")) return refusal;
  const v_runtime_incidents = decodeIncidentRows(raw["runtime_incidents"]);
  if (v_runtime_incidents instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "runtime_incidents_truncated")) return refusal;
  const v_runtime_incidents_truncated = decodeFlag(raw["runtime_incidents_truncated"]);
  if (v_runtime_incidents_truncated instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "omitted_runtime_incidents")) return refusal;
  const v_omitted_runtime_incidents = decodeTime(raw["omitted_runtime_incidents"]);
  if (v_omitted_runtime_incidents instanceof Refusal) return refusal;
  return { coverage_status: v_coverage_status, local_query_complete: v_local_query_complete, issues: v_issues, status_counts: v_status_counts, matched_slo_rows: v_matched_slo_rows, omitted_slo_rows: v_omitted_slo_rows, response_budget_exhausted: v_response_budget_exhausted, truncated: v_truncated, slo_rows: v_slo_rows, build_comparison: v_build_comparison, build_regressions: v_build_regressions, omitted_build_regressions: v_omitted_build_regressions, unobserved_page_tail: v_unobserved_page_tail, ...(v_next_hint === undefined ? {} : { next_hint: v_next_hint }), anomaly_rollups: v_anomaly_rollups, omitted_anomaly_rollups: v_omitted_anomaly_rollups, ...(v_ui_anomalies === undefined ? {} : { ui_anomalies: v_ui_anomalies }), runtime_incidents: v_runtime_incidents, runtime_incidents_truncated: v_runtime_incidents_truncated, omitted_runtime_incidents: v_omitted_runtime_incidents };
}

export type T_OverviewAnswer = { readonly tag: T_OverviewTag; readonly value: T_Performance };

export function decodeOverviewAnswer(raw: unknown): T_OverviewAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeOverviewTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodePerformance(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_CatalogTag = "catalog";

export function decodeCatalogTag(raw: unknown): T_CatalogTag | Refusal {
  return raw === "catalog" ? raw : refusal;
}

export type T_Family = "operational" | "frontend_latency" | "sqlite" | "client_resource" | "server_resource";

export function decodeFamily(raw: unknown): T_Family | Refusal {
  return raw === "operational" || raw === "frontend_latency" || raw === "sqlite" || raw === "client_resource" || raw === "server_resource" ? raw : refusal;
}

export type T_Instrument = { readonly id: T_Label; readonly population: T_Family; readonly source: T_Label; readonly revision: T_Label; readonly kind: T_Label; readonly unit: T_Label; readonly projection_unit?: T_Label; readonly clock: T_Label; readonly available: T_Flag; readonly operations: T_Labels; readonly dimensions: T_Labels; readonly stats?: T_Labels };

export function decodeInstrument(raw: unknown): T_Instrument | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "population", "source", "revision", "kind", "unit", "projection_unit", "clock", "available", "operations", "dimensions", "stats"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "population")) return refusal;
  const v_population = decodeFamily(raw["population"]);
  if (v_population instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "source")) return refusal;
  const v_source = decodeLabel(raw["source"]);
  if (v_source instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "revision")) return refusal;
  const v_revision = decodeLabel(raw["revision"]);
  if (v_revision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "kind")) return refusal;
  const v_kind = decodeLabel(raw["kind"]);
  if (v_kind instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "unit")) return refusal;
  const v_unit = decodeLabel(raw["unit"]);
  if (v_unit instanceof Refusal) return refusal;
  const v_projection_unit = Object.hasOwn(raw, "projection_unit") ? decodeLabel(raw["projection_unit"]) : undefined;
  if (v_projection_unit instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "clock")) return refusal;
  const v_clock = decodeLabel(raw["clock"]);
  if (v_clock instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "available")) return refusal;
  const v_available = decodeFlag(raw["available"]);
  if (v_available instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "operations")) return refusal;
  const v_operations = decodeLabels(raw["operations"]);
  if (v_operations instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "dimensions")) return refusal;
  const v_dimensions = decodeLabels(raw["dimensions"]);
  if (v_dimensions instanceof Refusal) return refusal;
  const v_stats = Object.hasOwn(raw, "stats") ? decodeLabels(raw["stats"]) : undefined;
  if (v_stats instanceof Refusal) return refusal;
  return { id: v_id, population: v_population, source: v_source, revision: v_revision, kind: v_kind, unit: v_unit, ...(v_projection_unit === undefined ? {} : { projection_unit: v_projection_unit }), clock: v_clock, available: v_available, operations: v_operations, dimensions: v_dimensions, ...(v_stats === undefined ? {} : { stats: v_stats }) };
}

export type T_Instruments = readonly T_Instrument[];

export function decodeInstruments(raw: unknown): T_Instruments | Refusal {
  if (!array(raw) || raw.length > 9) return refusal;
  const values = new Array<T_Instrument>();
  for (const item of raw) {
    const value = decodeInstrument(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_CatalogFacts = { readonly controller_logs: T_Flag; readonly frontend_latency: T_Flag; readonly frontend_pilot_scope: T_Label; readonly ui_anomalies: T_Flag; readonly incidents: T_Flag; readonly remote_read: T_Label; readonly source_clock_alignment: T_Label };

export function decodeCatalogFacts(raw: unknown): T_CatalogFacts | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["controller_logs", "frontend_latency", "frontend_pilot_scope", "ui_anomalies", "incidents", "remote_read", "source_clock_alignment"];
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
  if (!Object.hasOwn(raw, "remote_read")) return refusal;
  const v_remote_read = decodeLabel(raw["remote_read"]);
  if (v_remote_read instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "source_clock_alignment")) return refusal;
  const v_source_clock_alignment = decodeLabel(raw["source_clock_alignment"]);
  if (v_source_clock_alignment instanceof Refusal) return refusal;
  return { controller_logs: v_controller_logs, frontend_latency: v_frontend_latency, frontend_pilot_scope: v_frontend_pilot_scope, ui_anomalies: v_ui_anomalies, incidents: v_incidents, remote_read: v_remote_read, source_clock_alignment: v_source_clock_alignment };
}

export type T_CatalogValue = { readonly kind: T_CatalogTag; readonly rows: T_Instruments; readonly facts: T_CatalogFacts };

export function decodeCatalogValue(raw: unknown): T_CatalogValue | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["kind", "rows", "facts"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "kind")) return refusal;
  const v_kind = decodeCatalogTag(raw["kind"]);
  if (v_kind instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "rows")) return refusal;
  const v_rows = decodeInstruments(raw["rows"]);
  if (v_rows instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "facts")) return refusal;
  const v_facts = decodeCatalogFacts(raw["facts"]);
  if (v_facts instanceof Refusal) return refusal;
  return { kind: v_kind, rows: v_rows, facts: v_facts };
}

export type T_CatalogAnswer = { readonly tag: T_CatalogTag; readonly value: T_CatalogValue };

export function decodeCatalogAnswer(raw: unknown): T_CatalogAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeCatalogTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeCatalogValue(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_TraceTag = "spans";

export function decodeTraceTag(raw: unknown): T_TraceTag | Refusal {
  return raw === "spans" ? raw : refusal;
}

export type T_Span = { readonly observed_ms: T_Time; readonly start_ns: T_Maybe; readonly end_ns: T_Maybe; readonly duration_ns: T_Maybe; readonly duration_basis: T_Label; readonly clock: T_Label; readonly trace_id: T_Label; readonly span_id: T_Label; readonly parent_span_id: T_Maybe; readonly stage: T_Label; readonly role: T_Label; readonly outcome: T_Label; readonly machine: T_Maybe; readonly session_id: T_Maybe; readonly agent_no: T_OptionalTime; readonly scope: T_Label; readonly group: T_Time; readonly evidence_ref: T_Label };

export function decodeSpan(raw: unknown): T_Span | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["observed_ms", "start_ns", "end_ns", "duration_ns", "duration_basis", "clock", "trace_id", "span_id", "parent_span_id", "stage", "role", "outcome", "machine", "session_id", "agent_no", "scope", "group", "evidence_ref"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "observed_ms")) return refusal;
  const v_observed_ms = decodeTime(raw["observed_ms"]);
  if (v_observed_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "start_ns")) return refusal;
  const v_start_ns = decodeMaybe(raw["start_ns"]);
  if (v_start_ns instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "end_ns")) return refusal;
  const v_end_ns = decodeMaybe(raw["end_ns"]);
  if (v_end_ns instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "duration_ns")) return refusal;
  const v_duration_ns = decodeMaybe(raw["duration_ns"]);
  if (v_duration_ns instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "duration_basis")) return refusal;
  const v_duration_basis = decodeLabel(raw["duration_basis"]);
  if (v_duration_basis instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "clock")) return refusal;
  const v_clock = decodeLabel(raw["clock"]);
  if (v_clock instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "trace_id")) return refusal;
  const v_trace_id = decodeLabel(raw["trace_id"]);
  if (v_trace_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "span_id")) return refusal;
  const v_span_id = decodeLabel(raw["span_id"]);
  if (v_span_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "parent_span_id")) return refusal;
  const v_parent_span_id = decodeMaybe(raw["parent_span_id"]);
  if (v_parent_span_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "stage")) return refusal;
  const v_stage = decodeLabel(raw["stage"]);
  if (v_stage instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "role")) return refusal;
  const v_role = decodeLabel(raw["role"]);
  if (v_role instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "outcome")) return refusal;
  const v_outcome = decodeLabel(raw["outcome"]);
  if (v_outcome instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "machine")) return refusal;
  const v_machine = decodeMaybe(raw["machine"]);
  if (v_machine instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "session_id")) return refusal;
  const v_session_id = decodeMaybe(raw["session_id"]);
  if (v_session_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "agent_no")) return refusal;
  const v_agent_no = decodeOptionalTime(raw["agent_no"]);
  if (v_agent_no instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "scope")) return refusal;
  const v_scope = decodeLabel(raw["scope"]);
  if (v_scope instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "group")) return refusal;
  const v_group = decodeTime(raw["group"]);
  if (v_group instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "evidence_ref")) return refusal;
  const v_evidence_ref = decodeLabel(raw["evidence_ref"]);
  if (v_evidence_ref instanceof Refusal) return refusal;
  return { observed_ms: v_observed_ms, start_ns: v_start_ns, end_ns: v_end_ns, duration_ns: v_duration_ns, duration_basis: v_duration_basis, clock: v_clock, trace_id: v_trace_id, span_id: v_span_id, parent_span_id: v_parent_span_id, stage: v_stage, role: v_role, outcome: v_outcome, machine: v_machine, session_id: v_session_id, agent_no: v_agent_no, scope: v_scope, group: v_group, evidence_ref: v_evidence_ref };
}

export type T_Spans = readonly T_Span[];

export function decodeSpans(raw: unknown): T_Spans | Refusal {
  if (!array(raw) || raw.length > 512) return refusal;
  const values = new Array<T_Span>();
  for (const item of raw) {
    const value = decodeSpan(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_TraceAnswer = { readonly tag: T_TraceTag; readonly value: T_Spans };

export function decodeTraceAnswer(raw: unknown): T_TraceAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeTraceTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeSpans(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_IncidentsTag = "incidents";

export function decodeIncidentsTag(raw: unknown): T_IncidentsTag | Refusal {
  return raw === "incidents" ? raw : refusal;
}

export type T_IncidentValue = { readonly runtime_incidents: T_IncidentRows; readonly runtime_incidents_truncated: T_Flag; readonly omitted_runtime_incidents: T_Time };

export function decodeIncidentValue(raw: unknown): T_IncidentValue | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["runtime_incidents", "runtime_incidents_truncated", "omitted_runtime_incidents"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "runtime_incidents")) return refusal;
  const v_runtime_incidents = decodeIncidentRows(raw["runtime_incidents"]);
  if (v_runtime_incidents instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "runtime_incidents_truncated")) return refusal;
  const v_runtime_incidents_truncated = decodeFlag(raw["runtime_incidents_truncated"]);
  if (v_runtime_incidents_truncated instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "omitted_runtime_incidents")) return refusal;
  const v_omitted_runtime_incidents = decodeTime(raw["omitted_runtime_incidents"]);
  if (v_omitted_runtime_incidents instanceof Refusal) return refusal;
  return { runtime_incidents: v_runtime_incidents, runtime_incidents_truncated: v_runtime_incidents_truncated, omitted_runtime_incidents: v_omitted_runtime_incidents };
}

export type T_IncidentAnswer = { readonly tag: T_IncidentsTag; readonly value: T_IncidentValue };

export function decodeIncidentAnswer(raw: unknown): T_IncidentAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeIncidentsTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeIncidentValue(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_UiTag = "ui";

export function decodeUiTag(raw: unknown): T_UiTag | Refusal {
  return raw === "ui" ? raw : refusal;
}

export type T_UiValue = { readonly anomaly_rollups: T_Rollups; readonly omitted_anomaly_rollups: T_Time };

export function decodeUiValue(raw: unknown): T_UiValue | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["anomaly_rollups", "omitted_anomaly_rollups"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "anomaly_rollups")) return refusal;
  const v_anomaly_rollups = decodeRollups(raw["anomaly_rollups"]);
  if (v_anomaly_rollups instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "omitted_anomaly_rollups")) return refusal;
  const v_omitted_anomaly_rollups = decodeTime(raw["omitted_anomaly_rollups"]);
  if (v_omitted_anomaly_rollups instanceof Refusal) return refusal;
  return { anomaly_rollups: v_anomaly_rollups, omitted_anomaly_rollups: v_omitted_anomaly_rollups };
}

export type T_UiAnswer = { readonly tag: T_UiTag; readonly value: T_UiValue };

export function decodeUiAnswer(raw: unknown): T_UiAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeUiTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeUiValue(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_FindTag = "find";

export function decodeFindTag(raw: unknown): T_FindTag | Refusal {
  return raw === "find" ? raw : refusal;
}

export type T_Hit = { readonly type: T_Label; readonly code: T_Label; readonly level: T_Label; readonly at_ms: T_Time; readonly evidence_ref: T_Label; readonly domain?: T_Label; readonly surface?: T_Label; readonly build?: T_Label; readonly trace_id?: T_Maybe; readonly session_id?: T_Maybe };

export function decodeHit(raw: unknown): T_Hit | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["type", "code", "level", "at_ms", "evidence_ref", "domain", "surface", "build", "trace_id", "session_id"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "type")) return refusal;
  const v_type = decodeLabel(raw["type"]);
  if (v_type instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "code")) return refusal;
  const v_code = decodeLabel(raw["code"]);
  if (v_code instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "level")) return refusal;
  const v_level = decodeLabel(raw["level"]);
  if (v_level instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "at_ms")) return refusal;
  const v_at_ms = decodeTime(raw["at_ms"]);
  if (v_at_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "evidence_ref")) return refusal;
  const v_evidence_ref = decodeLabel(raw["evidence_ref"]);
  if (v_evidence_ref instanceof Refusal) return refusal;
  const v_domain = Object.hasOwn(raw, "domain") ? decodeLabel(raw["domain"]) : undefined;
  if (v_domain instanceof Refusal) return refusal;
  const v_surface = Object.hasOwn(raw, "surface") ? decodeLabel(raw["surface"]) : undefined;
  if (v_surface instanceof Refusal) return refusal;
  const v_build = Object.hasOwn(raw, "build") ? decodeLabel(raw["build"]) : undefined;
  if (v_build instanceof Refusal) return refusal;
  const v_trace_id = Object.hasOwn(raw, "trace_id") ? decodeMaybe(raw["trace_id"]) : undefined;
  if (v_trace_id instanceof Refusal) return refusal;
  const v_session_id = Object.hasOwn(raw, "session_id") ? decodeMaybe(raw["session_id"]) : undefined;
  if (v_session_id instanceof Refusal) return refusal;
  return { type: v_type, code: v_code, level: v_level, at_ms: v_at_ms, evidence_ref: v_evidence_ref, ...(v_domain === undefined ? {} : { domain: v_domain }), ...(v_surface === undefined ? {} : { surface: v_surface }), ...(v_build === undefined ? {} : { build: v_build }), ...(v_trace_id === undefined ? {} : { trace_id: v_trace_id }), ...(v_session_id === undefined ? {} : { session_id: v_session_id }) };
}

export type T_Hits = readonly T_Hit[];

export function decodeHits(raw: unknown): T_Hits | Refusal {
  if (!array(raw) || raw.length > 201) return refusal;
  const values = new Array<T_Hit>();
  for (const item of raw) {
    const value = decodeHit(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Coverage = { readonly scan: T_Label; readonly population: T_Label; readonly clock: T_Label; readonly retained_from_ms: T_OptionalTime; readonly retained_to_ms: T_OptionalTime; readonly issues: T_Labels };

export function decodeCoverage(raw: unknown): T_Coverage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["scan", "population", "clock", "retained_from_ms", "retained_to_ms", "issues"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "scan")) return refusal;
  const v_scan = decodeLabel(raw["scan"]);
  if (v_scan instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "population")) return refusal;
  const v_population = decodeLabel(raw["population"]);
  if (v_population instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "clock")) return refusal;
  const v_clock = decodeLabel(raw["clock"]);
  if (v_clock instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "retained_from_ms")) return refusal;
  const v_retained_from_ms = decodeOptionalTime(raw["retained_from_ms"]);
  if (v_retained_from_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "retained_to_ms")) return refusal;
  const v_retained_to_ms = decodeOptionalTime(raw["retained_to_ms"]);
  if (v_retained_to_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "issues")) return refusal;
  const v_issues = decodeLabels(raw["issues"]);
  if (v_issues instanceof Refusal) return refusal;
  return { scan: v_scan, population: v_population, clock: v_clock, retained_from_ms: v_retained_from_ms, retained_to_ms: v_retained_to_ms, issues: v_issues };
}

export type T_Results = { readonly rows: T_Hits; readonly coverage: T_Coverage; readonly omitted: T_Time; readonly can_continue: T_Flag };

export function decodeResults(raw: unknown): T_Results | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["rows", "coverage", "omitted", "can_continue"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "rows")) return refusal;
  const v_rows = decodeHits(raw["rows"]);
  if (v_rows instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "coverage")) return refusal;
  const v_coverage = decodeCoverage(raw["coverage"]);
  if (v_coverage instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "omitted")) return refusal;
  const v_omitted = decodeTime(raw["omitted"]);
  if (v_omitted instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "can_continue")) return refusal;
  const v_can_continue = decodeFlag(raw["can_continue"]);
  if (v_can_continue instanceof Refusal) return refusal;
  return { rows: v_rows, coverage: v_coverage, omitted: v_omitted, can_continue: v_can_continue };
}

export type T_FindAnswer = { readonly tag: T_FindTag; readonly value: T_Results };

export function decodeFindAnswer(raw: unknown): T_FindAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeFindTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeResults(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_JournalTag = "journal";

export function decodeJournalTag(raw: unknown): T_JournalTag | Refusal {
  return raw === "journal" ? raw : refusal;
}

export type T_JournalAnswer = { readonly tag: T_JournalTag; readonly value: T_Results };

export function decodeJournalAnswer(raw: unknown): T_JournalAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeJournalTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeResults(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_QueryTag = "latency";

export function decodeQueryTag(raw: unknown): T_QueryTag | Refusal {
  return raw === "latency" ? raw : refusal;
}

export type T_Observation = { readonly metric: T_Label; readonly labels: T_Dimensions; readonly from_ms: T_Time; readonly to_ms: T_Time; readonly sample_count: T_Time; readonly p95_upper_ms: T_OptionalTime; readonly delivery_ratio: T_Measure; readonly coverage: T_Quality; readonly verdict: T_Verdict; readonly value?: T_Measure; readonly rank?: T_OptionalTime; readonly type?: T_Label; readonly at_ms?: T_Time; readonly evidence_ref?: T_Label };

export function decodeObservation(raw: unknown): T_Observation | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["metric", "labels", "from_ms", "to_ms", "sample_count", "p95_upper_ms", "delivery_ratio", "coverage", "verdict", "value", "rank", "type", "at_ms", "evidence_ref"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "metric")) return refusal;
  const v_metric = decodeLabel(raw["metric"]);
  if (v_metric instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "labels")) return refusal;
  const v_labels = decodeDimensions(raw["labels"]);
  if (v_labels instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "from_ms")) return refusal;
  const v_from_ms = decodeTime(raw["from_ms"]);
  if (v_from_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "to_ms")) return refusal;
  const v_to_ms = decodeTime(raw["to_ms"]);
  if (v_to_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "sample_count")) return refusal;
  const v_sample_count = decodeTime(raw["sample_count"]);
  if (v_sample_count instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "p95_upper_ms")) return refusal;
  const v_p95_upper_ms = decodeOptionalTime(raw["p95_upper_ms"]);
  if (v_p95_upper_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "delivery_ratio")) return refusal;
  const v_delivery_ratio = decodeMeasure(raw["delivery_ratio"]);
  if (v_delivery_ratio instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "coverage")) return refusal;
  const v_coverage = decodeQuality(raw["coverage"]);
  if (v_coverage instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "verdict")) return refusal;
  const v_verdict = decodeVerdict(raw["verdict"]);
  if (v_verdict instanceof Refusal) return refusal;
  const v_value = Object.hasOwn(raw, "value") ? decodeMeasure(raw["value"]) : undefined;
  if (v_value instanceof Refusal) return refusal;
  const v_rank = Object.hasOwn(raw, "rank") ? decodeOptionalTime(raw["rank"]) : undefined;
  if (v_rank instanceof Refusal) return refusal;
  const v_type = Object.hasOwn(raw, "type") ? decodeLabel(raw["type"]) : undefined;
  if (v_type instanceof Refusal) return refusal;
  const v_at_ms = Object.hasOwn(raw, "at_ms") ? decodeTime(raw["at_ms"]) : undefined;
  if (v_at_ms instanceof Refusal) return refusal;
  const v_evidence_ref = Object.hasOwn(raw, "evidence_ref") ? decodeLabel(raw["evidence_ref"]) : undefined;
  if (v_evidence_ref instanceof Refusal) return refusal;
  return { metric: v_metric, labels: v_labels, from_ms: v_from_ms, to_ms: v_to_ms, sample_count: v_sample_count, p95_upper_ms: v_p95_upper_ms, delivery_ratio: v_delivery_ratio, coverage: v_coverage, verdict: v_verdict, ...(v_value === undefined ? {} : { value: v_value }), ...(v_rank === undefined ? {} : { rank: v_rank }), ...(v_type === undefined ? {} : { type: v_type }), ...(v_at_ms === undefined ? {} : { at_ms: v_at_ms }), ...(v_evidence_ref === undefined ? {} : { evidence_ref: v_evidence_ref }) };
}

export type T_Observations = readonly T_Observation[];

export function decodeObservations(raw: unknown): T_Observations | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Observation>();
  for (const item of raw) {
    const value = decodeObservation(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_MaybeObservation = T_Observation | null;

export function decodeMaybeObservation(raw: unknown): T_MaybeObservation | Refusal {
  return raw === null ? null : decodeObservation(raw);
}

export type T_Delta = { readonly current: T_MaybeObservation; readonly baseline: T_MaybeObservation; readonly change: T_Measure; readonly coverage: T_Quality };

export function decodeDelta(raw: unknown): T_Delta | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["current", "baseline", "change", "coverage"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "current")) return refusal;
  const v_current = decodeMaybeObservation(raw["current"]);
  if (v_current instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "baseline")) return refusal;
  const v_baseline = decodeMaybeObservation(raw["baseline"]);
  if (v_baseline instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "change")) return refusal;
  const v_change = decodeMeasure(raw["change"]);
  if (v_change instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "coverage")) return refusal;
  const v_coverage = decodeQuality(raw["coverage"]);
  if (v_coverage instanceof Refusal) return refusal;
  return { current: v_current, baseline: v_baseline, change: v_change, coverage: v_coverage };
}

export type T_Deltas = readonly T_Delta[];

export function decodeDeltas(raw: unknown): T_Deltas | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Delta>();
  for (const item of raw) {
    const value = decodeDelta(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Sample = { readonly from_ms: T_Time; readonly to_ms: T_Time; readonly value: T_Measure; readonly sample_count: T_Time; readonly coverage: T_Quality };

export function decodeSample(raw: unknown): T_Sample | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["from_ms", "to_ms", "value", "sample_count", "coverage"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "from_ms")) return refusal;
  const v_from_ms = decodeTime(raw["from_ms"]);
  if (v_from_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "to_ms")) return refusal;
  const v_to_ms = decodeTime(raw["to_ms"]);
  if (v_to_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeMeasure(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "sample_count")) return refusal;
  const v_sample_count = decodeTime(raw["sample_count"]);
  if (v_sample_count instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "coverage")) return refusal;
  const v_coverage = decodeQuality(raw["coverage"]);
  if (v_coverage instanceof Refusal) return refusal;
  return { from_ms: v_from_ms, to_ms: v_to_ms, value: v_value, sample_count: v_sample_count, coverage: v_coverage };
}

export type T_Samples = readonly T_Sample[];

export function decodeSamples(raw: unknown): T_Samples | Refusal {
  if (!array(raw) || raw.length > 48) return refusal;
  const values = new Array<T_Sample>();
  for (const item of raw) {
    const value = decodeSample(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Series = { readonly metric: T_Label; readonly cohort: T_Dimensions; readonly unit: T_Label; readonly points: T_Samples };

export function decodeSeries(raw: unknown): T_Series | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["metric", "cohort", "unit", "points"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "metric")) return refusal;
  const v_metric = decodeLabel(raw["metric"]);
  if (v_metric instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cohort")) return refusal;
  const v_cohort = decodeDimensions(raw["cohort"]);
  if (v_cohort instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "unit")) return refusal;
  const v_unit = decodeLabel(raw["unit"]);
  if (v_unit instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "points")) return refusal;
  const v_points = decodeSamples(raw["points"]);
  if (v_points instanceof Refusal) return refusal;
  return { metric: v_metric, cohort: v_cohort, unit: v_unit, points: v_points };
}

export type T_SeriesRows = readonly T_Series[];

export function decodeSeriesRows(raw: unknown): T_SeriesRows | Refusal {
  if (!array(raw) || raw.length > 48) return refusal;
  const values = new Array<T_Series>();
  for (const item of raw) {
    const value = decodeSeries(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Latency = { readonly kind: T_Label; readonly rows?: T_Observations; readonly comparisons?: T_Deltas; readonly series?: T_SeriesRows; readonly coverage: T_Coverage; readonly omitted: T_Time; readonly can_continue: T_Flag };

export function decodeLatency(raw: unknown): T_Latency | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["kind", "rows", "comparisons", "series", "coverage", "omitted", "can_continue"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "kind")) return refusal;
  const v_kind = decodeLabel(raw["kind"]);
  if (v_kind instanceof Refusal) return refusal;
  const v_rows = Object.hasOwn(raw, "rows") ? decodeObservations(raw["rows"]) : undefined;
  if (v_rows instanceof Refusal) return refusal;
  const v_comparisons = Object.hasOwn(raw, "comparisons") ? decodeDeltas(raw["comparisons"]) : undefined;
  if (v_comparisons instanceof Refusal) return refusal;
  const v_series = Object.hasOwn(raw, "series") ? decodeSeriesRows(raw["series"]) : undefined;
  if (v_series instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "coverage")) return refusal;
  const v_coverage = decodeCoverage(raw["coverage"]);
  if (v_coverage instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "omitted")) return refusal;
  const v_omitted = decodeTime(raw["omitted"]);
  if (v_omitted instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "can_continue")) return refusal;
  const v_can_continue = decodeFlag(raw["can_continue"]);
  if (v_can_continue instanceof Refusal) return refusal;
  return { kind: v_kind, ...(v_rows === undefined ? {} : { rows: v_rows }), ...(v_comparisons === undefined ? {} : { comparisons: v_comparisons }), ...(v_series === undefined ? {} : { series: v_series }), coverage: v_coverage, omitted: v_omitted, can_continue: v_can_continue };
}

export type T_QueryAnswer = { readonly tag: T_QueryTag; readonly value: T_Latency };

export function decodeQueryAnswer(raw: unknown): T_QueryAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeQueryTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeLatency(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_LockTag = "locks";

export function decodeLockTag(raw: unknown): T_LockTag | Refusal {
  return raw === "locks" ? raw : refusal;
}

export type T_Rank = { readonly metric: T_Label; readonly pool: T_Label; readonly fingerprint: T_Label; readonly sample_count: T_Time; readonly value: T_Ratio; readonly unit: T_Label; readonly rank: T_OptionalTime; readonly coverage: T_Quality };

export function decodeRank(raw: unknown): T_Rank | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["metric", "pool", "fingerprint", "sample_count", "value", "unit", "rank", "coverage"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "metric")) return refusal;
  const v_metric = decodeLabel(raw["metric"]);
  if (v_metric instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "pool")) return refusal;
  const v_pool = decodeLabel(raw["pool"]);
  if (v_pool instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "fingerprint")) return refusal;
  const v_fingerprint = decodeLabel(raw["fingerprint"]);
  if (v_fingerprint instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "sample_count")) return refusal;
  const v_sample_count = decodeTime(raw["sample_count"]);
  if (v_sample_count instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeRatio(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "unit")) return refusal;
  const v_unit = decodeLabel(raw["unit"]);
  if (v_unit instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "rank")) return refusal;
  const v_rank = decodeOptionalTime(raw["rank"]);
  if (v_rank instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "coverage")) return refusal;
  const v_coverage = decodeQuality(raw["coverage"]);
  if (v_coverage instanceof Refusal) return refusal;
  return { metric: v_metric, pool: v_pool, fingerprint: v_fingerprint, sample_count: v_sample_count, value: v_value, unit: v_unit, rank: v_rank, coverage: v_coverage };
}
