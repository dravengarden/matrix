//! Live in-situ decision and operational tripwire adapters for the store.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::too_many_lines
)]

use std::collections::BTreeMap;

use serde_json::{Value, json};

pub use matrix_evals_stats::experiments::{
    ArmWindowStats, BOOTSTRAP_RESAMPLES, DECISION_RULE_INSITU_V1, DecisionPolicyParams,
    GuardrailEvaluation, HARD_MIN_COVERAGE, HARD_MIN_DAYS, HARD_MIN_EFFICIENCY_GAIN,
    HARD_MIN_SESSIONS_PER_ARM, HARD_MIN_SESSIONS_PER_CELL_ARM, HARD_NON_INFERIORITY_MARGIN,
    HARD_SRM_ALPHA, InsituDecisionOutput, RatioSample, SrmSummary, VERDICT_DIAGNOSTIC, VERDICT_GO,
    VERDICT_HALT_SAFETY, VERDICT_INCONCLUSIVE, VERDICT_NO_GO, VERDICT_REDESIGN,
    bootstrap_mean_diff, bootstrap_ratio_of_means, clopper_pearson_upper, erfc_approx,
    percentile_u64, srm_pvalue_two_arm,
};
use matrix_evals_stats::experiments::{
    collect_diagnostic_reasons, evaluate_cell_json, evaluate_srm_cohorts, round8,
};

use super::types::GuardrailsSpec;

