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

export type T_Time = number & { readonly [brand]: "SignalViews.Time" };

export function isTime(raw: unknown): raw is T_Time {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeTime(raw: unknown): T_Time | Refusal {
  return isTime(raw) ? raw : refusal;
}

export function decodeTime(raw: unknown): T_Time | Refusal {
  return makeTime(raw);
}

export type T_Label = string & { readonly [brand]: "SignalViews.Label" };

export function isLabel(raw: unknown): raw is T_Label {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 512;
}
export function makeLabel(raw: unknown): T_Label | Refusal {
  return isLabel(raw) ? raw : refusal;
}

export function decodeLabel(raw: unknown): T_Label | Refusal {
  return makeLabel(raw);
}

export type T_Level = "warning" | "error" | "critical";

export function decodeLevel(raw: unknown): T_Level | Refusal {
  return raw === "warning" || raw === "error" || raw === "critical" ? raw : refusal;
}

export type T_Anomaly = { readonly ts_ms: T_Time; readonly code: T_Label; readonly domain: T_Label; readonly level: T_Level; readonly surface: T_Label; readonly build: T_Label; readonly trace_id?: T_Label };

export function decodeAnomaly(raw: unknown): T_Anomaly | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["ts_ms", "code", "domain", "level", "surface", "build", "trace_id"];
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
  return { ts_ms: v_ts_ms, code: v_code, domain: v_domain, level: v_level, surface: v_surface, build: v_build, ...(v_trace_id === undefined ? {} : { trace_id: v_trace_id }) };
}

export type T_Anomalies = readonly T_Anomaly[];

