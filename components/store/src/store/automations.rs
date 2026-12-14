//! Durable persistence for Cowboy Automations (`docs/automations.md` §5).

mod agent_edit;
pub use agent_edit::Restage;
pub(in crate::store) use agent_edit::TARGETS as AGENT_TARGETS;
mod binding;
pub use binding::refused as binding_refused;
mod queries;
mod runs;
mod stage_validation;
#[cfg(test)]
mod tests;
pub mod types;

use anyhow::Result;

use super::{StorageBackend, Store};
pub use runs::MarkSeenOutcome;
pub use types::{
    AdmissionLimits, AdmitManualRunInput, AdmitRunOutcome, AdvanceScheduleNeutralInput,
    ApprovalChallengeRecord, ApprovalStatus, AutomationMachineFenceRecord,
    AutomationNotificationDeliveryRecord, AutomationNotificationIntentRecord,
    AutomationNotificationPrefsRecord, AutomationRecord, AutomationRevisionRecord,
    AutomationRunRecord, AutomationState, BindRunLaunchInput, CallerMachinePlacement,
    ChallengeAction, ChallengeKind, ClaimScheduledSlotInput, ConsumeChallengeInput,
    CreateChallengeInput, EligiblePushDeliveryTarget, OperationReceiptRecord, RecordRunReportInput,
    RunState, SettleRunInput, SettleRunResult, StageRevisionInput, StageRevisionResult,
    StateDisposition, TriageRunItem, TriggerSource,
};

macro_rules! dispatch {
    ($store:expr, $method:ident($($arg:expr),* $(,)?)) => {
        match &$store.backend {
            StorageBackend::Postgres(db) => db.$method($($arg),*).await,
            StorageBackend::Sqlite(db) => db.$method($($arg),*).await,
        }
    };
}

impl Store {
    pub async fn automation_agent_targets(
        &self,
        owner: &str,
        id: &str,
    ) -> Result<Vec<(String, String)>> {
        dispatch!(self, automation_targets(owner, id))
    }

    pub async fn list_automations(
        &self,
        owner_user_id: &str,
        include_archived: bool,
    ) -> Result<Vec<AutomationRecord>> {
        dispatch!(self, list_automations(owner_user_id, include_archived))
    }

    pub async fn get_automation(
        &self,
        owner_user_id: &str,
        id_or_slug: &str,
    ) -> Result<Option<AutomationRecord>> {
        dispatch!(self, get_automation(owner_user_id, id_or_slug))
    }

    pub async fn get_automation_by_id(
        &self,
        automation_id: &str,
    ) -> Result<Option<AutomationRecord>> {
        dispatch!(self, get_automation_by_id(automation_id))
    }

    pub async fn list_automation_revisions(
        &self,
        automation_id: &str,
        limit: i64,
    ) -> Result<Vec<AutomationRevisionRecord>> {
        dispatch!(self, list_automation_revisions(automation_id, limit))
    }

    pub async fn get_automation_revision(
        &self,
        revision_id: &str,
    ) -> Result<Option<AutomationRevisionRecord>> {
        dispatch!(self, get_automation_revision(revision_id))
    }

    pub async fn executable_automation_revision(
        &self,
        revision_id: &str,
    ) -> Result<Option<AutomationRevisionRecord>> {
        dispatch!(self, executable_automation_revision(revision_id))
    }

    pub async fn stage_automation_revision(
        &self,
        input: &StageRevisionInput,
    ) -> Result<StageRevisionResult> {
        dispatch!(self, stage_automation_revision(input, None))
    }

    /// Stage the legacy projection and the approval evidence atomically.
    pub async fn stage_bound_automation(
        &self,
        input: &StageRevisionInput,
        agent: &str,
        revision: i64,
    ) -> Result<StageRevisionResult> {
        dispatch!(
            self,
            stage_automation_revision(input, Some((agent, revision)))
        )
    }

