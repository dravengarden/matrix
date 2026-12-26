// Generated from contract.tsp. Do not edit.
export * from "./contract.part1.generated.ts";
import { Refusal, record, refusal, type T_Time, decodeTime, type T_Totals, decodeTotals, type T_Producers, decodeProducers, type T_ActivityTag, decodeActivityTag, type T_Label, decodeLabel, type T_Filters, decodeFilters, type T_Timeline, decodeTimeline, type T_Rate, decodeRate, type T_Flag, decodeFlag, array, type T_Labels, decodeLabels, type T_Name, decodeName, type T_Count, decodeCount, type T_Ratio, decodeRatio, type T_CacheTotals, decodeCacheTotals, type T_Models, decodeModels, type T_Counts, decodeCounts, type T_Coverage, decodeCoverage } from "./contract.part1.generated.ts";


export type T_Definition = { readonly minimumInputTokens: T_Time; readonly maximumHitRatePercent: T_Time };

export function decodeDefinition(raw: unknown): T_Definition | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["minimumInputTokens", "maximumHitRatePercent"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "minimumInputTokens")) return refusal;
  const v_minimumInputTokens = decodeTime(raw["minimumInputTokens"]);
  if (v_minimumInputTokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "maximumHitRatePercent")) return refusal;
  const v_maximumHitRatePercent = decodeTime(raw["maximumHitRatePercent"]);
  if (v_maximumHitRatePercent instanceof Refusal) return refusal;
  return { minimumInputTokens: v_minimumInputTokens, maximumHitRatePercent: v_maximumHitRatePercent };
}

export type T_Breakdown = Readonly<Record<string, T_Totals>>;

export function decodeBreakdown(raw: unknown): T_Breakdown | Refusal {
  if (!record(raw) || Object.keys(raw).length > 4096) return refusal;
  const values: Record<string, T_Totals> = {};
  for (const key of Object.keys(raw)) {
    if (Object.hasOwn(Object.prototype, key) || !key.isWellFormed() || Array.from(key).length > 200) return refusal;
    const value = decodeTotals(raw[key]);
    if (value instanceof Refusal) return refusal;
    values[key] = value;
  }
  return values;
}

export type T_Cross = Readonly<Record<string, T_Breakdown>>;

export function decodeCross(raw: unknown): T_Cross | Refusal {
  if (!record(raw) || Object.keys(raw).length > 4096) return refusal;
  const values: Record<string, T_Breakdown> = {};
  for (const key of Object.keys(raw)) {
    if (Object.hasOwn(Object.prototype, key) || !key.isWellFormed() || Array.from(key).length > 200) return refusal;
    const value = decodeBreakdown(raw[key]);
    if (value instanceof Refusal) return refusal;
    values[key] = value;
  }
  return values;
}

export type T_LowHit = { readonly definition: T_Definition; readonly summary: T_Totals; readonly byCause: T_Breakdown; readonly byCauseModel: T_Cross };

export function decodeLowHit(raw: unknown): T_LowHit | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["definition", "summary", "byCause", "byCauseModel"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "definition")) return refusal;
  const v_definition = decodeDefinition(raw["definition"]);
  if (v_definition instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "summary")) return refusal;
  const v_summary = decodeTotals(raw["summary"]);
  if (v_summary instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byCause")) return refusal;
  const v_byCause = decodeBreakdown(raw["byCause"]);
  if (v_byCause instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byCauseModel")) return refusal;
  const v_byCauseModel = decodeCross(raw["byCauseModel"]);
  if (v_byCauseModel instanceof Refusal) return refusal;
  return { definition: v_definition, summary: v_summary, byCause: v_byCause, byCauseModel: v_byCauseModel };
}

export type T_Sources = { readonly producers: T_Producers };

export function decodeSources(raw: unknown): T_Sources | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["producers"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "producers")) return refusal;
  const v_producers = decodeProducers(raw["producers"]);
  if (v_producers instanceof Refusal) return refusal;
  return { producers: v_producers };
}

export type T_ActivityReport = { readonly tag: T_ActivityTag; readonly fromMs: T_Time; readonly toMs: T_Time; readonly windowSeconds: T_Time; readonly bucket: T_Label; readonly filters: T_Filters; readonly timeline: T_Timeline; readonly lowHit: T_LowHit; readonly source: T_Label; readonly windowField: T_Label; readonly retentionDays: T_Time; readonly summary: T_Totals; readonly coverage: T_Sources; readonly byAgent: T_Breakdown; readonly byAgentModel: T_Cross; readonly byAgentModelFamily: T_Cross; readonly byAgentRequestRole: T_Cross; readonly byMachine: T_Breakdown; readonly byOperation: T_Breakdown; readonly byModel: T_Breakdown; readonly byResolvedModel: T_Breakdown; readonly byBillingModel: T_Breakdown; readonly byModelRevision: T_Breakdown; readonly byModelFamily: T_Breakdown; readonly byRequestRole: T_Breakdown; readonly byProtocol: T_Breakdown; readonly byClientProtocol: T_Breakdown; readonly byUpstreamProtocol: T_Breakdown; readonly byTranslationMode: T_Breakdown; readonly byThinkingMode: T_Breakdown; readonly byReasoningEffort: T_Breakdown; readonly bySessionAttribution: T_Breakdown; readonly byTrafficSource: T_Breakdown; readonly byGatewayBuild: T_Breakdown; readonly bySchemaVersion: T_Breakdown; readonly byAgentOperation: T_Cross; readonly byAgentBillingModel: T_Cross };

