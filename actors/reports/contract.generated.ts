// Generated from contract.tsp. Do not edit.
export * from "./contract.part2.generated.ts";
import { Refusal, refusal, record, type T_Label, decodeLabel, type T_Count, decodeCount, type T_Time, decodeTime, array, type T_SpendTag, decodeSpendTag, type T_Flag, decodeFlag, type T_ExperimentReport, decodeExperimentReport, type T_IndexReport, decodeIndexReport, type T_SummaryReport, decodeSummaryReport, type T_ActivityReport, decodeActivityReport, type T_SessionReport, decodeSessionReport, type T_AccountReport, decodeAccountReport, type T_Role, decodeRole, type T_Name, decodeName, type T_ExperimentTag, decodeExperimentTag, type T_IndexTag, decodeIndexTag, type T_Labels, decodeLabels, type T_SummaryTag, decodeSummaryTag, type T_Producers, decodeProducers, type T_Records, decodeRecords, type T_SessionTag, decodeSessionTag, type T_CacheRows, decodeCacheRows, type T_Activity, decodeActivity, type T_AccountCache, decodeAccountCache } from "./contract.part2.generated.ts";


export type T_Provenance = "estimated" | "reported" | "unknown";

export function decodeProvenance(raw: unknown): T_Provenance | Refusal {
  return raw === "estimated" || raw === "reported" || raw === "unknown" ? raw : refusal;
}

export type T_SpendEntry = { readonly account_id: T_Label; readonly entitlement_id?: T_Label; readonly provider_key?: T_Label; readonly model_id?: T_Label; readonly agent_id?: T_Label; readonly downstream_host?: T_Label; readonly cost_provenance: T_Provenance; readonly billing_mode: T_Label; readonly charge_kind: T_Label; readonly receipt_id: T_Label; readonly contribution_key: T_Label; readonly cost_usd_micros: T_Count; readonly entry_count: T_Time; readonly recorded_at_ms: T_Time; readonly account_label?: T_Label; readonly provider_label?: T_Label; readonly model_label?: T_Label; readonly agent_label?: T_Label };