export function decodeAnomalies(raw: unknown): T_Anomalies | Refusal {
  if (!array(raw) || raw.length > 50) return refusal;
  const values = new Array<T_Anomaly>();
  for (const item of raw) {
    const value = decodeAnomaly(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_DigestTag = "digest";

export function decodeDigestTag(raw: unknown): T_DigestTag | Refusal {
  return raw === "digest" ? raw : refusal;
}

export type T_DigestStatus = "no_digest" | "observed" | "incomplete_evidence";

export function decodeDigestStatus(raw: unknown): T_DigestStatus | Refusal {
  return raw === "no_digest" || raw === "observed" || raw === "incomplete_evidence" ? raw : refusal;
}

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_Maybe = T_Label | null;

export function decodeMaybe(raw: unknown): T_Maybe | Refusal {
  return raw === null ? null : decodeLabel(raw);
}

export type T_OptionalTime = T_Time | null;

export function decodeOptionalTime(raw: unknown): T_OptionalTime | Refusal {
  return raw === null ? null : decodeTime(raw);
}

export type T_Labels = readonly T_Label[];

export function decodeLabels(raw: unknown): T_Labels | Refusal {
  if (!array(raw) || raw.length > 512) return refusal;
  const values = new Array<T_Label>();
  for (const item of raw) {
    const value = decodeLabel(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_State = "open" | "acknowledged" | "closed" | "fixed_pending_confirm";

export function decodeState(raw: unknown): T_State | Refusal {
  return raw === "open" || raw === "acknowledged" || raw === "closed" || raw === "fixed_pending_confirm" ? raw : refusal;
}

export type T_Status = { readonly state: T_State; readonly count?: T_Time; readonly fixed_at_build?: T_Label; readonly deployed_at?: T_Time; readonly locked_by?: T_Labels };

export function decodeStatus(raw: unknown): T_Status | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["state", "count", "fixed_at_build", "deployed_at", "locked_by"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeState(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  const v_count = Object.hasOwn(raw, "count") ? decodeTime(raw["count"]) : undefined;
  if (v_count instanceof Refusal) return refusal;
  const v_fixed_at_build = Object.hasOwn(raw, "fixed_at_build") ? decodeLabel(raw["fixed_at_build"]) : undefined;
  if (v_fixed_at_build instanceof Refusal) return refusal;
  const v_deployed_at = Object.hasOwn(raw, "deployed_at") ? decodeTime(raw["deployed_at"]) : undefined;
  if (v_deployed_at instanceof Refusal) return refusal;
  const v_locked_by = Object.hasOwn(raw, "locked_by") ? decodeLabels(raw["locked_by"]) : undefined;
  if (v_locked_by instanceof Refusal) return refusal;
  return { state: v_state, ...(v_count === undefined ? {} : { count: v_count }), ...(v_fixed_at_build === undefined ? {} : { fixed_at_build: v_fixed_at_build }), ...(v_deployed_at === undefined ? {} : { deployed_at: v_deployed_at }), ...(v_locked_by === undefined ? {} : { locked_by: v_locked_by }) };
}

export type T_MaybeStatus = T_Status | null;

export function decodeMaybeStatus(raw: unknown): T_MaybeStatus | Refusal {
  return raw === null ? null : decodeStatus(raw);
}

export type T_Finding = { readonly key: T_Label; readonly code: T_Label; readonly submitted_code: T_Maybe; readonly assigned_to: T_Label; readonly count: T_Time; readonly failures: T_Time; readonly previous_7d: T_OptionalTime; readonly flags: T_Labels; readonly triage: T_MaybeStatus };

export function decodeFinding(raw: unknown): T_Finding | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["key", "code", "submitted_code", "assigned_to", "count", "failures", "previous_7d", "flags", "triage"];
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
  if (!Object.hasOwn(raw, "assigned_to")) return refusal;
  const v_assigned_to = decodeLabel(raw["assigned_to"]);
  if (v_assigned_to instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "count")) return refusal;
  const v_count = decodeTime(raw["count"]);
  if (v_count instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "failures")) return refusal;
  const v_failures = decodeTime(raw["failures"]);
  if (v_failures instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "previous_7d")) return refusal;
  const v_previous_7d = decodeOptionalTime(raw["previous_7d"]);
  if (v_previous_7d instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "flags")) return refusal;
  const v_flags = decodeLabels(raw["flags"]);
  if (v_flags instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "triage")) return refusal;
  const v_triage = decodeMaybeStatus(raw["triage"]);
  if (v_triage instanceof Refusal) return refusal;
  return { key: v_key, code: v_code, submitted_code: v_submitted_code, assigned_to: v_assigned_to, count: v_count, failures: v_failures, previous_7d: v_previous_7d, flags: v_flags, triage: v_triage };
}

export type T_Findings = readonly T_Finding[];

export function decodeFindings(raw: unknown): T_Findings | Refusal {
  if (!array(raw) || raw.length > 50) return refusal;
  const values = new Array<T_Finding>();
  for (const item of raw) {
    const value = decodeFinding(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Source = { readonly source: T_Label; readonly complete: T_Flag; readonly traffic: T_Time; readonly issues: T_Labels };

export function decodeSource(raw: unknown): T_Source | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["source", "complete", "traffic", "issues"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "source")) return refusal;
  const v_source = decodeLabel(raw["source"]);
  if (v_source instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "complete")) return refusal;
  const v_complete = decodeFlag(raw["complete"]);
  if (v_complete instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "traffic")) return refusal;
  const v_traffic = decodeTime(raw["traffic"]);
  if (v_traffic instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "issues")) return refusal;
  const v_issues = decodeLabels(raw["issues"]);
  if (v_issues instanceof Refusal) return refusal;
  return { source: v_source, complete: v_complete, traffic: v_traffic, issues: v_issues };
}

export type T_Sources = readonly T_Source[];

export function decodeSources(raw: unknown): T_Sources | Refusal {
  if (!array(raw) || raw.length > 512) return refusal;
  const values = new Array<T_Source>();
  for (const item of raw) {
    const value = decodeSource(item);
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

export type T_Notice = "unread" | "pending" | "queued";

export function decodeNotice(raw: unknown): T_Notice | Refusal {
  return raw === "unread" || raw === "pending" || raw === "queued" ? raw : refusal;
}

export type T_Builds = { readonly controller: T_Maybe; readonly web: T_Maybe };

export function decodeBuilds(raw: unknown): T_Builds | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["controller", "web"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "controller")) return refusal;
  const v_controller = decodeMaybe(raw["controller"]);
  if (v_controller instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "web")) return refusal;
  const v_web = decodeMaybe(raw["web"]);
  if (v_web instanceof Refusal) return refusal;
  return { controller: v_controller, web: v_web };
}