export function decodeActivityReport(raw: unknown): T_ActivityReport | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "fromMs", "toMs", "windowSeconds", "bucket", "filters", "timeline", "lowHit", "source", "windowField", "retentionDays", "summary", "coverage", "byAgent", "byAgentModel", "byAgentModelFamily", "byAgentRequestRole", "byMachine", "byOperation", "byModel", "byResolvedModel", "byBillingModel", "byModelRevision", "byModelFamily", "byRequestRole", "byProtocol", "byClientProtocol", "byUpstreamProtocol", "byTranslationMode", "byThinkingMode", "byReasoningEffort", "bySessionAttribution", "byTrafficSource", "byGatewayBuild", "bySchemaVersion", "byAgentOperation", "byAgentBillingModel"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeActivityTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "fromMs")) return refusal;
  const v_fromMs = decodeTime(raw["fromMs"]);
  if (v_fromMs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "toMs")) return refusal;
  const v_toMs = decodeTime(raw["toMs"]);
  if (v_toMs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "windowSeconds")) return refusal;
  const v_windowSeconds = decodeTime(raw["windowSeconds"]);
  if (v_windowSeconds instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "bucket")) return refusal;
  const v_bucket = decodeLabel(raw["bucket"]);
  if (v_bucket instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "filters")) return refusal;
  const v_filters = decodeFilters(raw["filters"]);
  if (v_filters instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "timeline")) return refusal;
  const v_timeline = decodeTimeline(raw["timeline"]);
  if (v_timeline instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "lowHit")) return refusal;
  const v_lowHit = decodeLowHit(raw["lowHit"]);
  if (v_lowHit instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "source")) return refusal;
  const v_source = decodeLabel(raw["source"]);
  if (v_source instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "windowField")) return refusal;
  const v_windowField = decodeLabel(raw["windowField"]);
  if (v_windowField instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "retentionDays")) return refusal;
  const v_retentionDays = decodeTime(raw["retentionDays"]);
  if (v_retentionDays instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "summary")) return refusal;
  const v_summary = decodeTotals(raw["summary"]);
  if (v_summary instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "coverage")) return refusal;
  const v_coverage = decodeSources(raw["coverage"]);
  if (v_coverage instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byAgent")) return refusal;
  const v_byAgent = decodeBreakdown(raw["byAgent"]);
  if (v_byAgent instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byAgentModel")) return refusal;
  const v_byAgentModel = decodeCross(raw["byAgentModel"]);
  if (v_byAgentModel instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byAgentModelFamily")) return refusal;
  const v_byAgentModelFamily = decodeCross(raw["byAgentModelFamily"]);
  if (v_byAgentModelFamily instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byAgentRequestRole")) return refusal;
  const v_byAgentRequestRole = decodeCross(raw["byAgentRequestRole"]);
  if (v_byAgentRequestRole instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byMachine")) return refusal;
  const v_byMachine = decodeBreakdown(raw["byMachine"]);
  if (v_byMachine instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byOperation")) return refusal;
  const v_byOperation = decodeBreakdown(raw["byOperation"]);
  if (v_byOperation instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byModel")) return refusal;
  const v_byModel = decodeBreakdown(raw["byModel"]);
  if (v_byModel instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byResolvedModel")) return refusal;
  const v_byResolvedModel = decodeBreakdown(raw["byResolvedModel"]);
  if (v_byResolvedModel instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byBillingModel")) return refusal;
  const v_byBillingModel = decodeBreakdown(raw["byBillingModel"]);
  if (v_byBillingModel instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byModelRevision")) return refusal;
  const v_byModelRevision = decodeBreakdown(raw["byModelRevision"]);
  if (v_byModelRevision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byModelFamily")) return refusal;
  const v_byModelFamily = decodeBreakdown(raw["byModelFamily"]);
  if (v_byModelFamily instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byRequestRole")) return refusal;
  const v_byRequestRole = decodeBreakdown(raw["byRequestRole"]);
  if (v_byRequestRole instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byProtocol")) return refusal;
  const v_byProtocol = decodeBreakdown(raw["byProtocol"]);
  if (v_byProtocol instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byClientProtocol")) return refusal;
  const v_byClientProtocol = decodeBreakdown(raw["byClientProtocol"]);
  if (v_byClientProtocol instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byUpstreamProtocol")) return refusal;
  const v_byUpstreamProtocol = decodeBreakdown(raw["byUpstreamProtocol"]);
  if (v_byUpstreamProtocol instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byTranslationMode")) return refusal;
  const v_byTranslationMode = decodeBreakdown(raw["byTranslationMode"]);
  if (v_byTranslationMode instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byThinkingMode")) return refusal;
  const v_byThinkingMode = decodeBreakdown(raw["byThinkingMode"]);
  if (v_byThinkingMode instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byReasoningEffort")) return refusal;
  const v_byReasoningEffort = decodeBreakdown(raw["byReasoningEffort"]);
  if (v_byReasoningEffort instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "bySessionAttribution")) return refusal;
  const v_bySessionAttribution = decodeBreakdown(raw["bySessionAttribution"]);
  if (v_bySessionAttribution instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byTrafficSource")) return refusal;
  const v_byTrafficSource = decodeBreakdown(raw["byTrafficSource"]);
  if (v_byTrafficSource instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byGatewayBuild")) return refusal;
  const v_byGatewayBuild = decodeBreakdown(raw["byGatewayBuild"]);
  if (v_byGatewayBuild instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "bySchemaVersion")) return refusal;
  const v_bySchemaVersion = decodeBreakdown(raw["bySchemaVersion"]);
  if (v_bySchemaVersion instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byAgentOperation")) return refusal;
  const v_byAgentOperation = decodeCross(raw["byAgentOperation"]);
  if (v_byAgentOperation instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byAgentBillingModel")) return refusal;
  const v_byAgentBillingModel = decodeCross(raw["byAgentBillingModel"]);
  if (v_byAgentBillingModel instanceof Refusal) return refusal;
  return { tag: v_tag, fromMs: v_fromMs, toMs: v_toMs, windowSeconds: v_windowSeconds, bucket: v_bucket, filters: v_filters, timeline: v_timeline, lowHit: v_lowHit, source: v_source, windowField: v_windowField, retentionDays: v_retentionDays, summary: v_summary, coverage: v_coverage, byAgent: v_byAgent, byAgentModel: v_byAgentModel, byAgentModelFamily: v_byAgentModelFamily, byAgentRequestRole: v_byAgentRequestRole, byMachine: v_byMachine, byOperation: v_byOperation, byModel: v_byModel, byResolvedModel: v_byResolvedModel, byBillingModel: v_byBillingModel, byModelRevision: v_byModelRevision, byModelFamily: v_byModelFamily, byRequestRole: v_byRequestRole, byProtocol: v_byProtocol, byClientProtocol: v_byClientProtocol, byUpstreamProtocol: v_byUpstreamProtocol, byTranslationMode: v_byTranslationMode, byThinkingMode: v_byThinkingMode, byReasoningEffort: v_byReasoningEffort, bySessionAttribution: v_bySessionAttribution, byTrafficSource: v_byTrafficSource, byGatewayBuild: v_byGatewayBuild, bySchemaVersion: v_bySchemaVersion, byAgentOperation: v_byAgentOperation, byAgentBillingModel: v_byAgentBillingModel };
}

export type T_ExperimentTag = "experiment";

export function decodeExperimentTag(raw: unknown): T_ExperimentTag | Refusal {
  return raw === "experiment" ? raw : refusal;
}

export type T_Role = "control" | "treatment";

export function decodeRole(raw: unknown): T_Role | Refusal {
  return raw === "control" || raw === "treatment" ? raw : refusal;
}

export type T_ArmStats = { readonly role: T_Role; readonly weight_bps: T_Time; readonly assigned_total: T_Time; readonly exposed: T_Time; readonly assigned_unexposed: T_Time; readonly zero_calls: T_Time; readonly usage_telemetry_complete: T_Time; readonly total_calls: T_Time; readonly error_rate: T_Rate; readonly repeat_help_rate: T_Rate; readonly calls_result_pagination_rate: T_Rate; readonly tokens_per_turn: T_Rate; readonly p95_latency_ms: T_Time };

export function decodeArmStats(raw: unknown): T_ArmStats | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["role", "weight_bps", "assigned_total", "exposed", "assigned_unexposed", "zero_calls", "usage_telemetry_complete", "total_calls", "error_rate", "repeat_help_rate", "calls_result_pagination_rate", "tokens_per_turn", "p95_latency_ms"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "role")) return refusal;
  const v_role = decodeRole(raw["role"]);
  if (v_role instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "weight_bps")) return refusal;
  const v_weight_bps = decodeTime(raw["weight_bps"]);
  if (v_weight_bps instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "assigned_total")) return refusal;
  const v_assigned_total = decodeTime(raw["assigned_total"]);
  if (v_assigned_total instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "exposed")) return refusal;
  const v_exposed = decodeTime(raw["exposed"]);
  if (v_exposed instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "assigned_unexposed")) return refusal;
  const v_assigned_unexposed = decodeTime(raw["assigned_unexposed"]);
  if (v_assigned_unexposed instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "zero_calls")) return refusal;
  const v_zero_calls = decodeTime(raw["zero_calls"]);
  if (v_zero_calls instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "usage_telemetry_complete")) return refusal;
  const v_usage_telemetry_complete = decodeTime(raw["usage_telemetry_complete"]);
  if (v_usage_telemetry_complete instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "total_calls")) return refusal;
  const v_total_calls = decodeTime(raw["total_calls"]);
  if (v_total_calls instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "error_rate")) return refusal;
  const v_error_rate = decodeRate(raw["error_rate"]);
  if (v_error_rate instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "repeat_help_rate")) return refusal;
  const v_repeat_help_rate = decodeRate(raw["repeat_help_rate"]);
  if (v_repeat_help_rate instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "calls_result_pagination_rate")) return refusal;
  const v_calls_result_pagination_rate = decodeRate(raw["calls_result_pagination_rate"]);
  if (v_calls_result_pagination_rate instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "tokens_per_turn")) return refusal;
  const v_tokens_per_turn = decodeRate(raw["tokens_per_turn"]);
  if (v_tokens_per_turn instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "p95_latency_ms")) return refusal;
  const v_p95_latency_ms = decodeTime(raw["p95_latency_ms"]);
  if (v_p95_latency_ms instanceof Refusal) return refusal;
  return { role: v_role, weight_bps: v_weight_bps, assigned_total: v_assigned_total, exposed: v_exposed, assigned_unexposed: v_assigned_unexposed, zero_calls: v_zero_calls, usage_telemetry_complete: v_usage_telemetry_complete, total_calls: v_total_calls, error_rate: v_error_rate, repeat_help_rate: v_repeat_help_rate, calls_result_pagination_rate: v_calls_result_pagination_rate, tokens_per_turn: v_tokens_per_turn, p95_latency_ms: v_p95_latency_ms };
}

export type T_Stats = Readonly<Record<string, T_ArmStats>>;

export function decodeStats(raw: unknown): T_Stats | Refusal {
  if (!record(raw) || Object.keys(raw).length > 128) return refusal;
  const values: Record<string, T_ArmStats> = {};
  for (const key of Object.keys(raw)) {
    if (Object.hasOwn(Object.prototype, key) || !key.isWellFormed() || Array.from(key).length > 200) return refusal;
    const value = decodeArmStats(raw[key]);
    if (value instanceof Refusal) return refusal;
    values[key] = value;
  }
  return values;
}

export type T_CellStats = { readonly provider: T_Label; readonly model: T_Label; readonly assigned_control: T_Time; readonly assigned_treatment: T_Time; readonly exposed_control: T_Time; readonly exposed_treatment: T_Time; readonly coverage_control: T_Rate; readonly coverage_treatment: T_Rate; readonly facts_loss_detected: T_Flag };

export function decodeCellStats(raw: unknown): T_CellStats | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["provider", "model", "assigned_control", "assigned_treatment", "exposed_control", "exposed_treatment", "coverage_control", "coverage_treatment", "facts_loss_detected"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "provider")) return refusal;
  const v_provider = decodeLabel(raw["provider"]);
  if (v_provider instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "model")) return refusal;
  const v_model = decodeLabel(raw["model"]);
  if (v_model instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "assigned_control")) return refusal;
  const v_assigned_control = decodeTime(raw["assigned_control"]);
  if (v_assigned_control instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "assigned_treatment")) return refusal;
  const v_assigned_treatment = decodeTime(raw["assigned_treatment"]);
  if (v_assigned_treatment instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "exposed_control")) return refusal;
  const v_exposed_control = decodeTime(raw["exposed_control"]);
  if (v_exposed_control instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "exposed_treatment")) return refusal;
  const v_exposed_treatment = decodeTime(raw["exposed_treatment"]);
  if (v_exposed_treatment instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "coverage_control")) return refusal;
  const v_coverage_control = decodeRate(raw["coverage_control"]);
  if (v_coverage_control instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "coverage_treatment")) return refusal;
  const v_coverage_treatment = decodeRate(raw["coverage_treatment"]);
  if (v_coverage_treatment instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "facts_loss_detected")) return refusal;
  const v_facts_loss_detected = decodeFlag(raw["facts_loss_detected"]);
  if (v_facts_loss_detected instanceof Refusal) return refusal;
  return { provider: v_provider, model: v_model, assigned_control: v_assigned_control, assigned_treatment: v_assigned_treatment, exposed_control: v_exposed_control, exposed_treatment: v_exposed_treatment, coverage_control: v_coverage_control, coverage_treatment: v_coverage_treatment, facts_loss_detected: v_facts_loss_detected };
}