export function decodeSpendEntry(raw: unknown): T_SpendEntry | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["account_id", "entitlement_id", "provider_key", "model_id", "agent_id", "downstream_host", "cost_provenance", "billing_mode", "charge_kind", "receipt_id", "contribution_key", "cost_usd_micros", "entry_count", "recorded_at_ms", "account_label", "provider_label", "model_label", "agent_label"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "account_id")) return refusal;
  const v_account_id = decodeLabel(raw["account_id"]);
  if (v_account_id instanceof Refusal) return refusal;
  const v_entitlement_id = Object.hasOwn(raw, "entitlement_id") ? decodeLabel(raw["entitlement_id"]) : undefined;
  if (v_entitlement_id instanceof Refusal) return refusal;
  const v_provider_key = Object.hasOwn(raw, "provider_key") ? decodeLabel(raw["provider_key"]) : undefined;
  if (v_provider_key instanceof Refusal) return refusal;
  const v_model_id = Object.hasOwn(raw, "model_id") ? decodeLabel(raw["model_id"]) : undefined;
  if (v_model_id instanceof Refusal) return refusal;
  const v_agent_id = Object.hasOwn(raw, "agent_id") ? decodeLabel(raw["agent_id"]) : undefined;
  if (v_agent_id instanceof Refusal) return refusal;
  const v_downstream_host = Object.hasOwn(raw, "downstream_host") ? decodeLabel(raw["downstream_host"]) : undefined;
  if (v_downstream_host instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cost_provenance")) return refusal;
  const v_cost_provenance = decodeProvenance(raw["cost_provenance"]);
  if (v_cost_provenance instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "billing_mode")) return refusal;
  const v_billing_mode = decodeLabel(raw["billing_mode"]);
  if (v_billing_mode instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "charge_kind")) return refusal;
  const v_charge_kind = decodeLabel(raw["charge_kind"]);
  if (v_charge_kind instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "receipt_id")) return refusal;
  const v_receipt_id = decodeLabel(raw["receipt_id"]);
  if (v_receipt_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "contribution_key")) return refusal;
  const v_contribution_key = decodeLabel(raw["contribution_key"]);
  if (v_contribution_key instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cost_usd_micros")) return refusal;
  const v_cost_usd_micros = decodeCount(raw["cost_usd_micros"]);
  if (v_cost_usd_micros instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "entry_count")) return refusal;
  const v_entry_count = decodeTime(raw["entry_count"]);
  if (v_entry_count instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "recorded_at_ms")) return refusal;
  const v_recorded_at_ms = decodeTime(raw["recorded_at_ms"]);
  if (v_recorded_at_ms instanceof Refusal) return refusal;
  const v_account_label = Object.hasOwn(raw, "account_label") ? decodeLabel(raw["account_label"]) : undefined;
  if (v_account_label instanceof Refusal) return refusal;
  const v_provider_label = Object.hasOwn(raw, "provider_label") ? decodeLabel(raw["provider_label"]) : undefined;
  if (v_provider_label instanceof Refusal) return refusal;
  const v_model_label = Object.hasOwn(raw, "model_label") ? decodeLabel(raw["model_label"]) : undefined;
  if (v_model_label instanceof Refusal) return refusal;
  const v_agent_label = Object.hasOwn(raw, "agent_label") ? decodeLabel(raw["agent_label"]) : undefined;
  if (v_agent_label instanceof Refusal) return refusal;
  return { account_id: v_account_id, ...(v_entitlement_id === undefined ? {} : { entitlement_id: v_entitlement_id }), ...(v_provider_key === undefined ? {} : { provider_key: v_provider_key }), ...(v_model_id === undefined ? {} : { model_id: v_model_id }), ...(v_agent_id === undefined ? {} : { agent_id: v_agent_id }), ...(v_downstream_host === undefined ? {} : { downstream_host: v_downstream_host }), cost_provenance: v_cost_provenance, billing_mode: v_billing_mode, charge_kind: v_charge_kind, receipt_id: v_receipt_id, contribution_key: v_contribution_key, cost_usd_micros: v_cost_usd_micros, entry_count: v_entry_count, recorded_at_ms: v_recorded_at_ms, ...(v_account_label === undefined ? {} : { account_label: v_account_label }), ...(v_provider_label === undefined ? {} : { provider_label: v_provider_label }), ...(v_model_label === undefined ? {} : { model_label: v_model_label }), ...(v_agent_label === undefined ? {} : { agent_label: v_agent_label }) };
}

export type T_Costs = readonly T_SpendEntry[];

export function decodeCosts(raw: unknown): T_Costs | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_SpendEntry>();
  for (const item of raw) {
    const value = decodeSpendEntry(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_SpendReport = { readonly tag: T_SpendTag; readonly spend_entries: T_Costs; readonly total_rows: T_Time; readonly truncated: T_Flag; readonly earliest_recorded_at_ms?: T_Time; readonly latest_recorded_at_ms?: T_Time };

export function decodeSpendReport(raw: unknown): T_SpendReport | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "spend_entries", "total_rows", "truncated", "earliest_recorded_at_ms", "latest_recorded_at_ms"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeSpendTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "spend_entries")) return refusal;
  const v_spend_entries = decodeCosts(raw["spend_entries"]);
  if (v_spend_entries instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "total_rows")) return refusal;
  const v_total_rows = decodeTime(raw["total_rows"]);
  if (v_total_rows instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "truncated")) return refusal;
  const v_truncated = decodeFlag(raw["truncated"]);
  if (v_truncated instanceof Refusal) return refusal;
  const v_earliest_recorded_at_ms = Object.hasOwn(raw, "earliest_recorded_at_ms") ? decodeTime(raw["earliest_recorded_at_ms"]) : undefined;
  if (v_earliest_recorded_at_ms instanceof Refusal) return refusal;
  const v_latest_recorded_at_ms = Object.hasOwn(raw, "latest_recorded_at_ms") ? decodeTime(raw["latest_recorded_at_ms"]) : undefined;
  if (v_latest_recorded_at_ms instanceof Refusal) return refusal;
  return { tag: v_tag, spend_entries: v_spend_entries, total_rows: v_total_rows, truncated: v_truncated, ...(v_earliest_recorded_at_ms === undefined ? {} : { earliest_recorded_at_ms: v_earliest_recorded_at_ms }), ...(v_latest_recorded_at_ms === undefined ? {} : { latest_recorded_at_ms: v_latest_recorded_at_ms }) };
}

