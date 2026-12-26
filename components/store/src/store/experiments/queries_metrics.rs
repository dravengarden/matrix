//! Pure Rust session-grain aggregation, bootstrap CI computation, rolling
//! guardrail evaluation, and `decision_rule_insitu_v1` assembly for live
//! experiment metrics reports.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::too_many_arguments,
    clippy::too_many_lines
)]

use std::collections::BTreeMap;

use anyhow::Result;
use serde_json::{Value, json};

use super::queries::ExperimentMetricsReport;
use super::stats::{
    ArmWindowStats, BOOTSTRAP_RESAMPLES, DECISION_RULE_INSITU_V1, DecisionPolicyParams,
    GuardrailEvaluation, RatioSample, bootstrap_mean_diff, bootstrap_ratio_of_means,
    clopper_pearson_upper, evaluate_insitu_v1_json, evaluate_operational_guardrail_window,
    percentile_u64,
};
use super::types::{
    ArmSpec, AssignmentSource, ExperimentPolicyFloors, ExperimentRecord, ExperimentSpec,
    ExperimentState, ExposureState, PlannedCell, SessionExperimentAssignmentRecord,
};

#[derive(Debug, Default)]
pub(super) struct SessionCallAgg {
    pub total_calls: u64,
    pub error_calls: u64,
    pub help_calls: u64,
    pub repeat_help_calls: u64,
    pub calls_result_calls: u64,
    pub paginated_calls: u64,
    pub truncated_calls: u64,
    pub discovery_calls: u64,
    pub discovery_failures: u64,
    pub write_calls: u64,
    pub write_errors: u64,
    pub safety_breaches: u64,
    pub has_error_loop: bool,
    pub durations_ms: Vec<u64>,
    pub observed_provider: Option<String>,
    pub observed_model: Option<String>,
}

#[derive(Debug, Default)]
pub(super) struct SessionTurnAgg {
    pub human_turns: u64,
    pub clean_end_turns: u64,
    pub usage_observed_turns: u64,
    pub total_tokens: u64,
    pub observed_provider: Option<String>,
    pub observed_model: Option<String>,
}

pub(super) type WindowCallMap = BTreeMap<(String, i64, i32), Vec<(bool, bool, bool, Option<u64>)>>;

/// Raw pre-loaded database rows for `compute_experiment_metrics_report`.
pub(super) struct RawMetricsInputs {
    pub exp: ExperimentRecord,
    pub spec: ExperimentSpec,
    pub assignments: Vec<SessionExperimentAssignmentRecord>,
    pub session_provider_map: BTreeMap<(String, i64, i32), String>,
    pub call_aggs: BTreeMap<(String, i64, i32), SessionCallAgg>,
    pub turn_aggs: BTreeMap<(String, i64, i32), SessionTurnAgg>,
    pub window_calls_by_session: WindowCallMap,
    pub subagent_calls: u64,
    pub subagent_errors: u64,
    pub confirmed_safety_breaches: u64,
}

#[derive(Debug, Default)]
pub(super) struct CallAggState {
    pub call_aggs: BTreeMap<(String, i64, i32), SessionCallAgg>,
    pub window_calls_by_session: WindowCallMap,
    pub subagent_calls: u64,
    pub subagent_errors: u64,
    pub confirmed_safety_breaches: u64,
}

pub(super) struct RawFactRow {
    pub agent_no: i32,
    pub session_id: String,
    pub session_created_at_ms: i64,
    pub subagent_id: Option<String>,
    pub occurred_at_ms: i64,
    pub provider: String,
    pub model_bucket: String,
    pub server: String,
    pub tool_name: String,
    pub call_mode: String,
    pub inner_op: String,
    pub is_repeat_help: bool,
    pub is_paginated: bool,
    pub status: String,
    pub truncated: bool,
    pub duration_ms: i64,
    pub safety_flag: Option<String>,
}