export type T_CellReports = readonly T_CellStats[];

export function decodeCellReports(raw: unknown): T_CellReports | Refusal {
  if (!array(raw) || raw.length > 128) return refusal;
  const values = new Array<T_CellStats>();
  for (const item of raw) {
    const value = decodeCellStats(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Subagents = { readonly total_calls: T_Time; readonly error_calls: T_Time };

export function decodeSubagents(raw: unknown): T_Subagents | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["total_calls", "error_calls"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "total_calls")) return refusal;
  const v_total_calls = decodeTime(raw["total_calls"]);
  if (v_total_calls instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "error_calls")) return refusal;
  const v_error_calls = decodeTime(raw["error_calls"]);
  if (v_error_calls instanceof Refusal) return refusal;
  return { total_calls: v_total_calls, error_calls: v_error_calls };
}

export type T_Cohort = { readonly revision: T_Time; readonly observed_control: T_Time; readonly observed_treatment: T_Time; readonly weight_control_bps: T_Time; readonly weight_treatment_bps: T_Time };

export function decodeCohort(raw: unknown): T_Cohort | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["revision", "observed_control", "observed_treatment", "weight_control_bps", "weight_treatment_bps"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "revision")) return refusal;
  const v_revision = decodeTime(raw["revision"]);
  if (v_revision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "observed_control")) return refusal;
  const v_observed_control = decodeTime(raw["observed_control"]);
  if (v_observed_control instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "observed_treatment")) return refusal;
  const v_observed_treatment = decodeTime(raw["observed_treatment"]);
  if (v_observed_treatment instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "weight_control_bps")) return refusal;
  const v_weight_control_bps = decodeTime(raw["weight_control_bps"]);
  if (v_weight_control_bps instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "weight_treatment_bps")) return refusal;
  const v_weight_treatment_bps = decodeTime(raw["weight_treatment_bps"]);
  if (v_weight_treatment_bps instanceof Refusal) return refusal;
  return { revision: v_revision, observed_control: v_observed_control, observed_treatment: v_observed_treatment, weight_control_bps: v_weight_control_bps, weight_treatment_bps: v_weight_treatment_bps };
}