export type T_Answer = T_ExperimentReport | T_IndexReport | T_SummaryReport | T_ActivityReport | T_SessionReport | T_AccountReport | T_SpendReport;

export function decodeAnswer(raw: unknown): T_Answer | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "experiment": return decodeExperimentReport(raw);
    case "index": return decodeIndexReport(raw);
    case "summary": return decodeSummaryReport(raw);
    case "activity": return decodeActivityReport(raw);
    case "session_cache": return decodeSessionReport(raw);
    case "account_cache": return decodeAccountReport(raw);
    case "spend": return decodeSpendReport(raw);
    default: return refusal;
  }
}

export type T_Arm = { readonly id: T_Label; readonly role: T_Role; readonly weight_bps: T_Time };

export function decodeArm(raw: unknown): T_Arm | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "role", "weight_bps"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "role")) return refusal;
  const v_role = decodeRole(raw["role"]);
  if (v_role instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "weight_bps")) return refusal;
  const v_weight_bps = decodeTime(raw["weight_bps"]);
  if (v_weight_bps instanceof Refusal) return refusal;
  return { id: v_id, role: v_role, weight_bps: v_weight_bps };
}

export type T_Arms = readonly T_Arm[];

export function decodeArms(raw: unknown): T_Arms | Refusal {
  if (!array(raw) || raw.length > 128) return refusal;
  const values = new Array<T_Arm>();
  for (const item of raw) {
    const value = decodeArm(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Exposure = "exposed" | "assigned_pending" | "assigned_unexposed" | "fenced";

export function decodeExposure(raw: unknown): T_Exposure | Refusal {
  return raw === "exposed" || raw === "assigned_pending" || raw === "assigned_unexposed" || raw === "fenced" ? raw : refusal;
}

export type T_Durations = readonly T_Time[];

export function decodeDurations(raw: unknown): T_Durations | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Time>();
  for (const item of raw) {
    const value = decodeTime(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Calls = { readonly total_calls: T_Time; readonly error_calls: T_Time; readonly repeat_help_calls: T_Time; readonly help_calls: T_Time; readonly calls_result_calls: T_Time; readonly paginated_calls: T_Time; readonly durations_ms: T_Durations; readonly observed_model: T_Name };

export function decodeCalls(raw: unknown): T_Calls | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["total_calls", "error_calls", "repeat_help_calls", "help_calls", "calls_result_calls", "paginated_calls", "durations_ms", "observed_model"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "total_calls")) return refusal;
  const v_total_calls = decodeTime(raw["total_calls"]);
  if (v_total_calls instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "error_calls")) return refusal;
  const v_error_calls = decodeTime(raw["error_calls"]);
  if (v_error_calls instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "repeat_help_calls")) return refusal;
  const v_repeat_help_calls = decodeTime(raw["repeat_help_calls"]);
  if (v_repeat_help_calls instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "help_calls")) return refusal;
  const v_help_calls = decodeTime(raw["help_calls"]);
  if (v_help_calls instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "calls_result_calls")) return refusal;
  const v_calls_result_calls = decodeTime(raw["calls_result_calls"]);
  if (v_calls_result_calls instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "paginated_calls")) return refusal;
  const v_paginated_calls = decodeTime(raw["paginated_calls"]);
  if (v_paginated_calls instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "durations_ms")) return refusal;
  const v_durations_ms = decodeDurations(raw["durations_ms"]);
  if (v_durations_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "observed_model")) return refusal;
  const v_observed_model = decodeName(raw["observed_model"]);
  if (v_observed_model instanceof Refusal) return refusal;
  return { total_calls: v_total_calls, error_calls: v_error_calls, repeat_help_calls: v_repeat_help_calls, help_calls: v_help_calls, calls_result_calls: v_calls_result_calls, paginated_calls: v_paginated_calls, durations_ms: v_durations_ms, observed_model: v_observed_model };
}