export type T_DigestValue = { readonly schema: T_Label; readonly status: T_DigestStatus; readonly coverage_complete: T_Flag; readonly findings: T_Findings; readonly day?: T_Time; readonly from_ms?: T_Time; readonly to_ms?: T_Time; readonly coverage?: T_Sources; readonly unknown_code?: T_Time; readonly client_dropped_records?: T_Time; readonly client_dropped_total?: T_Time; readonly client_drop_causes?: T_Counts; readonly notice?: T_Notice; readonly retained_days?: T_Time; readonly builds?: T_Builds; readonly finding_count?: T_Time; readonly next_offset?: T_OptionalTime };

export function decodeDigestValue(raw: unknown): T_DigestValue | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["schema", "status", "coverage_complete", "findings", "day", "from_ms", "to_ms", "coverage", "unknown_code", "client_dropped_records", "client_dropped_total", "client_drop_causes", "notice", "retained_days", "builds", "finding_count", "next_offset"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "schema")) return refusal;
  const v_schema = decodeLabel(raw["schema"]);
  if (v_schema instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "status")) return refusal;
  const v_status = decodeDigestStatus(raw["status"]);
  if (v_status instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "coverage_complete")) return refusal;
  const v_coverage_complete = decodeFlag(raw["coverage_complete"]);
  if (v_coverage_complete instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "findings")) return refusal;
  const v_findings = decodeFindings(raw["findings"]);
  if (v_findings instanceof Refusal) return refusal;
  const v_day = Object.hasOwn(raw, "day") ? decodeTime(raw["day"]) : undefined;
  if (v_day instanceof Refusal) return refusal;
  const v_from_ms = Object.hasOwn(raw, "from_ms") ? decodeTime(raw["from_ms"]) : undefined;
  if (v_from_ms instanceof Refusal) return refusal;
  const v_to_ms = Object.hasOwn(raw, "to_ms") ? decodeTime(raw["to_ms"]) : undefined;
  if (v_to_ms instanceof Refusal) return refusal;
  const v_coverage = Object.hasOwn(raw, "coverage") ? decodeSources(raw["coverage"]) : undefined;
  if (v_coverage instanceof Refusal) return refusal;
  const v_unknown_code = Object.hasOwn(raw, "unknown_code") ? decodeTime(raw["unknown_code"]) : undefined;
  if (v_unknown_code instanceof Refusal) return refusal;
  const v_client_dropped_records = Object.hasOwn(raw, "client_dropped_records") ? decodeTime(raw["client_dropped_records"]) : undefined;
  if (v_client_dropped_records instanceof Refusal) return refusal;
  const v_client_dropped_total = Object.hasOwn(raw, "client_dropped_total") ? decodeTime(raw["client_dropped_total"]) : undefined;
  if (v_client_dropped_total instanceof Refusal) return refusal;
  const v_client_drop_causes = Object.hasOwn(raw, "client_drop_causes") ? decodeCounts(raw["client_drop_causes"]) : undefined;
  if (v_client_drop_causes instanceof Refusal) return refusal;
  const v_notice = Object.hasOwn(raw, "notice") ? decodeNotice(raw["notice"]) : undefined;
  if (v_notice instanceof Refusal) return refusal;
  const v_retained_days = Object.hasOwn(raw, "retained_days") ? decodeTime(raw["retained_days"]) : undefined;
  if (v_retained_days instanceof Refusal) return refusal;
  const v_builds = Object.hasOwn(raw, "builds") ? decodeBuilds(raw["builds"]) : undefined;
  if (v_builds instanceof Refusal) return refusal;
  const v_finding_count = Object.hasOwn(raw, "finding_count") ? decodeTime(raw["finding_count"]) : undefined;
  if (v_finding_count instanceof Refusal) return refusal;
  const v_next_offset = Object.hasOwn(raw, "next_offset") ? decodeOptionalTime(raw["next_offset"]) : undefined;
  if (v_next_offset instanceof Refusal) return refusal;
  return { schema: v_schema, status: v_status, coverage_complete: v_coverage_complete, findings: v_findings, ...(v_day === undefined ? {} : { day: v_day }), ...(v_from_ms === undefined ? {} : { from_ms: v_from_ms }), ...(v_to_ms === undefined ? {} : { to_ms: v_to_ms }), ...(v_coverage === undefined ? {} : { coverage: v_coverage }), ...(v_unknown_code === undefined ? {} : { unknown_code: v_unknown_code }), ...(v_client_dropped_records === undefined ? {} : { client_dropped_records: v_client_dropped_records }), ...(v_client_dropped_total === undefined ? {} : { client_dropped_total: v_client_dropped_total }), ...(v_client_drop_causes === undefined ? {} : { client_drop_causes: v_client_drop_causes }), ...(v_notice === undefined ? {} : { notice: v_notice }), ...(v_retained_days === undefined ? {} : { retained_days: v_retained_days }), ...(v_builds === undefined ? {} : { builds: v_builds }), ...(v_finding_count === undefined ? {} : { finding_count: v_finding_count }), ...(v_next_offset === undefined ? {} : { next_offset: v_next_offset }) };
}

