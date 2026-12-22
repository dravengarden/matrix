//! What automations still have in this Store: their types and grants, the push
//! settings of browsers, and the rows of earlier releases for the import. The
//! automations themselves are actors (`docs/automations.md` §5).

mod binding;
pub use binding::{
    BindingCopy, PRIVATE_REVISIONS, bind, check_grant, refuse, refused as binding_refused,
};
#[cfg(any(test, feature = "test-support"))]
#[allow(clippy::unwrap_used)]
pub mod fixtures;
mod import;
pub use import::LegacyAutomation;
mod push;
pub mod types;

use anyhow::Result;

use super::{StorageBackend, Store};
pub use types::{
    AdmissionLimits, AdmitManualRunInput, AdmitRunOutcome, AdvanceScheduleNeutralInput,
    ApprovalChallengeRecord, ApprovalStatus, AutomationMachineFenceRecord,
    AutomationNotificationPrefsRecord, AutomationRecord, AutomationRevisionRecord,
    AutomationRunRecord, AutomationState, BindRunLaunchInput, CallerMachinePlacement,
    ChallengeAction, ChallengeKind, ClaimScheduledSlotInput, ConsumeChallengeInput,
    CreateChallengeInput, EligiblePushDeliveryTarget, MarkSeenOutcome, OperationReceiptRecord,
    RecordRunReportInput, RunState, SettleRunInput, SettleRunResult, StageRevisionInput,
    StageRevisionResult, StateDisposition, TriageRunItem, TriggerSource,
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
    pub async fn automation_push_targets(
        &self,
        owner: &str,
        category: &str,
    ) -> Result<Vec<(String, i64)>> {
        dispatch!(self, automation_push_targets(owner, category))
    }

    pub async fn fetch_eligible_automation_delivery_target(
        &self,
        owner: &str,
        endpoint_sha256: &str,
        expected_generation: i64,
        category: &str,
    ) -> Result<Option<EligiblePushDeliveryTarget>> {
        dispatch!(
            self,
            fetch_eligible_automation_delivery_target(
                owner,
                endpoint_sha256,
                expected_generation,
                category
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
        self.0.as_ref().map_or(
            !matches!(
                provider,
                "claude-code"
                    | "claude-code.anthropic"
                    | "matrix-pi-anthropic"
                    | "matrix-pi.anthropic"
                    | "antigravity"
            ),
            |check| check(provider, machine),
        )
    }
}
impl Store {
    /// Whether the host lets an automation run `provider` on `machine`.
    #[must_use]
    pub fn automation_placed(&self, provider: &str, machine: &str) -> bool {
        match &self.backend {
            StorageBackend::Postgres(db) => db.runtime_policy.allows(provider, machine),
            StorageBackend::Sqlite(db) => db.runtime_policy.allows(provider, machine),
        }
    }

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