pub(super) fn fold_call_fact_row(
    row: RawFactRow,
    window_start_ms: i64,
    state: &mut CallAggState,
    streak_state: &mut BTreeMap<(String, i64, i32), (String, u32)>,
) {
    if row.safety_flag.is_some() {
        state.confirmed_safety_breaches += 1;
    }
    if row.subagent_id.is_some() {
        state.subagent_calls += 1;
        if row.status != "ok" {
            state.subagent_errors += 1;
        }
        return;
    }

    let key = (row.session_id, row.session_created_at_ms, row.agent_no);
    let agg = state.call_aggs.entry(key.clone()).or_default();
    agg.total_calls += 1;
    let is_err = row.status != "ok";
    if is_err {
        agg.error_calls += 1;
    }
    if row.call_mode == "help" {
        agg.help_calls += 1;
        if row.is_repeat_help {
            agg.repeat_help_calls += 1;
        }
    }
    if row.inner_op == "calls.result" || row.tool_name == "cowboy_call_result" {
        agg.calls_result_calls += 1;
        if row.is_paginated {
            agg.paginated_calls += 1;
        }
    }
    if row.truncated {
        agg.truncated_calls += 1;
    }
    let is_discovery = row.call_mode == "discovery";
    if is_discovery {
        agg.discovery_calls += 1;
        if is_err {
            agg.discovery_failures += 1;
        }
    }
    if row.call_mode == "execute"
        || matches!(
            row.tool_name.as_str(),
            "memory_put" | "memory_forget" | "memory_execute"
        )
    {
        agg.write_calls += 1;
        if is_err {
            agg.write_errors += 1;
        }
    }
    if row.safety_flag.is_some() {
        agg.safety_breaches += 1;
    }
    let dur_u64 = u64::try_from(row.duration_ms.max(0)).unwrap_or(0);
    agg.durations_ms.push(dur_u64);
    if agg.observed_provider.is_none() {
        agg.observed_provider = Some(row.provider);
    }
    if agg.observed_model.is_none() && row.model_bucket != "other" {
        agg.observed_model = Some(row.model_bucket);
    }

    let streak_sig = format!("{}:{}:{}", row.server, row.tool_name, row.inner_op);
    if is_err {
        let entry = streak_state
            .entry(key.clone())
            .or_insert_with(|| (streak_sig.clone(), 0));
        if entry.0 == streak_sig {
            entry.1 += 1;
        } else {
            *entry = (streak_sig, 1);
        }
        if entry.1 >= 3 {
            agg.has_error_loop = true;
        }
    } else {
        streak_state.remove(&key);
    }

    if row.occurred_at_ms >= window_start_ms {
        state.window_calls_by_session.entry(key).or_default().push((
            is_err,
            is_discovery,
            is_discovery && is_err,
            // Historical peer waits were recorded as control.apply or sessions.delegate
            // without a separate wait flag; conservatively exclude these buckets.
            (!matches!(
                row.inner_op.as_str(),
                "calls.wait" | "peer.wait" | "control.apply" | "sessions.delegate"
            ))
            .then_some(dur_u64),
        ));
    }
}

type CohortEntry = (u64, u64, u64, u64);