    pub async fn create_automation_approval_challenge(
        &self,
        input: &CreateChallengeInput,
    ) -> Result<ApprovalChallengeRecord> {
        dispatch!(self, create_automation_approval_challenge(input))
    }

    pub async fn get_automation_approval_challenge(
        &self,
        challenge_id: &str,
    ) -> Result<Option<ApprovalChallengeRecord>> {
        dispatch!(self, get_automation_approval_challenge(challenge_id))
    }

    pub async fn consume_automation_approval_challenge(
        &self,
        input: &ConsumeChallengeInput,
    ) -> Result<AutomationRecord> {
        dispatch!(self, consume_automation_approval_challenge(input))
    }

    pub async fn pause_automation(
        &self,
        owner_user_id: &str,
        automation_id: &str,
        caller_placement: Option<&CallerMachinePlacement>,
        operation_id: &str,
        request_hash: &str,
        now_ms: i64,
    ) -> Result<(AutomationRecord, bool)> {
        dispatch!(
            self,
            pause_automation(
                owner_user_id,
                automation_id,
                caller_placement,
                operation_id,
                request_hash,
                now_ms
            )
        )
    }

    pub async fn advance_automation_schedule_neutral(
        &self,
        input: &AdvanceScheduleNeutralInput,
    ) -> Result<bool> {
        dispatch!(self, advance_automation_schedule_neutral(input))
    }

    pub async fn due_automations(&self, now_ms: i64, limit: i64) -> Result<Vec<AutomationRecord>> {
        dispatch!(self, due_automations(now_ms, limit))
    }

    pub async fn earliest_automation_wake_ms(&self, dispatch_enabled: bool) -> Result<Option<i64>> {
        dispatch!(self, earliest_automation_wake_ms(dispatch_enabled))
    }

    pub async fn claim_scheduled_automation_slot(
        &self,
        input: &ClaimScheduledSlotInput,
    ) -> Result<AdmitRunOutcome> {
        dispatch!(self, claim_scheduled_automation_slot(input))
    }

    pub async fn admit_manual_automation_run(
        &self,
        input: &AdmitManualRunInput,
    ) -> Result<AdmitRunOutcome> {
        dispatch!(self, admit_manual_automation_run(input))
    }

    pub async fn re_admit_deferred_automation_run(
        &self,
        run_id: &str,
        limits: AdmissionLimits,
        next_backoff_ms: i64,
        now_ms: i64,
    ) -> Result<Option<AutomationRunRecord>> {
        dispatch!(
            self,
            re_admit_deferred_automation_run(run_id, limits, next_backoff_ms, now_ms)
        )
    }

    pub async fn claim_admitted_run_for_dispatch(
        &self,
        run_id: &str,
        target_state: RunState,
        limits: AdmissionLimits,
        now_ms: i64,
    ) -> Result<Option<AutomationRunRecord>> {
        dispatch!(
            self,
            claim_admitted_run_for_dispatch(run_id, target_state, limits, now_ms)
        )
    }

    pub async fn list_automation_runs(
        &self,
        automation_id: &str,
        limit: i64,
    ) -> Result<Vec<AutomationRunRecord>> {
        dispatch!(self, list_automation_runs(automation_id, limit))
    }

    pub async fn get_automation_run(&self, run_id: &str) -> Result<Option<AutomationRunRecord>> {
        dispatch!(self, get_automation_run(run_id))
    }

    pub async fn get_automation_run_by_session(
        &self,
        session_id: &str,
    ) -> Result<Option<AutomationRunRecord>> {
        dispatch!(self, get_automation_run_by_session(session_id))
    }

    pub async fn list_automation_triage_runs(
        &self,
        owner_user_id: &str,
        unread_only: bool,
        limit: i64,
    ) -> Result<Vec<TriageRunItem>> {
        dispatch!(
            self,
            list_automation_triage_runs(owner_user_id, unread_only, limit)
        )
    }