export type T_Cohorts = readonly T_Cohort[];

export function decodeCohorts(raw: unknown): T_Cohorts | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Cohort>();
  for (const item of raw) {
    const value = decodeCohort(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_ExperimentReport = { readonly tag: T_ExperimentTag; readonly experiment_id: T_Label; readonly revision: T_Time; readonly state: T_Label; readonly mode: T_Label; readonly cutoff_ms: T_Time; readonly elapsed_days: T_Rate; readonly safety_fenced: T_Flag; readonly confirmed_safety_breaches: T_Time; readonly facts_loss_detected: T_Flag; readonly telemetry_coverage: T_Rate; readonly arms: T_Stats; readonly cells: T_CellReports; readonly subagent_summary: T_Subagents; readonly cohort_counts: T_Cohorts };

export function decodeExperimentReport(raw: unknown): T_ExperimentReport | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "experiment_id", "revision", "state", "mode", "cutoff_ms", "elapsed_days", "safety_fenced", "confirmed_safety_breaches", "facts_loss_detected", "telemetry_coverage", "arms", "cells", "subagent_summary", "cohort_counts"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeExperimentTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "experiment_id")) return refusal;
  const v_experiment_id = decodeLabel(raw["experiment_id"]);
  if (v_experiment_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "revision")) return refusal;
  const v_revision = decodeTime(raw["revision"]);
  if (v_revision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeLabel(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "mode")) return refusal;
  const v_mode = decodeLabel(raw["mode"]);
  if (v_mode instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cutoff_ms")) return refusal;
  const v_cutoff_ms = decodeTime(raw["cutoff_ms"]);
  if (v_cutoff_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "elapsed_days")) return refusal;
  const v_elapsed_days = decodeRate(raw["elapsed_days"]);
  if (v_elapsed_days instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "safety_fenced")) return refusal;
  const v_safety_fenced = decodeFlag(raw["safety_fenced"]);
  if (v_safety_fenced instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "confirmed_safety_breaches")) return refusal;
  const v_confirmed_safety_breaches = decodeTime(raw["confirmed_safety_breaches"]);
  if (v_confirmed_safety_breaches instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "facts_loss_detected")) return refusal;
  const v_facts_loss_detected = decodeFlag(raw["facts_loss_detected"]);
  if (v_facts_loss_detected instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "telemetry_coverage")) return refusal;
  const v_telemetry_coverage = decodeRate(raw["telemetry_coverage"]);
  if (v_telemetry_coverage instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "arms")) return refusal;
  const v_arms = decodeStats(raw["arms"]);
  if (v_arms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cells")) return refusal;
  const v_cells = decodeCellReports(raw["cells"]);
  if (v_cells instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "subagent_summary")) return refusal;
  const v_subagent_summary = decodeSubagents(raw["subagent_summary"]);
  if (v_subagent_summary instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cohort_counts")) return refusal;
  const v_cohort_counts = decodeCohorts(raw["cohort_counts"]);
  if (v_cohort_counts instanceof Refusal) return refusal;
  return { tag: v_tag, experiment_id: v_experiment_id, revision: v_revision, state: v_state, mode: v_mode, cutoff_ms: v_cutoff_ms, elapsed_days: v_elapsed_days, safety_fenced: v_safety_fenced, confirmed_safety_breaches: v_confirmed_safety_breaches, facts_loss_detected: v_facts_loss_detected, telemetry_coverage: v_telemetry_coverage, arms: v_arms, cells: v_cells, subagent_summary: v_subagent_summary, cohort_counts: v_cohort_counts };
}