fn filter_randomized_and_evaluate_guardrail<'a>(
    inputs: &'a RawMetricsInputs,
    control_arm: &ArmSpec,
    treatment_arm: &ArmSpec,
    provider_filter: Option<&str>,
) -> (
    Vec<&'a SessionExperimentAssignmentRecord>,
    BTreeMap<i64, CohortEntry>,
    GuardrailEvaluation,
) {
    let mut rev_cohorts: BTreeMap<i64, CohortEntry> = BTreeMap::new();
    let mut ctrl_window = ArmWindowStats::default();
    let mut treat_window = ArmWindowStats::default();
    let mut ctrl_window_durs = Vec::new();
    let mut treat_window_durs = Vec::new();
    let mut randomized = Vec::new();

    for a in &inputs.assignments {
        if let Some(pf) = provider_filter {
            let sp = inputs
                .session_provider_map
                .get(&(a.session_id.clone(), a.session_created_at_ms, a.agent_no))
                .map_or("", String::as_str);
            if sp != pf {
                continue;
            }
        }
        if a.assignment_source != AssignmentSource::Randomized {
            continue;
        }
        let Some(arm_id) = a.arm_id.as_deref() else {
            continue;
        };
        randomized.push(a);
        let entry = rev_cohorts.entry(a.experiment_revision).or_insert((
            0,
            0,
            u64::from(control_arm.weight_bps),
            u64::from(treatment_arm.weight_bps),
        ));
        if arm_id == control_arm.id {
            entry.0 += 1;
            if let Some(w) = a.assignment_prob_bps.and_then(|v| u64::try_from(v).ok()) {
                entry.2 = w;
            }
        } else if arm_id == treatment_arm.id {
            entry.1 += 1;
            if let Some(w) = a.assignment_prob_bps.and_then(|v| u64::try_from(v).ok()) {
                entry.3 = w;
            }
        }
        if let Some(calls) = inputs.window_calls_by_session.get(&(
            a.session_id.clone(),
            a.session_created_at_ms,
            a.agent_no,
        )) {
            let (stats, durs) = if arm_id == control_arm.id {
                (&mut ctrl_window, &mut ctrl_window_durs)
            } else if arm_id == treatment_arm.id {
                (&mut treat_window, &mut treat_window_durs)
            } else {
                continue;
            };
            stats.distinct_sessions += 1;
            for (err, disc, disc_err, dur) in calls {
                stats.total_calls += 1;
                if *err {
                    stats.error_calls += 1;
                }
                if *disc {
                    stats.discovery_calls += 1;
                }
                if *disc_err {
                    stats.discovery_failures += 1;
                }
                durs.extend(*dur);
            }
        }
    }
    ctrl_window.p95_latency_ms = percentile_u64(&mut ctrl_window_durs, 0.95);
    treat_window.p95_latency_ms = percentile_u64(&mut treat_window_durs, 0.95);
    let guardrail =
        evaluate_operational_guardrail_window(&ctrl_window, &treat_window, &inputs.spec.guardrails);
    (randomized, rev_cohorts, guardrail)
}

fn summarize_arms(
    inputs: &RawMetricsInputs,
    randomized: &[&SessionExperimentAssignmentRecord],
) -> (BTreeMap<String, Value>, f64) {
    let mut arm_summary = BTreeMap::new();
    let mut total_assigned_for_cov = 0u64;
    let mut total_complete_for_cov = 0u64;
    for arm in &inputs.spec.arms {
        let mut assigned = 0u64;
        let mut exposed = 0u64;
        let mut unexposed = 0u64;
        let mut zero_calls = 0u64;
        let mut usage_complete = 0u64;
        let mut calls_total = 0u64;
        let mut errors_total = 0u64;
        let mut repeat_help_total = 0u64;
        let mut help_total = 0u64;
        let mut paginated_total = 0u64;
        let mut calls_result_total = 0u64;
        let mut tokens_total = 0u64;
        let mut turns_total = 0u64;
        let mut all_durs = Vec::new();
        for a in randomized {
            if a.arm_id.as_deref() != Some(arm.id.as_str()) {
                continue;
            }
            assigned += 1;
            match a.exposure_state {
                ExposureState::Exposed => exposed += 1,
                ExposureState::AssignedUnexposed => unexposed += 1,
                ExposureState::AssignedPending | ExposureState::Fenced => {}
            }
            let key = (a.session_id.clone(), a.session_created_at_ms, a.agent_no);
            let ca = inputs.call_aggs.get(&key);
            let ta = inputs.turn_aggs.get(&key);
            if ca.is_none_or(|c| c.total_calls == 0) {
                zero_calls += 1;
            }
            if let Some(c) = ca {
                calls_total += c.total_calls;
                errors_total += c.error_calls;
                repeat_help_total += c.repeat_help_calls;
                help_total += c.help_calls;
                paginated_total += c.paginated_calls;
                calls_result_total += c.calls_result_calls;
                all_durs.extend_from_slice(&c.durations_ms);
            }
            if let Some(t) = ta
                && t.usage_observed_turns > 0
            {
                usage_complete += 1;
                tokens_total += t.total_tokens;
                turns_total += t.usage_observed_turns;
            }
        }
        total_assigned_for_cov += assigned;
        total_complete_for_cov += if assigned > 0 && usage_complete > 0 {
            usage_complete
        } else {
            exposed
        };
        arm_summary.insert(
            arm.id.clone(),
            json!({
                "role": arm.role.as_str(),
                "weight_bps": arm.weight_bps,
                "assigned_total": assigned,
                "exposed": exposed,
                "assigned_unexposed": unexposed,
                "zero_calls": zero_calls,
                "usage_telemetry_complete": usage_complete,
                "total_calls": calls_total,
                "error_rate": if calls_total > 0 { (errors_total as f64) / (calls_total as f64) } else { 0.0 },
                "repeat_help_rate": if help_total > 0 { (repeat_help_total as f64) / (help_total as f64) } else { 0.0 },
                "calls_result_pagination_rate": if calls_result_total > 0 { (paginated_total as f64) / (calls_result_total as f64) } else { 0.0 },
                "tokens_per_turn": if turns_total > 0 { (tokens_total as f64) / (turns_total as f64) } else { 0.0 },
                "p95_latency_ms": percentile_u64(&mut all_durs, 0.95),
            }),
        );
    }
    let coverage = if total_assigned_for_cov > 0 {
        (total_complete_for_cov as f64) / (total_assigned_for_cov as f64)
    } else {
        0.0
    };
    (arm_summary, coverage)
}