export type T_Turns = { readonly usage_observed_turns: T_Time; readonly total_tokens: T_Time; readonly observed_model: T_Name };

export function decodeTurns(raw: unknown): T_Turns | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["usage_observed_turns", "total_tokens", "observed_model"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "usage_observed_turns")) return refusal;
  const v_usage_observed_turns = decodeTime(raw["usage_observed_turns"]);
  if (v_usage_observed_turns instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "total_tokens")) return refusal;
  const v_total_tokens = decodeTime(raw["total_tokens"]);
  if (v_total_tokens instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "observed_model")) return refusal;
  const v_observed_model = decodeName(raw["observed_model"]);
  if (v_observed_model instanceof Refusal) return refusal;
  return { usage_observed_turns: v_usage_observed_turns, total_tokens: v_total_tokens, observed_model: v_observed_model };
}

export type T_Assignment = { readonly randomized: T_Flag; readonly arm_id: T_Name; readonly exposure_state: T_Exposure; readonly experiment_revision: T_Time; readonly assignment_prob_bps: T_Count; readonly provider: T_Name; readonly calls?: T_Calls; readonly turns?: T_Turns };

export function decodeAssignment(raw: unknown): T_Assignment | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["randomized", "arm_id", "exposure_state", "experiment_revision", "assignment_prob_bps", "provider", "calls", "turns"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "randomized")) return refusal;
  const v_randomized = decodeFlag(raw["randomized"]);
  if (v_randomized instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "arm_id")) return refusal;
  const v_arm_id = decodeName(raw["arm_id"]);
  if (v_arm_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "exposure_state")) return refusal;
  const v_exposure_state = decodeExposure(raw["exposure_state"]);
  if (v_exposure_state instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "experiment_revision")) return refusal;
  const v_experiment_revision = decodeTime(raw["experiment_revision"]);
  if (v_experiment_revision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "assignment_prob_bps")) return refusal;
  const v_assignment_prob_bps = decodeCount(raw["assignment_prob_bps"]);
  if (v_assignment_prob_bps instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "provider")) return refusal;
  const v_provider = decodeName(raw["provider"]);
  if (v_provider instanceof Refusal) return refusal;
  const v_calls = Object.hasOwn(raw, "calls") ? decodeCalls(raw["calls"]) : undefined;
  if (v_calls instanceof Refusal) return refusal;
  const v_turns = Object.hasOwn(raw, "turns") ? decodeTurns(raw["turns"]) : undefined;
  if (v_turns instanceof Refusal) return refusal;
  return { randomized: v_randomized, arm_id: v_arm_id, exposure_state: v_exposure_state, experiment_revision: v_experiment_revision, assignment_prob_bps: v_assignment_prob_bps, provider: v_provider, ...(v_calls === undefined ? {} : { calls: v_calls }), ...(v_turns === undefined ? {} : { turns: v_turns }) };
}

export type T_Assignments = readonly T_Assignment[];