export type T_IndexTag = "index";

export function decodeIndexTag(raw: unknown): T_IndexTag | Refusal {
  return raw === "index" ? raw : refusal;
}

export type T_Item = { readonly experiment_id: T_Label; readonly pending_proposals: T_Time; readonly randomized_assigned: T_Time; readonly randomized_exposed: T_Time };

export function decodeItem(raw: unknown): T_Item | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["experiment_id", "pending_proposals", "randomized_assigned", "randomized_exposed"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "experiment_id")) return refusal;
  const v_experiment_id = decodeLabel(raw["experiment_id"]);
  if (v_experiment_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "pending_proposals")) return refusal;
  const v_pending_proposals = decodeTime(raw["pending_proposals"]);
  if (v_pending_proposals instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "randomized_assigned")) return refusal;
  const v_randomized_assigned = decodeTime(raw["randomized_assigned"]);
  if (v_randomized_assigned instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "randomized_exposed")) return refusal;
  const v_randomized_exposed = decodeTime(raw["randomized_exposed"]);
  if (v_randomized_exposed instanceof Refusal) return refusal;
  return { experiment_id: v_experiment_id, pending_proposals: v_pending_proposals, randomized_assigned: v_randomized_assigned, randomized_exposed: v_randomized_exposed };
}

export type T_Items = readonly T_Item[];

export function decodeItems(raw: unknown): T_Items | Refusal {
  if (!array(raw) || raw.length > 200) return refusal;
  const values = new Array<T_Item>();
  for (const item of raw) {
    const value = decodeItem(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_IndexReport = { readonly tag: T_IndexTag; readonly experiments: T_Items; readonly pending_proposals_total: T_Time };

export function decodeIndexReport(raw: unknown): T_IndexReport | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "experiments", "pending_proposals_total"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeIndexTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "experiments")) return refusal;
  const v_experiments = decodeItems(raw["experiments"]);
  if (v_experiments instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "pending_proposals_total")) return refusal;
  const v_pending_proposals_total = decodeTime(raw["pending_proposals_total"]);
  if (v_pending_proposals_total instanceof Refusal) return refusal;
  return { tag: v_tag, experiments: v_experiments, pending_proposals_total: v_pending_proposals_total };
}

export type T_SummaryTag = "summary";

export function decodeSummaryTag(raw: unknown): T_SummaryTag | Refusal {
  return raw === "summary" ? raw : refusal;
}