    pub async fn list_admitted_automation_runs(
        &self,
        limit: i64,
    ) -> Result<Vec<AutomationRunRecord>> {
        dispatch!(self, list_admitted_automation_runs(limit))
    }

    pub async fn list_stopping_automation_runs(
        &self,
        limit: i64,
    ) -> Result<Vec<AutomationRunRecord>> {
        dispatch!(self, list_stopping_automation_runs(limit))
    }

    pub async fn due_deferred_automation_runs(
        &self,
        now_ms: i64,
        limit: i64,
    ) -> Result<Vec<AutomationRunRecord>> {
        dispatch!(self, due_deferred_automation_runs(now_ms, limit))
    }

    pub async fn active_automation_runs_for_recovery(&self) -> Result<Vec<AutomationRunRecord>> {
        dispatch!(self, active_automation_runs_for_recovery())
    }

    pub async fn list_pending_automation_fences(
        &self,
        machine_id: Option<&str>,
        limit: i64,
    ) -> Result<Vec<AutomationMachineFenceRecord>> {
        dispatch!(self, list_pending_automation_fences(machine_id, limit))
    }

    pub async fn confirm_automation_fence(&self, run_id: &str, now_ms: i64) -> Result<bool> {
        dispatch!(self, confirm_automation_fence(run_id, now_ms))
    }

    pub async fn transition_automation_run_state(
        &self,
        run_id: &str,
        from_states: &[RunState],
        to_state: RunState,
        now_ms: i64,
    ) -> Result<bool> {
        dispatch!(
            self,
            transition_automation_run_state(run_id, from_states, to_state, now_ms)
        )
    }

    pub async fn defer_automation_run(
        &self,
        run_id: &str,
        defer_state: RunState,
        deferred_until_ms: i64,
        defer_expires_at_ms: i64,
        reason: &str,
        now_ms: i64,
    ) -> Result<bool> {
        dispatch!(
            self,
            defer_automation_run(
                run_id,
                defer_state,
                deferred_until_ms,
                defer_expires_at_ms,
                reason,
                now_ms
            )
        )
    }

    pub async fn request_stop_automation_run(
        &self,
        run_id: &str,
        reason: &str,
        now_ms: i64,
    ) -> Result<bool> {
        dispatch!(self, request_stop_automation_run(run_id, reason, now_ms))
    }

    pub async fn bind_automation_run_launch(&self, input: &BindRunLaunchInput<'_>) -> Result<bool> {
        dispatch!(self, bind_automation_run_launch(input))
    }

    pub async fn record_automation_run_report(
        &self,
        input: &RecordRunReportInput<'_>,
    ) -> Result<bool> {
        dispatch!(self, record_automation_run_report(input))
    }

    pub async fn mark_automation_run_malformed_outcome(
        &self,
        run_id: &str,
        turn_id: &str,
        detail: &str,
        now_ms: i64,
    ) -> Result<bool> {
        dispatch!(
            self,
            mark_automation_run_malformed_outcome(run_id, turn_id, detail, now_ms)
        )
    }

    pub async fn mark_automation_run_seen(
        &self,
        owner_user_id: &str,
        automation_id: &str,
        run_id: &str,
        now_ms: i64,
    ) -> Result<MarkSeenOutcome> {
        dispatch!(
            self,
            mark_automation_run_seen(owner_user_id, automation_id, run_id, now_ms)
        )
    }

    pub async fn settle_automation_run_terminal(
        &self,
        input: &SettleRunInput,
    ) -> Result<SettleRunResult> {
        dispatch!(self, settle_automation_run_terminal(input))
    }

    pub async fn get_automation_operation_receipt(
        &self,
        owner_user_id: &str,
        operation_id: &str,
    ) -> Result<Option<OperationReceiptRecord>> {
        dispatch!(
            self,
            get_automation_operation_receipt(owner_user_id, operation_id)
        )
    }