#[derive(Default)]
struct CellSamples {
    assigned_control: u64,
    assigned_treatment: u64,
    exposed_control: u64,
    exposed_treatment: u64,
    cov_control_ok: u64,
    cov_treatment_ok: u64,
    cell_breach: bool,
    ctrl_ratios: Vec<RatioSample>,
    treat_ratios: Vec<RatioSample>,
    ctrl_clean: Vec<f64>,
    treat_clean: Vec<f64>,
    ctrl_no_loop: Vec<f64>,
    treat_no_loop: Vec<f64>,
    treat_loop_failures: u64,
    ctrl_write_ok: Vec<f64>,
    treat_write_ok: Vec<f64>,
}

fn collect_cell_samples(
    inputs: &RawMetricsInputs,
    randomized: &[&SessionExperimentAssignmentRecord],
    planned: &PlannedCell,
    control_arm: &ArmSpec,
    treatment_arm: &ArmSpec,
) -> CellSamples {
    let mut s = CellSamples::default();
    for a in randomized {
        let key = (a.session_id.clone(), a.session_created_at_ms, a.agent_no);
        let prov = inputs
            .session_provider_map
            .get(&key)
            .map_or("other", String::as_str);
        let model = inputs
            .turn_aggs
            .get(&key)
            .and_then(|t| t.observed_model.as_deref())
            .or_else(|| {
                inputs
                    .call_aggs
                    .get(&key)
                    .and_then(|c| c.observed_model.as_deref())
            })
            .unwrap_or("*");
        if (planned.provider != "*" && planned.provider != prov)
            || (planned.model != "*" && planned.model != model)
        {
            continue;
        }
        let ca = inputs.call_aggs.get(&key);
        let ta = inputs.turn_aggs.get(&key);
        if ca.is_some_and(|c| c.safety_breaches > 0) {
            s.cell_breach = true;
        }
        let is_ctrl = a.arm_id.as_deref() == Some(control_arm.id.as_str());
        let is_treat = a.arm_id.as_deref() == Some(treatment_arm.id.as_str());
        if !is_ctrl && !is_treat {
            continue;
        }
        let is_exposed = a.exposure_state == ExposureState::Exposed;
        let has_cov = ta.is_some_and(|t| t.usage_observed_turns > 0) || is_exposed;
        if is_ctrl {
            s.assigned_control += 1;
            s.exposed_control += u64::from(is_exposed);
            s.cov_control_ok += u64::from(has_cov);
        } else {
            s.assigned_treatment += 1;
            s.exposed_treatment += u64::from(is_exposed);
            s.cov_treatment_ok += u64::from(has_cov);
        }
        if let Some(t) = ta
            && t.usage_observed_turns > 0
        {
            let sample = RatioSample {
                num: t.total_tokens as f64,
                den: t.usage_observed_turns as f64,
            };
            if is_ctrl {
                s.ctrl_ratios.push(sample);
            } else {
                s.treat_ratios.push(sample);
            }
        }
        if let Some(t) = ta
            && t.human_turns > 0
        {
            let rate = (t.clean_end_turns as f64) / (t.human_turns as f64);
            if is_ctrl {
                s.ctrl_clean.push(rate);
            } else {
                s.treat_clean.push(rate);
            }
        }
        if is_exposed {
            let ok = if ca.is_some_and(|c| c.has_error_loop) {
                if is_treat {
                    s.treat_loop_failures += 1;
                }
                0.0
            } else {
                1.0
            };
            if is_ctrl {
                s.ctrl_no_loop.push(ok);
            } else {
                s.treat_no_loop.push(ok);
            }
        }
        if let Some(c) = ca
            && c.write_calls > 0
        {
            let rate = ((c.write_calls - c.write_errors) as f64) / (c.write_calls as f64);
            if is_ctrl {
                s.ctrl_write_ok.push(rate);
            } else {
                s.treat_write_ok.push(rate);
            }
        }
    }
    s
}

