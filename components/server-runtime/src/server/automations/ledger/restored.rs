//! After a restore of the ledger no automation runs until its owner resumes
//! it. A backup does not know what ran since, so its schedules and its waiting
//! runs may repeat work that was done. Automations made later run normally.
use std::collections::{BTreeMap, HashSet};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{ActorState, Ledger};
use crate::file_origin::DataFile;
use crate::store::automations::{AutomationState, RunState, SettleRunInput};

/// Why such an automation is paused. The hash of a request never looks like
/// this, so no other pause can claim it.
pub const REASON: &str = "restored from a backup";
/// The same for a run.
const CODE: &str = "restored_from_backup";
const RECORD: &str = "restore";

/// Kept in the ledger itself, so that a backup brings back an older one.
#[derive(Default, Serialize, Deserialize)]
struct Record {
    /// The last restore whose automations were paused.
    dealt_with: Option<i64>,
    /// The owners to tell, each with the number of automations.
    untold: BTreeMap<String, usize>,
}

/// A run that has not started and would start by itself.
const fn waits(state: RunState) -> bool {
    matches!(
        state,
        RunState::Admitted
            | RunState::DeferredQuota
            | RunState::DeferredCapacity
            | RunState::QueuedFollowup
    )
}

impl ActorState {
    /// Why the automation is paused, if not because somebody paused it.
    fn pause_reason(&self) -> Option<&'static str> {
        let last = self.receipts.iter().rev().find(|r| r.action == "pause")?;
        let paused = self.automation.state == AutomationState::Paused;
        (paused && last.request_hash == REASON).then_some(REASON)
    }
}

impl Ledger {
    /// Pause everything if the ledger was restored and that was not dealt with.
    /// Nothing runs yet. After a crash the next start does all of it again.
    pub(super) async fn pause_after_restore(&self, now_ms: i64) -> Result<()> {
        let origins = self.store.origins();
        let mut record: Record = self.body(RECORD).await?.unwrap_or_default();
        if !origins.restored_since(DataFile::Ledger, record.dealt_with) {
            return Ok(());
        }
        // Without one nobody could observe the file. Every start then pauses.
        let restore = origins.last_restore(DataFile::Ledger).flatten();
        let operation = format!("restore:{}", restore.unwrap_or_default());
        record.untold.clear();
        for state in self.all().await? {
            let id = state.automation.id;
            self.end_runs(&id, now_ms).await?;
            if state.automation.state == AutomationState::Active {
                let turn = json!({
                    "type": "pause", "caller": null, "operation_id": operation,
                    "request_hash": REASON, "now_ms": now_ms,
                });
                self.commit(&id, turn).await?;
            } else if restore.is_none()
                || state.receipts.iter().all(|r| r.operation_id != operation)
            {
                continue;
            }
            *record
                .untold
                .entry(state.automation.owner_user_id)
                .or_default() += 1;
        }
        let paused: usize = record.untold.values().sum();
        tracing::warn!(
            paused,
            "the ledger was restored; its automations are paused"
        );
        if restore.is_some() || paused > 0 {
            record.dealt_with = restore;
            self.put_body(RECORD, record).await?;
        }
        Ok(())
    }

    /// Settle the runs that wait as not run, and stop those that may live.
    async fn end_runs(&self, automation: &str, now_ms: i64) -> Result<()> {
        // The end of one run can admit the next one, so look again each time.
        // Each run is settled once: a second time would never end.
        let mut settled = HashSet::new();
        while let Some(run) = self
            .require(automation)
            .await?
            .runs
            .into_iter()
            .find(|run| waits(run.state))
        {
            ensure!(
                settled.insert(run.id.clone()),
                "a settled run still waits: {}",
                run.id
            );
            let not_run = SettleRunInput {
                run_id: run.id,
                terminal_state: RunState::Skipped,
                max_consecutive_failures: i64::MAX,
                headline: Some(format!("Not run: {REASON}")),
                summary_md: None,
                outcome_json: None,
                artifacts_json: None,
                unstructured: false,
                usage_json: None,
                error_code: Some(CODE.into()),
                error_detail: None,
                committed_state_version: None,
                state_digest: None,
                state_disposition: None,
                notify_category: None,
                notify_expires_at_ms: None,
                next_slot_after_completion: None,
                update_schedule_anchor: false,
                now_ms,
            };
            self.settle_automation_run_terminal(&not_run).await?;
        }
        for run in self.require(automation).await?.runs {
            if matches!(
                run.state,
                RunState::PreflightRunning
                    | RunState::SessionStarting
                    | RunState::Running
                    | RunState::AwaitingInput
            ) {
                self.request_stop_automation_run(&run.id, CODE, now_ms)
                    .await?;
            }
        }
        Ok(())
    }

    pub async fn pause_reason(&self, automation: &str) -> Result<Option<&'static str>> {
        let state = self.state(automation).await?;
        Ok(state.and_then(|state| state.pause_reason()))
    }

    /// The owners who do not know yet, each with the number of automations.
    pub async fn untold_of_restore(&self) -> Result<BTreeMap<String, usize>> {
        let record: Option<Record> = self.body(RECORD).await?;
        Ok(record.unwrap_or_default().untold)
    }

    pub async fn told_of_restore(&self) -> Result<()> {
        let mut record: Record = self.body(RECORD).await?.unwrap_or_default();
        record.untold.clear();
        self.put_body(RECORD, record).await
    }
}