    pub async fn due_automation_notification_intents(
        &self,
        now_ms: i64,
        limit: i64,
    ) -> Result<Vec<AutomationNotificationIntentRecord>> {
        dispatch!(self, due_automation_notification_intents(now_ms, limit))
    }

    pub async fn expand_automation_notification_intent(
        &self,
        dedupe_key: &str,
        now_ms: i64,
    ) -> Result<usize> {
        dispatch!(
            self,
            expand_automation_notification_intent(dedupe_key, now_ms)
        )
    }

    pub async fn due_automation_notification_deliveries(
        &self,
        now_ms: i64,
        limit: i64,
    ) -> Result<Vec<AutomationNotificationDeliveryRecord>> {
        dispatch!(self, due_automation_notification_deliveries(now_ms, limit))
    }

    pub async fn fetch_eligible_automation_delivery_target(
        &self,
        dedupe_key: &str,
        run_id: &str,
        endpoint_sha256: &str,
        expected_generation: i64,
        category: &str,
        now_ms: i64,
    ) -> Result<Option<EligiblePushDeliveryTarget>> {
        dispatch!(
            self,
            fetch_eligible_automation_delivery_target(
                dedupe_key,
                run_id,
                endpoint_sha256,
                expected_generation,
                category,
                now_ms
            )
        )
    }

    pub async fn finish_automation_notification_delivery(
        &self,
        dedupe_key: &str,
        endpoint_sha256: &str,
        state: &str,
    ) -> Result<()> {
        dispatch!(
            self,
            finish_automation_notification_delivery(dedupe_key, endpoint_sha256, state)
        )
    }

    pub async fn retry_automation_notification_delivery(
        &self,
        dedupe_key: &str,
        endpoint_sha256: &str,
        attempts: i64,
        next_attempt_at_ms: i64,
    ) -> Result<()> {
        dispatch!(
            self,
            retry_automation_notification_delivery(
                dedupe_key,
                endpoint_sha256,
                attempts,
                next_attempt_at_ms
            )
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_automation_push_settings(
        &self,
        endpoint_sha256: &str,
        owner_user_id: &str,
        advertised_max_payload_version: Option<i64>,
        completed: Option<bool>,
        needs_attention: Option<bool>,
        failed: Option<bool>,
        now_ms: i64,
    ) -> Result<i64> {
        let guard = self.portolan.admit().await?;
        let result = dispatch!(
            self,
            upsert_automation_push_settings(
                endpoint_sha256,
                owner_user_id,
                advertised_max_payload_version,
                completed,
                needs_attention,
                failed,
                now_ms,
                guard.enabled,
                None
            )
        );
        if guard.enabled {
            self.portolan.notify.notify_one();
        }
        result
    }
}

type AdmissionCheck = std::sync::Arc<dyn Fn(&str, &str) -> bool + Send + Sync>;
#[derive(Clone, Default)]
pub(super) struct RuntimePolicy(Option<AdmissionCheck>);
impl RuntimePolicy {
    fn allows(&self, provider: &str, machine: &str) -> bool {
        self.0.as_ref().map_or_else(
            || {
                !matches!(
                    provider,
                    "claude-code"
                        | "claude-code.anthropic"
                        | "matrix-pi-anthropic"
                        | "matrix-pi.anthropic"
                        | "antigravity"
                )
            },
            |check| check(provider, machine),
        )
    }
}
impl Store {
    /// Attach the same host-owned placement predicate used for interactive launches.
    #[must_use]
    pub fn with_automation_runtime_policy(
        mut self,
        check: impl Fn(&str, &str) -> bool + Send + Sync + 'static,
    ) -> Self {
        let policy = RuntimePolicy(Some(std::sync::Arc::new(check)));
        match &mut self.backend {
            StorageBackend::Postgres(db) => db.runtime_policy = policy,
            StorageBackend::Sqlite(db) => db.runtime_policy = policy,
        }
        self
    }
}