export type T_Daily = { readonly day: T_Label; readonly totals: T_Totals };

export function decodeDaily(raw: unknown): T_Daily | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["day", "totals"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "day")) return refusal;
  const v_day = decodeLabel(raw["day"]);
  if (v_day instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "totals")) return refusal;
  const v_totals = decodeTotals(raw["totals"]);
  if (v_totals instanceof Refusal) return refusal;
  return { day: v_day, totals: v_totals };
}

export type T_Days = readonly T_Daily[];

export function decodeDays(raw: unknown): T_Days | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Daily>();
  for (const item of raw) {
    const value = decodeDaily(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_LastDay = { readonly summary: T_Totals; readonly byModel: T_Breakdown; readonly byAgentModel: T_Cross; readonly byBillingModel: T_Breakdown; readonly byAgentBillingModel: T_Cross; readonly byModelFamily: T_Breakdown; readonly byAgentModelFamily: T_Cross };

export function decodeLastDay(raw: unknown): T_LastDay | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["summary", "byModel", "byAgentModel", "byBillingModel", "byAgentBillingModel", "byModelFamily", "byAgentModelFamily"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "summary")) return refusal;
  const v_summary = decodeTotals(raw["summary"]);
  if (v_summary instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byModel")) return refusal;
  const v_byModel = decodeBreakdown(raw["byModel"]);
  if (v_byModel instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byAgentModel")) return refusal;
  const v_byAgentModel = decodeCross(raw["byAgentModel"]);
  if (v_byAgentModel instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byBillingModel")) return refusal;
  const v_byBillingModel = decodeBreakdown(raw["byBillingModel"]);
  if (v_byBillingModel instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byAgentBillingModel")) return refusal;
  const v_byAgentBillingModel = decodeCross(raw["byAgentBillingModel"]);
  if (v_byAgentBillingModel instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byModelFamily")) return refusal;
  const v_byModelFamily = decodeBreakdown(raw["byModelFamily"]);
  if (v_byModelFamily instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byAgentModelFamily")) return refusal;
  const v_byAgentModelFamily = decodeCross(raw["byAgentModelFamily"]);
  if (v_byAgentModelFamily instanceof Refusal) return refusal;
  return { summary: v_summary, byModel: v_byModel, byAgentModel: v_byAgentModel, byBillingModel: v_byBillingModel, byAgentBillingModel: v_byAgentBillingModel, byModelFamily: v_byModelFamily, byAgentModelFamily: v_byAgentModelFamily };
}

export type T_SummaryReport = { readonly tag: T_SummaryTag; readonly windowDays: T_Time; readonly availableAgents: T_Labels; readonly daily: T_Days; readonly last24Hours: T_LastDay; readonly source: T_Label; readonly windowField: T_Label; readonly retentionDays: T_Time; readonly summary: T_Totals; readonly coverage: T_Sources; readonly byAgent: T_Breakdown; readonly byAgentModel: T_Cross; readonly byAgentModelFamily: T_Cross; readonly byAgentRequestRole: T_Cross; readonly byMachine: T_Breakdown; readonly byOperation: T_Breakdown; readonly byModel: T_Breakdown; readonly byResolvedModel: T_Breakdown; readonly byBillingModel: T_Breakdown; readonly byModelRevision: T_Breakdown; readonly byModelFamily: T_Breakdown; readonly byRequestRole: T_Breakdown; readonly byProtocol: T_Breakdown; readonly byClientProtocol: T_Breakdown; readonly byUpstreamProtocol: T_Breakdown; readonly byTranslationMode: T_Breakdown; readonly byThinkingMode: T_Breakdown; readonly byReasoningEffort: T_Breakdown; readonly bySessionAttribution: T_Breakdown; readonly byTrafficSource: T_Breakdown; readonly byGatewayBuild: T_Breakdown; readonly bySchemaVersion: T_Breakdown; readonly byAgentOperation: T_Cross; readonly byAgentBillingModel: T_Cross };

export function decodeSummaryReport(raw: unknown): T_SummaryReport | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "windowDays", "availableAgents", "daily", "last24Hours", "source", "windowField", "retentionDays", "summary", "coverage", "byAgent", "byAgentModel", "byAgentModelFamily", "byAgentRequestRole", "byMachine", "byOperation", "byModel", "byResolvedModel", "byBillingModel", "byModelRevision", "byModelFamily", "byRequestRole", "byProtocol", "byClientProtocol", "byUpstreamProtocol", "byTranslationMode", "byThinkingMode", "byReasoningEffort", "bySessionAttribution", "byTrafficSource", "byGatewayBuild", "bySchemaVersion", "byAgentOperation", "byAgentBillingModel"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeSummaryTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "windowDays")) return refusal;
  const v_windowDays = decodeTime(raw["windowDays"]);
  if (v_windowDays instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "availableAgents")) return refusal;
  const v_availableAgents = decodeLabels(raw["availableAgents"]);
  if (v_availableAgents instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "daily")) return refusal;
  const v_daily = decodeDays(raw["daily"]);
  if (v_daily instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "last24Hours")) return refusal;
  const v_last24Hours = decodeLastDay(raw["last24Hours"]);
  if (v_last24Hours instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "source")) return refusal;
  const v_source = decodeLabel(raw["source"]);
  if (v_source instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "windowField")) return refusal;
  const v_windowField = decodeLabel(raw["windowField"]);
  if (v_windowField instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "retentionDays")) return refusal;
  const v_retentionDays = decodeTime(raw["retentionDays"]);
  if (v_retentionDays instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "summary")) return refusal;
  const v_summary = decodeTotals(raw["summary"]);
  if (v_summary instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "coverage")) return refusal;
  const v_coverage = decodeSources(raw["coverage"]);
  if (v_coverage instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byAgent")) return refusal;
  const v_byAgent = decodeBreakdown(raw["byAgent"]);
  if (v_byAgent instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byAgentModel")) return refusal;
  const v_byAgentModel = decodeCross(raw["byAgentModel"]);
  if (v_byAgentModel instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byAgentModelFamily")) return refusal;
  const v_byAgentModelFamily = decodeCross(raw["byAgentModelFamily"]);
  if (v_byAgentModelFamily instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byAgentRequestRole")) return refusal;
  const v_byAgentRequestRole = decodeCross(raw["byAgentRequestRole"]);
  if (v_byAgentRequestRole instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byMachine")) return refusal;
  const v_byMachine = decodeBreakdown(raw["byMachine"]);
  if (v_byMachine instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byOperation")) return refusal;
  const v_byOperation = decodeBreakdown(raw["byOperation"]);
  if (v_byOperation instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byModel")) return refusal;
  const v_byModel = decodeBreakdown(raw["byModel"]);
  if (v_byModel instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byResolvedModel")) return refusal;
  const v_byResolvedModel = decodeBreakdown(raw["byResolvedModel"]);
  if (v_byResolvedModel instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byBillingModel")) return refusal;
  const v_byBillingModel = decodeBreakdown(raw["byBillingModel"]);
  if (v_byBillingModel instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byModelRevision")) return refusal;
  const v_byModelRevision = decodeBreakdown(raw["byModelRevision"]);
  if (v_byModelRevision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byModelFamily")) return refusal;
  const v_byModelFamily = decodeBreakdown(raw["byModelFamily"]);
  if (v_byModelFamily instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byRequestRole")) return refusal;
  const v_byRequestRole = decodeBreakdown(raw["byRequestRole"]);
  if (v_byRequestRole instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byProtocol")) return refusal;
  const v_byProtocol = decodeBreakdown(raw["byProtocol"]);
  if (v_byProtocol instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byClientProtocol")) return refusal;
  const v_byClientProtocol = decodeBreakdown(raw["byClientProtocol"]);
  if (v_byClientProtocol instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byUpstreamProtocol")) return refusal;
  const v_byUpstreamProtocol = decodeBreakdown(raw["byUpstreamProtocol"]);
  if (v_byUpstreamProtocol instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byTranslationMode")) return refusal;
  const v_byTranslationMode = decodeBreakdown(raw["byTranslationMode"]);
  if (v_byTranslationMode instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byThinkingMode")) return refusal;
  const v_byThinkingMode = decodeBreakdown(raw["byThinkingMode"]);
  if (v_byThinkingMode instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byReasoningEffort")) return refusal;
  const v_byReasoningEffort = decodeBreakdown(raw["byReasoningEffort"]);
  if (v_byReasoningEffort instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "bySessionAttribution")) return refusal;
  const v_bySessionAttribution = decodeBreakdown(raw["bySessionAttribution"]);
  if (v_bySessionAttribution instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byTrafficSource")) return refusal;
  const v_byTrafficSource = decodeBreakdown(raw["byTrafficSource"]);
  if (v_byTrafficSource instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byGatewayBuild")) return refusal;
  const v_byGatewayBuild = decodeBreakdown(raw["byGatewayBuild"]);
  if (v_byGatewayBuild instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "bySchemaVersion")) return refusal;
  const v_bySchemaVersion = decodeBreakdown(raw["bySchemaVersion"]);
  if (v_bySchemaVersion instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byAgentOperation")) return refusal;
  const v_byAgentOperation = decodeCross(raw["byAgentOperation"]);
  if (v_byAgentOperation instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "byAgentBillingModel")) return refusal;
  const v_byAgentBillingModel = decodeCross(raw["byAgentBillingModel"]);
  if (v_byAgentBillingModel instanceof Refusal) return refusal;
  return { tag: v_tag, windowDays: v_windowDays, availableAgents: v_availableAgents, daily: v_daily, last24Hours: v_last24Hours, source: v_source, windowField: v_windowField, retentionDays: v_retentionDays, summary: v_summary, coverage: v_coverage, byAgent: v_byAgent, byAgentModel: v_byAgentModel, byAgentModelFamily: v_byAgentModelFamily, byAgentRequestRole: v_byAgentRequestRole, byMachine: v_byMachine, byOperation: v_byOperation, byModel: v_byModel, byResolvedModel: v_byResolvedModel, byBillingModel: v_byBillingModel, byModelRevision: v_byModelRevision, byModelFamily: v_byModelFamily, byRequestRole: v_byRequestRole, byProtocol: v_byProtocol, byClientProtocol: v_byClientProtocol, byUpstreamProtocol: v_byUpstreamProtocol, byTranslationMode: v_byTranslationMode, byThinkingMode: v_byThinkingMode, byReasoningEffort: v_byReasoningEffort, bySessionAttribution: v_bySessionAttribution, byTrafficSource: v_byTrafficSource, byGatewayBuild: v_byGatewayBuild, bySchemaVersion: v_bySchemaVersion, byAgentOperation: v_byAgentOperation, byAgentBillingModel: v_byAgentBillingModel };
}

export type T_SessionTag = "session_cache";

export function decodeSessionTag(raw: unknown): T_SessionTag | Refusal {
  return raw === "session_cache" ? raw : refusal;
}

export type T_RecentTurn = { readonly turn_end_seq: T_Time; readonly occurred_at_ms: T_Time; readonly model: T_Name; readonly stop_reason: T_Label; readonly prompt_origin: T_Label; readonly idle_gap_ms: T_Count; readonly renewed: T_Flag; readonly compacted: T_Flag; readonly usage_observed: T_Flag; readonly inclusive_input_tokens: T_Count; readonly cached_read_tokens: T_Count; readonly cache_write_tokens: T_Count; readonly other_uncached_input_tokens: T_Count; readonly output_tokens: T_Count; readonly reasoning_tokens: T_Count; readonly accounting_source: T_Label; readonly resume_cause?: T_Label; readonly break_segment?: T_Label; readonly uncached_input_tokens: T_Count; readonly cached_input_share: T_Ratio };

export function decodeRecentTurn(raw: unknown): T_RecentTurn | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["turn_end_seq", "occurred_at_ms", "model", "stop_reason", "prompt_origin", "idle_gap_ms", "renewed", "compacted", "usage_observed", "inclusive_input_tokens", "cached_read_tokens", "cache_write_tokens", "other_uncached_input_tokens", "output_tokens", "reasoning_tokens", "accounting_source", "resume_cause", "break_segment", "uncached_input_tokens", "cached_input_share"];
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
  if (!Object.hasOwn(raw, "uncached_input_tokens")) return refusal;
  const v_uncached_input_tokens = decodeCount(raw["uncached_input_tokens"]);
  if (v_uncached_input_tokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cached_input_share")) return refusal;
  const v_cached_input_share = decodeRatio(raw["cached_input_share"]);
  if (v_cached_input_share instanceof Refusal) return refusal;
  return { turn_end_seq: v_turn_end_seq, occurred_at_ms: v_occurred_at_ms, model: v_model, stop_reason: v_stop_reason, prompt_origin: v_prompt_origin, idle_gap_ms: v_idle_gap_ms, renewed: v_renewed, compacted: v_compacted, usage_observed: v_usage_observed, inclusive_input_tokens: v_inclusive_input_tokens, cached_read_tokens: v_cached_read_tokens, cache_write_tokens: v_cache_write_tokens, other_uncached_input_tokens: v_other_uncached_input_tokens, output_tokens: v_output_tokens, reasoning_tokens: v_reasoning_tokens, accounting_source: v_accounting_source, ...(v_resume_cause === undefined ? {} : { resume_cause: v_resume_cause }), ...(v_break_segment === undefined ? {} : { break_segment: v_break_segment }), uncached_input_tokens: v_uncached_input_tokens, cached_input_share: v_cached_input_share };
}

export type T_Recent = readonly T_RecentTurn[];

export function decodeRecent(raw: unknown): T_Recent | Refusal {
  if (!array(raw) || raw.length > 100) return refusal;
  const values = new Array<T_RecentTurn>();
  for (const item of raw) {
    const value = decodeRecentTurn(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_SessionReport = { readonly tag: T_SessionTag; readonly provider: T_Label; readonly provider_account_id: T_Label; readonly session_id: T_Label; readonly totals: T_CacheTotals; readonly by_model: T_Models; readonly recent_turns: T_Recent; readonly break_segments?: T_Counts; readonly resume_causes?: T_Counts; readonly coverage: T_Coverage };

export function decodeSessionReport(raw: unknown): T_SessionReport | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "provider", "provider_account_id", "session_id", "totals", "by_model", "recent_turns", "break_segments", "resume_causes", "coverage"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeSessionTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "provider")) return refusal;
  const v_provider = decodeLabel(raw["provider"]);
  if (v_provider instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "provider_account_id")) return refusal;
  const v_provider_account_id = decodeLabel(raw["provider_account_id"]);
  if (v_provider_account_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "session_id")) return refusal;
  const v_session_id = decodeLabel(raw["session_id"]);
  if (v_session_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "totals")) return refusal;
  const v_totals = decodeCacheTotals(raw["totals"]);
  if (v_totals instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "by_model")) return refusal;
  const v_by_model = decodeModels(raw["by_model"]);
  if (v_by_model instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "recent_turns")) return refusal;
  const v_recent_turns = decodeRecent(raw["recent_turns"]);
  if (v_recent_turns instanceof Refusal) return refusal;
  const v_break_segments = Object.hasOwn(raw, "break_segments") ? decodeCounts(raw["break_segments"]) : undefined;
  if (v_break_segments instanceof Refusal) return refusal;
  const v_resume_causes = Object.hasOwn(raw, "resume_causes") ? decodeCounts(raw["resume_causes"]) : undefined;
  if (v_resume_causes instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "coverage")) return refusal;
  const v_coverage = decodeCoverage(raw["coverage"]);
  if (v_coverage instanceof Refusal) return refusal;
  return { tag: v_tag, provider: v_provider, provider_account_id: v_provider_account_id, session_id: v_session_id, totals: v_totals, by_model: v_by_model, recent_turns: v_recent_turns, ...(v_break_segments === undefined ? {} : { break_segments: v_break_segments }), ...(v_resume_causes === undefined ? {} : { resume_causes: v_resume_causes }), coverage: v_coverage };
}

export type T_SpendTag = "spend";

export function decodeSpendTag(raw: unknown): T_SpendTag | Refusal {
  return raw === "spend" ? raw : refusal;
}