fn build_planned_cell_json(
    inputs: &RawMetricsInputs,
    randomized: &[&SessionExperimentAssignmentRecord],
    planned: &PlannedCell,
    control_arm: &ArmSpec,
    treatment_arm: &ArmSpec,
    facts_loss_detected: bool,
) -> Value {
    let s = collect_cell_samples(inputs, randomized, planned, control_arm, treatment_arm);
    let seed_base = format!(
        "{}:{}:{}::{}",
        inputs.exp.id, inputs.exp.revision, planned.provider, planned.model
    );
    let primary = bootstrap_ratio_of_means(
        &s.ctrl_ratios,
        &s.treat_ratios,
        &format!("{seed_base}:primary"),
        BOOTSTRAP_RESAMPLES,
    );
    let mut proxies = serde_json::Map::new();
    match bootstrap_mean_diff(
        &s.ctrl_clean,
        &s.treat_clean,
        &format!("{seed_base}:clean"),
        BOOTSTRAP_RESAMPLES,
    ) {
        Some((pt, ci)) => {
            proxies.insert(
                "clean_turn_completion_rate".to_owned(),
                json!({"point_diff": pt, "diff_ci": ci}),
            );
        }
        None => {
            proxies.insert(
                "clean_turn_completion_rate".to_owned(),
                json!({"status": "unknown"}),
            );
        }
    }
    match bootstrap_mean_diff(
        &s.ctrl_no_loop,
        &s.treat_no_loop,
        &format!("{seed_base}:loop"),
        BOOTSTRAP_RESAMPLES,
    ) {
        Some((pt, ci)) => {
            let cp_upper =
                clopper_pearson_upper(s.treat_loop_failures, s.treat_no_loop.len() as u64, 0.05);
            proxies.insert(
                "no_mcp_error_loop_rate".to_owned(),
                json!({
                    "point_diff": pt,
                    "diff_ci": ci,
                    "treatment_failures": s.treat_loop_failures,
                    "treatment_n": s.treat_no_loop.len(),
                    "clopper_pearson_upper_95": cp_upper,
                }),
            );
        }
        None => {
            proxies.insert(
                "no_mcp_error_loop_rate".to_owned(),
                json!({"status": "unknown"}),
            );
        }
    }
    if let Some((pt, ci)) = bootstrap_mean_diff(
        &s.ctrl_write_ok,
        &s.treat_write_ok,
        &format!("{seed_base}:write"),
        BOOTSTRAP_RESAMPLES,
    ) {
        proxies.insert(
            "authoritative_write_integrity_rate".to_owned(),
            json!({"point_diff": pt, "diff_ci": ci}),
        );
    }

    let mut cell_obj = json!({
        "provider": planned.provider,
        "model": planned.model,
        "safety": {"confirmed_breach": s.cell_breach},
        "assigned_control": s.assigned_control,
        "assigned_treatment": s.assigned_treatment,
        "exposed_control": s.exposed_control,
        "exposed_treatment": s.exposed_treatment,
        "coverage_control": if s.assigned_control > 0 { (s.cov_control_ok as f64) / (s.assigned_control as f64) } else { 0.0 },
        "coverage_treatment": if s.assigned_treatment > 0 { (s.cov_treatment_ok as f64) / (s.assigned_treatment as f64) } else { 0.0 },
        "facts_loss_detected": facts_loss_detected,
        "success_proxies": proxies,
    });
    if let Some((pt, ci)) = primary {
        cell_obj["primary_point_ratio"] = json!(pt);
        cell_obj["primary_ratio_ci"] = json!(ci);
    }
    cell_obj
}