export type T_DigestAnswer = { readonly tag: T_DigestTag; readonly value: T_DigestValue };

export function decodeDigestAnswer(raw: unknown): T_DigestAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeDigestTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeDigestValue(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_OverviewTag = "overview";

export function decodeOverviewTag(raw: unknown): T_OverviewTag | Refusal {
  return raw === "overview" ? raw : refusal;
}

export type T_Quality = "valid" | "incomplete" | "no_data" | "unverified";

export function decodeQuality(raw: unknown): T_Quality | Refusal {
  return raw === "valid" || raw === "incomplete" || raw === "no_data" || raw === "unverified" ? raw : refusal;
}

export type T_Dimensions = { readonly operation: T_Label; readonly milestone: T_Label; readonly platform: T_Label; readonly surface: T_Label; readonly engine: T_Label; readonly build: T_Label; readonly source: T_Label; readonly outcome: T_Label; readonly kind?: T_Label; readonly trigger?: T_Label; readonly interaction?: T_Label; readonly mounted?: T_Label; readonly ws_messages?: T_Label; readonly react_commits?: T_Label; readonly stream?: T_Label; readonly visibility?: T_Label; readonly detector?: T_Label };

export function decodeDimensions(raw: unknown): T_Dimensions | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["operation", "milestone", "platform", "surface", "engine", "build", "source", "outcome", "kind", "trigger", "interaction", "mounted", "ws_messages", "react_commits", "stream", "visibility", "detector"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "operation")) return refusal;
  const v_operation = decodeLabel(raw["operation"]);
  if (v_operation instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "milestone")) return refusal;
  const v_milestone = decodeLabel(raw["milestone"]);
  if (v_milestone instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "platform")) return refusal;
  const v_platform = decodeLabel(raw["platform"]);
  if (v_platform instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "surface")) return refusal;
  const v_surface = decodeLabel(raw["surface"]);
  if (v_surface instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "engine")) return refusal;
  const v_engine = decodeLabel(raw["engine"]);
  if (v_engine instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "build")) return refusal;
  const v_build = decodeLabel(raw["build"]);
  if (v_build instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "source")) return refusal;
  const v_source = decodeLabel(raw["source"]);
  if (v_source instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "outcome")) return refusal;
  const v_outcome = decodeLabel(raw["outcome"]);
  if (v_outcome instanceof Refusal) return refusal;
  const v_kind = Object.hasOwn(raw, "kind") ? decodeLabel(raw["kind"]) : undefined;
  if (v_kind instanceof Refusal) return refusal;
  const v_trigger = Object.hasOwn(raw, "trigger") ? decodeLabel(raw["trigger"]) : undefined;
  if (v_trigger instanceof Refusal) return refusal;
  const v_interaction = Object.hasOwn(raw, "interaction") ? decodeLabel(raw["interaction"]) : undefined;
  if (v_interaction instanceof Refusal) return refusal;
  const v_mounted = Object.hasOwn(raw, "mounted") ? decodeLabel(raw["mounted"]) : undefined;
  if (v_mounted instanceof Refusal) return refusal;
  const v_ws_messages = Object.hasOwn(raw, "ws_messages") ? decodeLabel(raw["ws_messages"]) : undefined;
  if (v_ws_messages instanceof Refusal) return refusal;
  const v_react_commits = Object.hasOwn(raw, "react_commits") ? decodeLabel(raw["react_commits"]) : undefined;
  if (v_react_commits instanceof Refusal) return refusal;
  const v_stream = Object.hasOwn(raw, "stream") ? decodeLabel(raw["stream"]) : undefined;
  if (v_stream instanceof Refusal) return refusal;
  const v_visibility = Object.hasOwn(raw, "visibility") ? decodeLabel(raw["visibility"]) : undefined;
  if (v_visibility instanceof Refusal) return refusal;
  const v_detector = Object.hasOwn(raw, "detector") ? decodeLabel(raw["detector"]) : undefined;
  if (v_detector instanceof Refusal) return refusal;
  return { operation: v_operation, milestone: v_milestone, platform: v_platform, surface: v_surface, engine: v_engine, build: v_build, source: v_source, outcome: v_outcome, ...(v_kind === undefined ? {} : { kind: v_kind }), ...(v_trigger === undefined ? {} : { trigger: v_trigger }), ...(v_interaction === undefined ? {} : { interaction: v_interaction }), ...(v_mounted === undefined ? {} : { mounted: v_mounted }), ...(v_ws_messages === undefined ? {} : { ws_messages: v_ws_messages }), ...(v_react_commits === undefined ? {} : { react_commits: v_react_commits }), ...(v_stream === undefined ? {} : { stream: v_stream }), ...(v_visibility === undefined ? {} : { visibility: v_visibility }), ...(v_detector === undefined ? {} : { detector: v_detector }) };
}