/// Evaluate `decision_rule_insitu_v1` directly on a summary JSON matching the
/// canonical Blitz MCP `spec/vectors/decision/insitu_v1.json` contract.
pub fn evaluate_insitu_v1_json(
    experiment: &Value,
    params: Option<DecisionPolicyParams>,
) -> InsituDecisionOutput {
    let cfg = params.unwrap_or_default().clamped();

    // 1. Instantaneous safety breach overrides EVERYTHING.
    if experiment
        .get("safety")
        .and_then(|s| s.get("confirmed_breach"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        return InsituDecisionOutput {
            decision: VERDICT_HALT_SAFETY.to_owned(),
            reasons: vec!["confirmed_safety_breach".to_owned()],
            srm: None,
            cell_verdicts: BTreeMap::new(),
        };
    }
    let cells = experiment
        .get("cells")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    for cell in cells {
        if cell
            .get("safety")
            .and_then(|s| s.get("confirmed_breach"))
            .and_then(Value::as_bool)
            == Some(true)
        {
            let key = format!(
                "{}::{}",
                cell.get("provider").and_then(Value::as_str).unwrap_or("?"),
                cell.get("model").and_then(Value::as_str).unwrap_or("?")
            );
            let mut cv = BTreeMap::new();
            cv.insert(key.clone(), VERDICT_HALT_SAFETY.to_owned());
            return InsituDecisionOutput {
                decision: VERDICT_HALT_SAFETY.to_owned(),
                reasons: vec![format!("{key}:confirmed_safety_breach")],
                srm: None,
                cell_verdicts: cv,
            };
        }
    }

    // 2. Exploratory mode can NEVER promote.
    if experiment.get("mode").and_then(Value::as_str) != Some("preregistered") {
        return InsituDecisionOutput {
            decision: VERDICT_DIAGNOSTIC.to_owned(),
            reasons: vec!["exploratory_only_cannot_promote".to_owned()],
            srm: None,
            cell_verdicts: BTreeMap::new(),
        };
    }

    // 3. Cohort-stratified SRM check across every experiment revision.
    let (total_ctrl, total_treat, srm_summary) = match evaluate_srm_cohorts(experiment, cfg) {
        Ok(ok) => ok,
        Err(early) => return early,
    };

    // 4. Preregistration, horizon, sample-size & telemetry coverage floors.
    let (diag_reasons, planned_set, primary_direction) =
        collect_diagnostic_reasons(experiment, cells, total_ctrl, total_treat, cfg);
    if !diag_reasons.is_empty() {
        return InsituDecisionOutput {
            decision: VERDICT_DIAGNOSTIC.to_owned(),
            reasons: diag_reasons,
            srm: Some(srm_summary),
            cell_verdicts: BTreeMap::new(),
        };
    }

    // 5. Evaluate each planned cell independently.
    let dir = primary_direction.as_deref().unwrap_or("lower_is_better");
    let mut cell_verdicts = BTreeMap::new();
    let mut all_reasons = Vec::new();
    for cell in cells {
        let key = format!(
            "{}::{}",
            cell.get("provider").and_then(Value::as_str).unwrap_or("?"),
            cell.get("model").and_then(Value::as_str).unwrap_or("?")
        );
        if !planned_set.contains(&key) {
            continue;
        }
        let (verdict, reasons) = evaluate_cell_json(cell, dir, cfg);
        cell_verdicts.insert(key.clone(), verdict.to_owned());
        for r in reasons {
            if r != "all_criteria_met" {
                all_reasons.push(format!("{key}:{r}"));
            }
        }
    }

    let values: Vec<&str> = cell_verdicts.values().map(String::as_str).collect();
    let decision = if values.contains(&VERDICT_HALT_SAFETY) {
        VERDICT_HALT_SAFETY
    } else if values.contains(&VERDICT_REDESIGN) {
        VERDICT_REDESIGN
    } else if !values.is_empty() && values.iter().all(|v| *v == VERDICT_GO) {
        all_reasons = vec!["all_planned_cells_go".to_owned()];
        VERDICT_GO
    } else if values.contains(&VERDICT_NO_GO) {
        VERDICT_NO_GO
    } else {
        VERDICT_INCONCLUSIVE
    };

    InsituDecisionOutput {
        decision: decision.to_owned(),
        reasons: all_reasons,
        srm: Some(srm_summary),
        cell_verdicts,
    }
}

/// Evaluate one rolling operational window against `GuardrailsSpec`.
/// Non-safety operational regressions pause new enrollment only when BOTH arms
/// meet `min_distinct_sessions_per_arm` and `min_calls_per_arm` and breaches
/// persist across `persistence_windows`.
#[must_use]
pub fn evaluate_operational_guardrail_window(
    control: &ArmWindowStats,
    treatment: &ArmWindowStats,
    spec: &GuardrailsSpec,
) -> GuardrailEvaluation {
    let powered = control.distinct_sessions >= spec.min_distinct_sessions_per_arm
        && treatment.distinct_sessions >= spec.min_distinct_sessions_per_arm
        && control.total_calls >= spec.min_calls_per_arm
        && treatment.total_calls >= spec.min_calls_per_arm;

    let ctrl_err_rate = if control.total_calls > 0 {
        f64::from(control.error_calls) / f64::from(control.total_calls)
    } else {
        0.0
    };
    let treat_err_rate = if treatment.total_calls > 0 {
        f64::from(treatment.error_calls) / f64::from(treatment.total_calls)
    } else {
        0.0
    };
    let err_delta_pp = (treat_err_rate - ctrl_err_rate) * 100.0;
    let treat_disc_fail_rate = if treatment.discovery_calls > 0 {
        f64::from(treatment.discovery_failures) / f64::from(treatment.discovery_calls)
    } else {
        0.0
    };
    let latency_threshold_ms = ((control.p95_latency_ms as f64) * spec.max_p95_latency_ratio).max(
        (control
            .p95_latency_ms
            .saturating_add(spec.min_p95_latency_abs_delta_ms)) as f64,
    );

    let mut reasons = Vec::new();
    if powered {
        if treatment.discovery_calls >= 20 && treat_disc_fail_rate > spec.max_discovery_failure_rate
        {
            reasons.push(format!(
                "discovery_failure_rate_exceeded:{treat_disc_fail_rate:.4}>{:.4}",
                spec.max_discovery_failure_rate
            ));
        }
        if err_delta_pp > spec.max_error_rate_delta_pp {
            reasons.push(format!(
                "error_rate_delta_exceeded:{err_delta_pp:.2}pp>{:.2}pp",
                spec.max_error_rate_delta_pp
            ));
        }
        if (treatment.p95_latency_ms as f64) > latency_threshold_ms {
            reasons.push(format!(
                "p95_latency_exceeded:{}ms>{:.0}ms",
                treatment.p95_latency_ms, latency_threshold_ms
            ));
        }
    }

    GuardrailEvaluation {
        powered,
        tripped: !reasons.is_empty(),
        reasons,
        summary: json!({
            "powered": powered,
            "control_error_rate": round8(ctrl_err_rate),
            "treatment_error_rate": round8(treat_err_rate),
            "error_rate_delta_pp": round8(err_delta_pp),
            "treatment_discovery_failure_rate": round8(treat_disc_fail_rate),
            "control_p95_latency_ms": control.p95_latency_ms,
            "treatment_p95_latency_ms": treatment.p95_latency_ms,
            "latency_threshold_ms": latency_threshold_ms.round() as u64,
        }),
    }
}