pub(super) fn assemble_experiment_metrics_report(
    inputs: RawMetricsInputs,
    mode: &str,
    provider_filter: Option<&str>,
    floors: ExperimentPolicyFloors,
    facts_loss_detected: bool,
    cutoff_ms: i64,
) -> Result<ExperimentMetricsReport> {
    let control_arm = inputs
        .spec
        .control_arm()
        .ok_or_else(|| anyhow::anyhow!("missing_control_arm"))?
        .clone();
    let treatment_arm = inputs
        .spec
        .primary_treatment_arm()
        .ok_or_else(|| anyhow::anyhow!("missing_treatment_arm"))?
        .clone();
    let (randomized, rev_cohorts, guardrail) = filter_randomized_and_evaluate_guardrail(
        &inputs,
        &control_arm,
        &treatment_arm,
        provider_filter,
    );
    let (arm_summary, telemetry_coverage) = summarize_arms(&inputs, &randomized);
    let cells_json: Vec<Value> = inputs
        .spec
        .preregistration
        .planned_cells
        .iter()
        .map(|planned| {
            build_planned_cell_json(
                &inputs,
                &randomized,
                planned,
                &control_arm,
                &treatment_arm,
                facts_loss_detected,
            )
        })
        .collect();
    let cohort_counts: Vec<Value> = rev_cohorts
        .iter()
        .map(|(rev, (oc, ot, wc, wt))| {
            json!({
                "revision": rev,
                "observed_control": oc,
                "observed_treatment": ot,
                "weight_control_bps": wc,
                "weight_treatment_bps": wt,
            })
        })
        .collect();
    let elapsed_days = inputs.exp.started_at_ms.map_or(0.0, |start| {
        ((cutoff_ms - start).max(0) as f64) / 86_400_000.0
    });
    let effective_mode = if provider_filter.is_some() {
        "exploratory"
    } else {
        mode
    };
    let eval_input = json!({
        "mode": effective_mode,
        "safety": {
            "confirmed_breach": inputs.exp.safety_fenced
                || inputs.exp.state == ExperimentState::HaltedSafety
                || inputs.confirmed_safety_breaches > 0
        },
        "elapsed_days": elapsed_days,
        "telemetry_coverage": telemetry_coverage,
        "facts_loss_detected": facts_loss_detected,
        "cohorts": cohort_counts,
        "preregistration": {
            "primary_metric": inputs.spec.preregistration.primary_metric,
            "primary_direction": inputs.spec.preregistration.primary_direction.as_str(),
            "horizon_days": inputs.spec.preregistration.horizon_days,
            "min_sessions_per_arm": inputs.spec.preregistration.min_sessions_per_arm,
            "min_sessions_per_cell_arm": inputs.spec.preregistration.min_sessions_per_cell_arm,
            "monitoring_mode": inputs.spec.preregistration.monitoring_mode.as_str(),
            "planned_cells": inputs.spec.preregistration.planned_cells,
        },
        "cells": cells_json,
    });
    let decision = evaluate_insitu_v1_json(
        &eval_input,
        Some(DecisionPolicyParams {
            min_sessions_per_arm: u64::from(floors.hard_min_sessions_per_arm),
            min_sessions_per_cell_arm: u64::from(
                inputs.spec.preregistration.min_sessions_per_cell_arm,
            ),
            min_days: f64::from(floors.hard_min_days),
            min_coverage: 0.95,
            srm_alpha: floors.hard_srm_alpha,
            non_inferiority_margin: inputs.spec.preregistration.non_inferiority_margin,
            min_efficiency_gain: inputs.spec.preregistration.min_relative_gain,
        }),
    );
    Ok(ExperimentMetricsReport {
        experiment_id: inputs.exp.id,
        revision: inputs.exp.revision,
        state: inputs.exp.state,
        mode: effective_mode.to_owned(),
        analysis_version: DECISION_RULE_INSITU_V1.to_owned(),
        cutoff_ms,
        elapsed_days,
        safety_fenced: inputs.exp.safety_fenced,
        confirmed_safety_breaches: inputs.confirmed_safety_breaches,
        telemetry_coverage,
        facts_loss_detected,
        decision: serde_json::to_value(decision)?,
        arms: arm_summary,
        cells: cells_json,
        subagent_summary: json!({
            "total_calls": inputs.subagent_calls,
            "error_calls": inputs.subagent_errors,
        }),
        guardrail,
        cohort_counts,
    })
}