export type T_Ratio = number & { readonly [brand]: "SignalViews.Ratio" };

export function isRatio(raw: unknown): raw is T_Ratio {
  return typeof raw === "number" && Number.isFinite(raw);
}
export function makeRatio(raw: unknown): T_Ratio | Refusal {
  return isRatio(raw) ? raw : refusal;
}

export function decodeRatio(raw: unknown): T_Ratio | Refusal {
  return makeRatio(raw);
}

export type T_Measure = T_Ratio | null;

export function decodeMeasure(raw: unknown): T_Measure | Refusal {
  return raw === null ? null : decodeRatio(raw);
}

export type T_Delivery = { readonly observed_begun: T_Time; readonly delivered_ends: T_Time; readonly dropped_active: T_Time; readonly dropped_buffer: T_Time; readonly missing_samples: T_Time; readonly pending_after: T_Time; readonly sequence_gaps: T_Time };

export function decodeDelivery(raw: unknown): T_Delivery | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["observed_begun", "delivered_ends", "dropped_active", "dropped_buffer", "missing_samples", "pending_after", "sequence_gaps"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "observed_begun")) return refusal;
  const v_observed_begun = decodeTime(raw["observed_begun"]);
  if (v_observed_begun instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "delivered_ends")) return refusal;
  const v_delivered_ends = decodeTime(raw["delivered_ends"]);
  if (v_delivered_ends instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "dropped_active")) return refusal;
  const v_dropped_active = decodeTime(raw["dropped_active"]);
  if (v_dropped_active instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "dropped_buffer")) return refusal;
  const v_dropped_buffer = decodeTime(raw["dropped_buffer"]);
  if (v_dropped_buffer instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "missing_samples")) return refusal;
  const v_missing_samples = decodeTime(raw["missing_samples"]);
  if (v_missing_samples instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "pending_after")) return refusal;
  const v_pending_after = decodeTime(raw["pending_after"]);
  if (v_pending_after instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "sequence_gaps")) return refusal;
  const v_sequence_gaps = decodeTime(raw["sequence_gaps"]);
  if (v_sequence_gaps instanceof Refusal) return refusal;
  return { observed_begun: v_observed_begun, delivered_ends: v_delivered_ends, dropped_active: v_dropped_active, dropped_buffer: v_dropped_buffer, missing_samples: v_missing_samples, pending_after: v_pending_after, sequence_gaps: v_sequence_gaps };
}

