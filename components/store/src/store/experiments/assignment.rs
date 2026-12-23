//! Which experiments a new session joins. No SQL: the transaction that creates
//! the session reads the experiments, asks here, and stores the answer.
use std::collections::BTreeSet;

use anyhow::{Context as _, Result, ensure};

use super::types::{
    AssignmentSource, ContinuationPolicy, DebugPinRequest, ExperimentRecord, ExperimentSpec,
    ExperimentState, ExposureState, ForkPolicy, SessionEnrollmentInput,
    SessionExperimentAssignmentRecord, arm_capability_key, deterministic_bucket,
    resolved_target_for_arm,
};
use crate::model::SessionMeta;
use crate::store::origin_to_str;

/// What has to be read before the answer. `None` when the session joins nothing.
pub(super) enum Question<'a> {
    /// The owner named one experiment and arm. Nothing else is considered.
    Pinned {
        owner: &'a str,
        pin: &'a DebugPinRequest,
    },
    /// The running experiments of the owner that are not fenced, by layer and ID.
    Running { owner: &'a str },
}

impl<'a> Question<'a> {
    pub(super) fn of(
        meta: &'a SessionMeta,
        enrollment: Option<&'a SessionEnrollmentInput>,
    ) -> Option<Self> {
        // System sessions and managed children are strictly excluded.
        let owner = meta.owner_user_id.as_deref().filter(|_| !meta.system)?;
        if let Some(pin) = enrollment.and_then(|input| input.debug_pin.as_ref()) {
            return Some(Self::Pinned { owner, pin });
        }
        enrollment
            .is_none_or(|input| input.enabled)
            .then_some(Self::Running { owner })
    }
}

/// A session that is being created, before anybody can see it.
pub(super) struct NewSession<'a> {
    pub(super) meta: &'a SessionMeta,
    pub(super) enrollment: Option<&'a SessionEnrollmentInput>,
    /// As stored with the session. It is part of the draw.
    pub(super) created_at_ms: i64,
    pub(super) assigned_at_ms: i64,
}