export function decodeAssignments(raw: unknown): T_Assignments | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Assignment>();
  for (const item of raw) {
    const value = decodeAssignment(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_SpendBucket = { readonly account_id: T_Label; readonly entitlement_id?: T_Label; readonly provider_key?: T_Label; readonly model_id?: T_Label; readonly agent_id?: T_Label; readonly downstream_host?: T_Label; readonly cost_provenance: T_Provenance; readonly billing_mode: T_Label; readonly charge_kind: T_Label; readonly total_cost_usd_micros: T_Count; readonly row_count: T_Time; readonly latest_recorded_at_ms: T_Time };

export function decodeSpendBucket(raw: unknown): T_SpendBucket | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["account_id", "entitlement_id", "provider_key", "model_id", "agent_id", "downstream_host", "cost_provenance", "billing_mode", "charge_kind", "total_cost_usd_micros", "row_count", "latest_recorded_at_ms"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "account_id")) return refusal;
  const v_account_id = decodeLabel(raw["account_id"]);
  if (v_account_id instanceof Refusal) return refusal;
  const v_entitlement_id = Object.hasOwn(raw, "entitlement_id") ? decodeLabel(raw["entitlement_id"]) : undefined;
  if (v_entitlement_id instanceof Refusal) return refusal;
  const v_provider_key = Object.hasOwn(raw, "provider_key") ? decodeLabel(raw["provider_key"]) : undefined;
  if (v_provider_key instanceof Refusal) return refusal;
  const v_model_id = Object.hasOwn(raw, "model_id") ? decodeLabel(raw["model_id"]) : undefined;
  if (v_model_id instanceof Refusal) return refusal;
  const v_agent_id = Object.hasOwn(raw, "agent_id") ? decodeLabel(raw["agent_id"]) : undefined;
  if (v_agent_id instanceof Refusal) return refusal;
  const v_downstream_host = Object.hasOwn(raw, "downstream_host") ? decodeLabel(raw["downstream_host"]) : undefined;
  if (v_downstream_host instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cost_provenance")) return refusal;
  const v_cost_provenance = decodeProvenance(raw["cost_provenance"]);
  if (v_cost_provenance instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "billing_mode")) return refusal;
  const v_billing_mode = decodeLabel(raw["billing_mode"]);
  if (v_billing_mode instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "charge_kind")) return refusal;
  const v_charge_kind = decodeLabel(raw["charge_kind"]);
  if (v_charge_kind instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "total_cost_usd_micros")) return refusal;
  const v_total_cost_usd_micros = decodeCount(raw["total_cost_usd_micros"]);
  if (v_total_cost_usd_micros instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "row_count")) return refusal;
  const v_row_count = decodeTime(raw["row_count"]);
  if (v_row_count instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "latest_recorded_at_ms")) return refusal;
  const v_latest_recorded_at_ms = decodeTime(raw["latest_recorded_at_ms"]);
  if (v_latest_recorded_at_ms instanceof Refusal) return refusal;
  return { account_id: v_account_id, ...(v_entitlement_id === undefined ? {} : { entitlement_id: v_entitlement_id }), ...(v_provider_key === undefined ? {} : { provider_key: v_provider_key }), ...(v_model_id === undefined ? {} : { model_id: v_model_id }), ...(v_agent_id === undefined ? {} : { agent_id: v_agent_id }), ...(v_downstream_host === undefined ? {} : { downstream_host: v_downstream_host }), cost_provenance: v_cost_provenance, billing_mode: v_billing_mode, charge_kind: v_charge_kind, total_cost_usd_micros: v_total_cost_usd_micros, row_count: v_row_count, latest_recorded_at_ms: v_latest_recorded_at_ms };
}

export type T_Buckets = readonly T_SpendBucket[];

export function decodeBuckets(raw: unknown): T_Buckets | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_SpendBucket>();
  for (const item of raw) {
    const value = decodeSpendBucket(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Cell = { readonly provider: T_Label; readonly model: T_Label };

export function decodeCell(raw: unknown): T_Cell | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["provider", "model"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "provider")) return refusal;
  const v_provider = decodeLabel(raw["provider"]);
  if (v_provider instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "model")) return refusal;
  const v_model = decodeLabel(raw["model"]);
  if (v_model instanceof Refusal) return refusal;
  return { provider: v_provider, model: v_model };
}

export type T_Cells = readonly T_Cell[];