export type T_Verdict = "pass" | "warn" | "breach" | "insufficient_samples" | "incomplete" | "observed";

export function decodeVerdict(raw: unknown): T_Verdict | Refusal {
  return raw === "pass" || raw === "warn" || raw === "breach" || raw === "insufficient_samples" || raw === "incomplete" || raw === "observed" ? raw : refusal;
}

export type T_TrendPoint = { readonly start_ms: T_Time; readonly count: T_Time; readonly p95_upper_ms: T_OptionalTime };

export function decodeTrendPoint(raw: unknown): T_TrendPoint | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["start_ms", "count", "p95_upper_ms"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "start_ms")) return refusal;
  const v_start_ms = decodeTime(raw["start_ms"]);
  if (v_start_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "count")) return refusal;
  const v_count = decodeTime(raw["count"]);
  if (v_count instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "p95_upper_ms")) return refusal;
  const v_p95_upper_ms = decodeOptionalTime(raw["p95_upper_ms"]);
  if (v_p95_upper_ms instanceof Refusal) return refusal;
  return { start_ms: v_start_ms, count: v_count, p95_upper_ms: v_p95_upper_ms };
}

export type T_Trend = readonly T_TrendPoint[];

export function decodeTrend(raw: unknown): T_Trend | Refusal {
  if (!array(raw) || raw.length > 512) return refusal;
  const values = new Array<T_TrendPoint>();
  for (const item of raw) {
    const value = decodeTrendPoint(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Slo = { readonly labels: T_Dimensions; readonly sample_count: T_Time; readonly delivery_ratio: T_Measure; readonly delivery?: T_Delivery; readonly coverage_status: T_Quality; readonly budget_status: T_Verdict; readonly certain_breach?: T_Flag; readonly budget_id?: T_Label; readonly budget_target_ms?: T_Time; readonly budget_breach_ms?: T_Time; readonly over_budget_samples?: T_Time; readonly p50_upper_ms: T_OptionalTime; readonly p95_upper_ms: T_OptionalTime; readonly p99_upper_ms: T_OptionalTime; readonly p95_overflow?: T_Flag; readonly trend?: T_Trend };

export function decodeSlo(raw: unknown): T_Slo | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["labels", "sample_count", "delivery_ratio", "delivery", "coverage_status", "budget_status", "certain_breach", "budget_id", "budget_target_ms", "budget_breach_ms", "over_budget_samples", "p50_upper_ms", "p95_upper_ms", "p99_upper_ms", "p95_overflow", "trend"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "labels")) return refusal;
  const v_labels = decodeDimensions(raw["labels"]);
  if (v_labels instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "sample_count")) return refusal;
  const v_sample_count = decodeTime(raw["sample_count"]);
  if (v_sample_count instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "delivery_ratio")) return refusal;
  const v_delivery_ratio = decodeMeasure(raw["delivery_ratio"]);
  if (v_delivery_ratio instanceof Refusal) return refusal;
  const v_delivery = Object.hasOwn(raw, "delivery") ? decodeDelivery(raw["delivery"]) : undefined;
  if (v_delivery instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "coverage_status")) return refusal;
  const v_coverage_status = decodeQuality(raw["coverage_status"]);
  if (v_coverage_status instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "budget_status")) return refusal;
  const v_budget_status = decodeVerdict(raw["budget_status"]);
  if (v_budget_status instanceof Refusal) return refusal;
  const v_certain_breach = Object.hasOwn(raw, "certain_breach") ? decodeFlag(raw["certain_breach"]) : undefined;
  if (v_certain_breach instanceof Refusal) return refusal;
  const v_budget_id = Object.hasOwn(raw, "budget_id") ? decodeLabel(raw["budget_id"]) : undefined;
  if (v_budget_id instanceof Refusal) return refusal;
  const v_budget_target_ms = Object.hasOwn(raw, "budget_target_ms") ? decodeTime(raw["budget_target_ms"]) : undefined;
  if (v_budget_target_ms instanceof Refusal) return refusal;
  const v_budget_breach_ms = Object.hasOwn(raw, "budget_breach_ms") ? decodeTime(raw["budget_breach_ms"]) : undefined;
  if (v_budget_breach_ms instanceof Refusal) return refusal;
  const v_over_budget_samples = Object.hasOwn(raw, "over_budget_samples") ? decodeTime(raw["over_budget_samples"]) : undefined;
  if (v_over_budget_samples instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "p50_upper_ms")) return refusal;
  const v_p50_upper_ms = decodeOptionalTime(raw["p50_upper_ms"]);
  if (v_p50_upper_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "p95_upper_ms")) return refusal;
  const v_p95_upper_ms = decodeOptionalTime(raw["p95_upper_ms"]);
  if (v_p95_upper_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "p99_upper_ms")) return refusal;
  const v_p99_upper_ms = decodeOptionalTime(raw["p99_upper_ms"]);
  if (v_p99_upper_ms instanceof Refusal) return refusal;
  const v_p95_overflow = Object.hasOwn(raw, "p95_overflow") ? decodeFlag(raw["p95_overflow"]) : undefined;
  if (v_p95_overflow instanceof Refusal) return refusal;
  const v_trend = Object.hasOwn(raw, "trend") ? decodeTrend(raw["trend"]) : undefined;
  if (v_trend instanceof Refusal) return refusal;
  return { labels: v_labels, sample_count: v_sample_count, delivery_ratio: v_delivery_ratio, ...(v_delivery === undefined ? {} : { delivery: v_delivery }), coverage_status: v_coverage_status, budget_status: v_budget_status, ...(v_certain_breach === undefined ? {} : { certain_breach: v_certain_breach }), ...(v_budget_id === undefined ? {} : { budget_id: v_budget_id }), ...(v_budget_target_ms === undefined ? {} : { budget_target_ms: v_budget_target_ms }), ...(v_budget_breach_ms === undefined ? {} : { budget_breach_ms: v_budget_breach_ms }), ...(v_over_budget_samples === undefined ? {} : { over_budget_samples: v_over_budget_samples }), p50_upper_ms: v_p50_upper_ms, p95_upper_ms: v_p95_upper_ms, p99_upper_ms: v_p99_upper_ms, ...(v_p95_overflow === undefined ? {} : { p95_overflow: v_p95_overflow }), ...(v_trend === undefined ? {} : { trend: v_trend }) };
}