impl NewSession<'_> {
    /// A pin that does not fit refuses the session.
    pub(super) fn pinned(
        &self,
        pin: &DebugPinRequest,
        experiment: Option<&ExperimentRecord>,
    ) -> Result<SessionExperimentAssignmentRecord> {
        let exp = experiment.context("experiment_not_found")?;
        ensure!(
            !exp.safety_fenced && exp.state != ExperimentState::HaltedSafety,
            "experiment_safety_fenced"
        );
        let spec = exp.parsed_spec()?;
        let arm = spec
            .arms
            .iter()
            .find(|arm| arm.id == pin.arm_id)
            .context("arm_not_found")?;
        let ctx = self
            .enrollment
            .context("debug_pin_endpoint_not_ready: readiness_not_evaluated")?;
        ctx.check_arm_readiness(exp.layer, arm)
            .map_err(|reason| anyhow::anyhow!("debug_pin_endpoint_not_ready: {reason}"))?;
        let readiness = ctx
            .endpoint_readiness
            .get(&arm_capability_key(exp.layer, &arm.overrides));
        Ok(SessionExperimentAssignmentRecord {
            arm_id: Some(arm.id.clone()),
            resolved_target_json: resolved_target_for_arm(exp.layer, arm, readiness).to_string(),
            ..self.record(exp, AssignmentSource::DebugPin)
        })
    }

    /// At most one arm in each layer. An experiment that cannot serve the session
    /// is recorded with its reason and leaves the layer free.
    pub(super) fn running(
        &self,
        experiments: &[ExperimentRecord],
    ) -> Result<Vec<SessionExperimentAssignmentRecord>> {
        let mut taken = BTreeSet::new();
        let mut assignments = Vec::new();
        for exp in experiments {
            if taken.contains(&exp.layer) {
                continue;
            }
            if let Some((assignment, takes_layer)) = self.planned(exp)? {
                if takes_layer {
                    taken.insert(exp.layer);
                }
                assignments.push(assignment);
            }
        }
        Ok(assignments)
    }

    /// An assignment without an arm yet.
    fn record(
        &self,
        exp: &ExperimentRecord,
        assignment_source: AssignmentSource,
    ) -> SessionExperimentAssignmentRecord {
        SessionExperimentAssignmentRecord {
            agent_no: i32::try_from(self.meta.active_agent_no).unwrap_or(1),
            session_id: self.meta.id.clone(),
            session_created_at_ms: self.created_at_ms,
            experiment_id: exp.id.clone(),
            experiment_revision: exp.revision,
            layer: exp.layer,
            arm_id: None,
            assignment_prob_bps: None,
            assignment_source,
            exposure_state: ExposureState::AssignedPending,
            ineligible_reason: None,
            resolved_target_json: "{}".to_owned(),
            assigned_at_ms: self.assigned_at_ms,
        }
    }

    fn inherited(
        &self,
        exp: &ExperimentRecord,
        spec: &ExperimentSpec,
    ) -> Option<(SessionExperimentAssignmentRecord, bool)> {
        if spec.targeting.fork_policy != ForkPolicy::InheritNonRandomized {
            return None;
        }
        let enrollment = self.enrollment;
        let parent_row = enrollment.and_then(|e| {
            e.parent_assignments
                .iter()
                .find(|a| a.experiment_id == exp.id && a.arm_id.is_some())
        })?;
        let parent_arm_id = parent_row.arm_id.as_deref()?;
        let arm = spec.arms.iter().find(|a| a.id == parent_arm_id)?;
        let cap_key = arm_capability_key(exp.layer, &arm.overrides);
        if enrollment.is_none_or(|e| e.check_arm_readiness(exp.layer, arm).is_err()) {
            return None;
        }
        let readiness = enrollment.and_then(|e| e.endpoint_readiness.get(&cap_key));
        let target_json = resolved_target_for_arm(exp.layer, arm, readiness).to_string();
        Some((
            SessionExperimentAssignmentRecord {
                arm_id: Some(arm.id.clone()),
                resolved_target_json: target_json,
                ..self.record(exp, AssignmentSource::ForkInherited)
            },
            true,
        ))
    }

    /// The assignment, and whether it takes the layer.
    fn planned(
        &self,
        exp: &ExperimentRecord,
    ) -> Result<Option<(SessionExperimentAssignmentRecord, bool)>> {
        let (meta, enrollment) = (self.meta, self.enrollment);
        let spec = exp.parsed_spec()?;

        if meta.forked_from.is_some() {
            return Ok(self.inherited(exp, &spec));
        }

        if meta.continued_from.is_some()
            && spec.targeting.continuation_policy == ContinuationPolicy::BaselineUnassigned
        {
            return Ok(None);
        }

        let default_input = SessionEnrollmentInput::default();
        let ctx = enrollment.unwrap_or(&default_input);
        if ctx
            .matches_targeting(
                &spec,
                &meta.provider,
                meta.provider_account_id.as_str(),
                &meta.machine_id,
                meta.workspace_id.as_deref(),
                origin_to_str(meta.origin),
                meta.system,
            )
            .is_err()
        {
            return Ok(None);
        }

        let ineligible_reason = if enrollment.is_none() {
            Some("readiness_not_evaluated".to_owned())
        } else {
            ctx.check_spec_readiness(exp.layer, &spec).err()
        };

        if let Some(reason) = ineligible_reason {
            return Ok(Some((
                SessionExperimentAssignmentRecord {
                    exposure_state: ExposureState::AssignedUnexposed,
                    ineligible_reason: Some(reason),
                    ..self.record(exp, AssignmentSource::Ineligible)
                },
                false,
            )));
        }

        let bucket = deterministic_bucket(
            &exp.id,
            exp.revision,
            &spec.seed,
            &meta.id,
            self.created_at_ms,
        );
        let Some(arm) = spec.arm_for_bucket(bucket) else {
            return Ok(None);
        };
        let cap_key = arm_capability_key(exp.layer, &arm.overrides);
        let readiness = ctx.endpoint_readiness.get(&cap_key);
        let target_json = resolved_target_for_arm(exp.layer, arm, readiness).to_string();
        Ok(Some((
            SessionExperimentAssignmentRecord {
                arm_id: Some(arm.id.clone()),
                assignment_prob_bps: Some(i64::from(arm.weight_bps)),
                resolved_target_json: target_json,
                ..self.record(exp, AssignmentSource::Randomized)
            },
            true,
        )))
    }
}