export function decodeCells(raw: unknown): T_Cells | Refusal {
  if (!array(raw) || raw.length > 128) return refusal;
  const values = new Array<T_Cell>();
  for (const item of raw) {
    const value = decodeCell(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Experiment = { readonly tag: T_ExperimentTag; readonly experiment_id: T_Label; readonly revision: T_Time; readonly state: T_Label; readonly mode: T_Label; readonly started_at_ms: T_Count; readonly cutoff_ms: T_Time; readonly provider_filter: T_Name; readonly facts_loss_detected: T_Flag; readonly safety_fenced: T_Flag; readonly confirmed_safety_breaches: T_Time; readonly subagent_calls: T_Time; readonly subagent_errors: T_Time; readonly arms: T_Arms; readonly primary_treatment: T_Label; readonly assignments: T_Assignments; readonly planned_cells: T_Cells };

export function decodeExperiment(raw: unknown): T_Experiment | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "experiment_id", "revision", "state", "mode", "started_at_ms", "cutoff_ms", "provider_filter", "facts_loss_detected", "safety_fenced", "confirmed_safety_breaches", "subagent_calls", "subagent_errors", "arms", "primary_treatment", "assignments", "planned_cells"];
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
  if (!Object.hasOwn(raw, "started_at_ms")) return refusal;
  const v_started_at_ms = decodeCount(raw["started_at_ms"]);
  if (v_started_at_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cutoff_ms")) return refusal;
  const v_cutoff_ms = decodeTime(raw["cutoff_ms"]);
  if (v_cutoff_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "provider_filter")) return refusal;
  const v_provider_filter = decodeName(raw["provider_filter"]);
  if (v_provider_filter instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "facts_loss_detected")) return refusal;
  const v_facts_loss_detected = decodeFlag(raw["facts_loss_detected"]);
  if (v_facts_loss_detected instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "safety_fenced")) return refusal;
  const v_safety_fenced = decodeFlag(raw["safety_fenced"]);
  if (v_safety_fenced instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "confirmed_safety_breaches")) return refusal;
  const v_confirmed_safety_breaches = decodeTime(raw["confirmed_safety_breaches"]);
  if (v_confirmed_safety_breaches instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "subagent_calls")) return refusal;
  const v_subagent_calls = decodeTime(raw["subagent_calls"]);
  if (v_subagent_calls instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "subagent_errors")) return refusal;
  const v_subagent_errors = decodeTime(raw["subagent_errors"]);
  if (v_subagent_errors instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "arms")) return refusal;
  const v_arms = decodeArms(raw["arms"]);
  if (v_arms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "primary_treatment")) return refusal;
  const v_primary_treatment = decodeLabel(raw["primary_treatment"]);
  if (v_primary_treatment instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "assignments")) return refusal;
  const v_assignments = decodeAssignments(raw["assignments"]);
  if (v_assignments instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "planned_cells")) return refusal;
  const v_planned_cells = decodeCells(raw["planned_cells"]);
  if (v_planned_cells instanceof Refusal) return refusal;
  return { tag: v_tag, experiment_id: v_experiment_id, revision: v_revision, state: v_state, mode: v_mode, started_at_ms: v_started_at_ms, cutoff_ms: v_cutoff_ms, provider_filter: v_provider_filter, facts_loss_detected: v_facts_loss_detected, safety_fenced: v_safety_fenced, confirmed_safety_breaches: v_confirmed_safety_breaches, subagent_calls: v_subagent_calls, subagent_errors: v_subagent_errors, arms: v_arms, primary_treatment: v_primary_treatment, assignments: v_assignments, planned_cells: v_planned_cells };
}

export type T_Sample = { readonly randomized: T_Flag; readonly exposure_state: T_Exposure };

export function decodeSample(raw: unknown): T_Sample | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["randomized", "exposure_state"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "randomized")) return refusal;
  const v_randomized = decodeFlag(raw["randomized"]);
  if (v_randomized instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "exposure_state")) return refusal;
  const v_exposure_state = decodeExposure(raw["exposure_state"]);
  if (v_exposure_state instanceof Refusal) return refusal;
  return { randomized: v_randomized, exposure_state: v_exposure_state };
}