export type T_Slos = readonly T_Slo[];

export function decodeSlos(raw: unknown): T_Slos | Refusal {
  if (!array(raw) || raw.length > 24) return refusal;
  const values = new Array<T_Slo>();
  for (const item of raw) {
    const value = decodeSlo(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Summary = { readonly from_ms: T_Time; readonly regression: T_Time; readonly no_change_detected: T_Time; readonly insufficient_evidence: T_Time };

export function decodeSummary(raw: unknown): T_Summary | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["from_ms", "regression", "no_change_detected", "insufficient_evidence"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "from_ms")) return refusal;
  const v_from_ms = decodeTime(raw["from_ms"]);
  if (v_from_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "regression")) return refusal;
  const v_regression = decodeTime(raw["regression"]);
  if (v_regression instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "no_change_detected")) return refusal;
  const v_no_change_detected = decodeTime(raw["no_change_detected"]);
  if (v_no_change_detected instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "insufficient_evidence")) return refusal;
  const v_insufficient_evidence = decodeTime(raw["insufficient_evidence"]);
  if (v_insufficient_evidence instanceof Refusal) return refusal;
  return { from_ms: v_from_ms, regression: v_regression, no_change_detected: v_no_change_detected, insufficient_evidence: v_insufficient_evidence };
}

export type T_Change = { readonly over_ms: T_Time; readonly samples: T_Time; readonly previous_samples: T_Time; readonly p_value: T_Ratio };