export type T_Samples = readonly T_Sample[];

export function decodeSamples(raw: unknown): T_Samples | Refusal {
  if (!array(raw) || raw.length > 200) return refusal;
  const values = new Array<T_Sample>();
  for (const item of raw) {
    const value = decodeSample(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Entry = { readonly experiment_id: T_Label; readonly assignments: T_Samples };

export function decodeEntry(raw: unknown): T_Entry | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["experiment_id", "assignments"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "experiment_id")) return refusal;
  const v_experiment_id = decodeLabel(raw["experiment_id"]);
  if (v_experiment_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "assignments")) return refusal;
  const v_assignments = decodeSamples(raw["assignments"]);
  if (v_assignments instanceof Refusal) return refusal;
  return { experiment_id: v_experiment_id, assignments: v_assignments };
}

export type T_Entries = readonly T_Entry[];

export function decodeEntries(raw: unknown): T_Entries | Refusal {
  if (!array(raw) || raw.length > 200) return refusal;
  const values = new Array<T_Entry>();
  for (const item of raw) {
    const value = decodeEntry(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Index = { readonly tag: T_IndexTag; readonly page: T_Entries; readonly pending_experiment_ids: T_Labels };

export function decodeIndex(raw: unknown): T_Index | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "page", "pending_experiment_ids"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeIndexTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "page")) return refusal;
  const v_page = decodeEntries(raw["page"]);
  if (v_page instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "pending_experiment_ids")) return refusal;
  const v_pending_experiment_ids = decodeLabels(raw["pending_experiment_ids"]);
  if (v_pending_experiment_ids instanceof Refusal) return refusal;
  return { tag: v_tag, page: v_page, pending_experiment_ids: v_pending_experiment_ids };
}

export type T_Summary = { readonly tag: T_SummaryTag; readonly source: T_Label; readonly windowDays: T_Time; readonly retentionDays: T_Time; readonly availableAgents: T_Labels; readonly producers: T_Producers; readonly records: T_Records };

export function decodeSummary(raw: unknown): T_Summary | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "source", "windowDays", "retentionDays", "availableAgents", "producers", "records"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeSummaryTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "source")) return refusal;
  const v_source = decodeLabel(raw["source"]);
  if (v_source instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "windowDays")) return refusal;
  const v_windowDays = decodeTime(raw["windowDays"]);
  if (v_windowDays instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "retentionDays")) return refusal;
  const v_retentionDays = decodeTime(raw["retentionDays"]);
  if (v_retentionDays instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "availableAgents")) return refusal;
  const v_availableAgents = decodeLabels(raw["availableAgents"]);
  if (v_availableAgents instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "producers")) return refusal;
  const v_producers = decodeProducers(raw["producers"]);
  if (v_producers instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "records")) return refusal;
  const v_records = decodeRecords(raw["records"]);
  if (v_records instanceof Refusal) return refusal;
  return { tag: v_tag, source: v_source, windowDays: v_windowDays, retentionDays: v_retentionDays, availableAgents: v_availableAgents, producers: v_producers, records: v_records };
}

export type T_SessionCache = { readonly tag: T_SessionTag; readonly provider: T_Label; readonly provider_account_id: T_Label; readonly session_id: T_Label; readonly recent_turn_limit: T_Time; readonly backfill_complete: T_Flag; readonly turns: T_CacheRows };

export function decodeSessionCache(raw: unknown): T_SessionCache | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "provider", "provider_account_id", "session_id", "recent_turn_limit", "backfill_complete", "turns"];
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
  if (!Object.hasOwn(raw, "recent_turn_limit")) return refusal;
  const v_recent_turn_limit = decodeTime(raw["recent_turn_limit"]);
  if (v_recent_turn_limit instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "backfill_complete")) return refusal;
  const v_backfill_complete = decodeFlag(raw["backfill_complete"]);
  if (v_backfill_complete instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "turns")) return refusal;
  const v_turns = decodeCacheRows(raw["turns"]);
  if (v_turns instanceof Refusal) return refusal;
  return { tag: v_tag, provider: v_provider, provider_account_id: v_provider_account_id, session_id: v_session_id, recent_turn_limit: v_recent_turn_limit, backfill_complete: v_backfill_complete, turns: v_turns };
}