export function decodeChange(raw: unknown): T_Change | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["over_ms", "samples", "previous_samples", "p_value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "over_ms")) return refusal;
  const v_over_ms = decodeTime(raw["over_ms"]);
  if (v_over_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "samples")) return refusal;
  const v_samples = decodeTime(raw["samples"]);
  if (v_samples instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "previous_samples")) return refusal;
  const v_previous_samples = decodeTime(raw["previous_samples"]);
  if (v_previous_samples instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "p_value")) return refusal;
  const v_p_value = decodeRatio(raw["p_value"]);
  if (v_p_value instanceof Refusal) return refusal;
  return { over_ms: v_over_ms, samples: v_samples, previous_samples: v_previous_samples, p_value: v_p_value };
}

export type T_Changes = readonly T_Change[];

export function decodeChanges(raw: unknown): T_Changes | Refusal {
  if (!array(raw) || raw.length > 3) return refusal;
  const values = new Array<T_Change>();
  for (const item of raw) {
    const value = decodeChange(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Regression = { readonly labels: T_Dimensions; readonly coverage_status: T_Quality; readonly delivery_ratio: T_Measure; readonly sample_count: T_Time; readonly previous_builds: T_Time; readonly previous_sample_count: T_Time; readonly slower: T_Changes };

export function decodeRegression(raw: unknown): T_Regression | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["labels", "coverage_status", "delivery_ratio", "sample_count", "previous_builds", "previous_sample_count", "slower"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "labels")) return refusal;
  const v_labels = decodeDimensions(raw["labels"]);
  if (v_labels instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "coverage_status")) return refusal;
  const v_coverage_status = decodeQuality(raw["coverage_status"]);
  if (v_coverage_status instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "delivery_ratio")) return refusal;
  const v_delivery_ratio = decodeMeasure(raw["delivery_ratio"]);
  if (v_delivery_ratio instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "sample_count")) return refusal;
  const v_sample_count = decodeTime(raw["sample_count"]);
  if (v_sample_count instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "previous_builds")) return refusal;
  const v_previous_builds = decodeTime(raw["previous_builds"]);
  if (v_previous_builds instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "previous_sample_count")) return refusal;
  const v_previous_sample_count = decodeTime(raw["previous_sample_count"]);
  if (v_previous_sample_count instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "slower")) return refusal;
  const v_slower = decodeChanges(raw["slower"]);
  if (v_slower instanceof Refusal) return refusal;
  return { labels: v_labels, coverage_status: v_coverage_status, delivery_ratio: v_delivery_ratio, sample_count: v_sample_count, previous_builds: v_previous_builds, previous_sample_count: v_previous_sample_count, slower: v_slower };
}

export type T_Regressions = readonly T_Regression[];

export function decodeRegressions(raw: unknown): T_Regressions | Refusal {
  if (!array(raw) || raw.length > 6) return refusal;
  const values = new Array<T_Regression>();
  for (const item of raw) {
    const value = decodeRegression(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Performance = { readonly coverage_status: T_Quality; readonly local_query_complete: T_Flag; readonly issues: T_Labels; readonly status_counts: T_Counts; readonly matched_slo_rows: T_Time; readonly omitted_slo_rows: T_Time; readonly response_budget_exhausted: T_Flag; readonly truncated: T_Flag; readonly slo_rows: T_Slos; readonly build_comparison: T_Summary; readonly build_regressions: T_Regressions; readonly omitted_build_regressions: T_Time; readonly unobserved_page_tail: T_Label; readonly next_hint?: T_Label };

export function decodePerformance(raw: unknown): T_Performance | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["coverage_status", "local_query_complete", "issues", "status_counts", "matched_slo_rows", "omitted_slo_rows", "response_budget_exhausted", "truncated", "slo_rows", "build_comparison", "build_regressions", "omitted_build_regressions", "unobserved_page_tail", "next_hint"];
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
  return { coverage_status: v_coverage_status, local_query_complete: v_local_query_complete, issues: v_issues, status_counts: v_status_counts, matched_slo_rows: v_matched_slo_rows, omitted_slo_rows: v_omitted_slo_rows, response_budget_exhausted: v_response_budget_exhausted, truncated: v_truncated, slo_rows: v_slo_rows, build_comparison: v_build_comparison, build_regressions: v_build_regressions, omitted_build_regressions: v_omitted_build_regressions, unobserved_page_tail: v_unobserved_page_tail, ...(v_next_hint === undefined ? {} : { next_hint: v_next_hint }) };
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