export type T_Names = Readonly<Record<string, T_Label>>;

export function decodeNames(raw: unknown): T_Names | Refusal {
  if (!record(raw) || Object.keys(raw).length > 4096) return refusal;
  const values: Record<string, T_Label> = {};
  for (const key of Object.keys(raw)) {
    if (Object.hasOwn(Object.prototype, key) || !key.isWellFormed() || Array.from(key).length > 200) return refusal;
    const value = decodeLabel(raw[key]);
    if (value instanceof Refusal) return refusal;
    values[key] = value;
  }
  return values;
}

export type T_Spend = { readonly tag: T_SpendTag; readonly buckets: T_Buckets; readonly accounts: T_Names; readonly providers: T_Names; readonly models: T_Names; readonly agents: T_Names; readonly total_rows: T_Time; readonly truncated: T_Flag; readonly earliest_recorded_at_ms?: T_Time; readonly latest_recorded_at_ms?: T_Time };

export function decodeSpend(raw: unknown): T_Spend | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "buckets", "accounts", "providers", "models", "agents", "total_rows", "truncated", "earliest_recorded_at_ms", "latest_recorded_at_ms"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeSpendTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "buckets")) return refusal;
  const v_buckets = decodeBuckets(raw["buckets"]);
  if (v_buckets instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "accounts")) return refusal;
  const v_accounts = decodeNames(raw["accounts"]);
  if (v_accounts instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "providers")) return refusal;
  const v_providers = decodeNames(raw["providers"]);
  if (v_providers instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "models")) return refusal;
  const v_models = decodeNames(raw["models"]);
  if (v_models instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "agents")) return refusal;
  const v_agents = decodeNames(raw["agents"]);
  if (v_agents instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "total_rows")) return refusal;
  const v_total_rows = decodeTime(raw["total_rows"]);
  if (v_total_rows instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "truncated")) return refusal;
  const v_truncated = decodeFlag(raw["truncated"]);
  if (v_truncated instanceof Refusal) return refusal;
  const v_earliest_recorded_at_ms = Object.hasOwn(raw, "earliest_recorded_at_ms") ? decodeTime(raw["earliest_recorded_at_ms"]) : undefined;
  if (v_earliest_recorded_at_ms instanceof Refusal) return refusal;
  const v_latest_recorded_at_ms = Object.hasOwn(raw, "latest_recorded_at_ms") ? decodeTime(raw["latest_recorded_at_ms"]) : undefined;
  if (v_latest_recorded_at_ms instanceof Refusal) return refusal;
  return { tag: v_tag, buckets: v_buckets, accounts: v_accounts, providers: v_providers, models: v_models, agents: v_agents, total_rows: v_total_rows, truncated: v_truncated, ...(v_earliest_recorded_at_ms === undefined ? {} : { earliest_recorded_at_ms: v_earliest_recorded_at_ms }), ...(v_latest_recorded_at_ms === undefined ? {} : { latest_recorded_at_ms: v_latest_recorded_at_ms }) };
}

export type T_Fact = T_Experiment | T_Index | T_Summary | T_Activity | T_SessionCache | T_AccountCache | T_Spend;

export function decodeFact(raw: unknown): T_Fact | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "experiment": return decodeExperiment(raw);
    case "index": return decodeIndex(raw);
    case "summary": return decodeSummary(raw);
    case "activity": return decodeActivity(raw);
    case "session_cache": return decodeSessionCache(raw);
    case "account_cache": return decodeAccountCache(raw);
    case "spend": return decodeSpend(raw);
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
