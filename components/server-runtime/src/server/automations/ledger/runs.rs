//! Runs of automations, and the schedule that starts them.
use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};

use super::{ActorState, Ledger, RunBody, slot};
use crate::model::short_id::mint_l;
use crate::store::automations::{
    AdmissionLimits, AdmitManualRunInput, AdmitRunOutcome, AdvanceScheduleNeutralInput,
    AutomationMachineFenceRecord, AutomationRecord, AutomationRunRecord, AutomationState,
    BindRunLaunchInput, CallerMachinePlacement, ClaimScheduledSlotInput, MarkSeenOutcome,
    RecordRunReportInput, RunState, SettleRunInput, SettleRunResult, TriageRunItem, refuse,
};

/// A run in one of these states uses one of the host's run slots.
const fn occupies(state: RunState) -> bool {
    state.is_primary_active()
        && !matches!(state, RunState::DeferredQuota | RunState::DeferredCapacity)
}

/// The kind of a run's lease on its session.
const RUN: &str = "automation_run";

fn at_most(limit: i64) -> usize {
    usize::try_from(limit.clamp(1, 200)).unwrap_or(200)
}

fn place(caller: Option<&CallerMachinePlacement>) -> Value {
    caller.map_or(Value::Null, |caller| {
        json!({
            "execution_machine_id": caller.execution_machine_id,
            "runtime_machine_id": caller.runtime_machine_id,
        })
    })
}

impl Ledger {
    async fn with_text(&self, mut run: AutomationRunRecord) -> Result<AutomationRunRecord> {
        // Only a session can have reported anything.
        if run.session_id.is_some()
            && let Some(body) = self.body::<RunBody>(&run.id).await?
        {
            run.summary_md = body.summary_md;
            run.outcome_json = body.outcome_json;
            run.artifacts_json = body.artifacts_json;
            run.usage_json = body.usage_json;
        }
        Ok(run)
    }

    async fn find_run(&self, id: &str) -> Result<Option<(ActorState, AutomationRunRecord)>> {
        let found = self.all().await?.into_iter().find_map(|state| {
            let run = state.run(id).cloned()?;
            Some((state, run))
        });
        Ok(found)
    }

    pub async fn get_automation_run(&self, id: &str) -> Result<Option<AutomationRunRecord>> {
        if let Some((_, run)) = self.find_run(id).await? {
            return self.with_text(run).await.map(Some);
        }
        let Some(mut body) = self.body::<RunBody>(id).await? else {
            return Ok(None);
        };
        let Some(run) = body.run.take() else {
            return Ok(None);
        };
        self.with_text(run).await.map(Some)
    }

    pub async fn get_automation_run_by_session(
        &self,
        session: &str,
    ) -> Result<Option<AutomationRunRecord>> {
        let states = self.all().await?;
        let mut runs = states.into_iter().flat_map(|state| state.runs);
        let run = runs.find(|run| run.session_id.as_deref() == Some(session));
        match run {
            Some(run) => self.with_text(run).await.map(Some),
            None => Ok(None),
        }
    }

    /// The newest runs first. An automation keeps its last 100 ended runs.
    pub async fn list_automation_runs(
        &self,
        automation: &str,
        limit: i64,
    ) -> Result<Vec<AutomationRunRecord>> {
        let state = self.state(automation).await?;
        let mut runs = state.map(|state| state.runs).unwrap_or_default();
        runs.sort_by_key(|run| std::cmp::Reverse(run.created_at_ms));
        runs.truncate(at_most(limit));
        let mut found = Vec::with_capacity(runs.len());
        for run in runs {
            found.push(self.with_text(run).await?);
        }
        Ok(found)
    }

    pub async fn list_automation_triage_runs(
        &self,
        owner: &str,
        unread_only: bool,
        limit: i64,
    ) -> Result<Vec<TriageRunItem>> {
        let mut found = Vec::new();
        for state in self.all().await? {
            if !state.owned_by(owner) {
                continue;
            }
            let automation = state.automation;
            let wanted = |run: &AutomationRunRecord| {
                run.state.is_triage_worthy() && !(unread_only && run.seen_at_ms.is_some())
            };
            found.extend(
                state
                    .runs
                    .into_iter()
                    .filter(wanted)
                    .map(|run| TriageRunItem {
                        run,
                        automation_slug: automation.slug.clone(),
                        automation_title: automation.title.clone(),
                        automation_state: automation.state,
                    }),
            );
        }
        found.sort_by_key(|item| {
            std::cmp::Reverse(item.run.finished_at_ms.unwrap_or(item.run.created_at_ms))
        });
        found.truncate(at_most(limit));
        for item in &mut found {
            item.run = self.with_text(item.run.clone()).await?;
        }
        Ok(found)
    }

    /// Whether a run still holds the grant it was admitted with.
    async fn run_grant(&self, state: &ActorState, run: &AutomationRunRecord) -> Result<()> {
        let revision = self.granted(state, &run.revision_id).await?;
        let same = revision.owner_user_id == run.owner_user_id
            && revision.provider_account_id.as_deref().unwrap_or("") == run.provider_account_id
            && revision.execution_machine_id == run.execution_machine_id
            && revision.runtime_machine_id == run.runtime_machine_id;
        same.then_some(())
            .ok_or_else(|| refuse("run placement mismatch"))
    }

    /// Runs that `wanted` accepts and that still hold their grant.
    async fn granted_runs(
        &self,
        wanted: impl Fn(&AutomationRunRecord) -> bool,
        order: impl Fn(&AutomationRunRecord) -> i64,
        limit: usize,
    ) -> Result<Vec<AutomationRunRecord>> {
        let states = self.all().await?;
        let runs = states
            .iter()
            .flat_map(|state| state.runs.iter().map(move |r| (state, r)));
        let mut runs: Vec<_> = runs.filter(|(_, run)| wanted(run)).collect();
        runs.sort_by_key(|(_, run)| (order(run), run.id.clone()));
        let mut found = Vec::new();
        for (state, run) in runs {
            // A run that is being stopped or settled needs no grant for it.
            if matches!(run.state, RunState::Stopping | RunState::Settling)
                || Self::holds(&run.revision_id, self.run_grant(state, run).await)?
            {
                found.push(self.with_text(run.clone()).await?);
            }
            if found.len() == limit {
                break;
            }
        }
        Ok(found)
    }

    pub async fn list_admitted_automation_runs(
        &self,
        limit: i64,
    ) -> Result<Vec<AutomationRunRecord>> {
        let admitted = |run: &AutomationRunRecord| run.state == RunState::Admitted;
        self.granted_runs(admitted, |run| run.created_at_ms, at_most(limit))
            .await
    }

    pub async fn list_stopping_automation_runs(
        &self,
        limit: i64,
    ) -> Result<Vec<AutomationRunRecord>> {
        let stopping = |run: &AutomationRunRecord| run.state == RunState::Stopping;
        self.granted_runs(stopping, |run| run.updated_at_ms, at_most(limit))
            .await
    }

    pub async fn due_deferred_automation_runs(
        &self,
        now_ms: i64,
        limit: i64,
    ) -> Result<Vec<AutomationRunRecord>> {
        let due = |run: &AutomationRunRecord| {
            matches!(
                run.state,
                RunState::DeferredQuota | RunState::DeferredCapacity
            ) && run.deferred_until_ms.is_some_and(|at| at <= now_ms)
        };
        let order = |run: &AutomationRunRecord| run.deferred_until_ms.unwrap_or_default();
        self.granted_runs(due, order, at_most(limit)).await
    }

    pub async fn active_automation_runs_for_recovery(&self) -> Result<Vec<AutomationRunRecord>> {
        let started = |run: &AutomationRunRecord| run.state.has_started_execution();
        self.granted_runs(started, |run| run.created_at_ms, usize::MAX)
            .await
    }

    pub async fn list_pending_automation_fences(
        &self,
        machine: Option<&str>,
        limit: i64,
    ) -> Result<Vec<AutomationMachineFenceRecord>> {
        let states = self.all().await?.into_iter();
        let mut fences: Vec<_> = states
            .flat_map(|state| state.fences)
            .filter(|fence| machine.is_none_or(|id| id == fence.machine_id))
            .map(|fence| AutomationMachineFenceRecord {
                run_id: fence.run_id,
                machine_id: fence.machine_id,
                fence_kind: "stop_run".into(),
                state: "pending".into(),
                created_at_ms: fence.created_at_ms,
                updated_at_ms: fence.updated_at_ms,
            })
            .collect();
        fences.sort_by_key(|fence| fence.created_at_ms);
        fences.truncate(at_most(limit));
        Ok(fences)
    }

    /// Active automations whose slot is due and whose revision may run.
    pub async fn due_automations(&self, now_ms: i64, limit: i64) -> Result<Vec<AutomationRecord>> {
        let mut due = self.all().await?;
        due.retain(|state| {
            let automation = &state.automation;
            automation.state == AutomationState::Active
                && !automation.circuit_open_latched
                && automation.next_due_at_ms.is_some_and(|at| at <= now_ms)
        });
        due.sort_by_key(|state| (state.automation.next_due_at_ms, state.automation.id.clone()));
        let mut found = Vec::new();
        for state in due {
            let Some(id) = &state.automation.active_revision_id else {
                continue;
            };
            if Self::holds(id, self.granted(&state, id).await)? {
                found.push(state.automation);
            }
            if found.len() == at_most(limit) {
                break;
            }
        }
        Ok(found)
    }

    /// The runs of other automations, which count towards the same limits.
    async fn capacity(
        &self,
        automation: &str,
        account: &str,
        limits: AdmissionLimits,
    ) -> Result<Value> {
        let mut all = self.all().await?;
        all.retain(|state| state.automation.id != automation);
        let runs = all.iter().flat_map(|state| &state.runs);
        let busy: Vec<_> = runs.filter(|run| occupies(run.state)).collect();
        let same = busy.iter().filter(|run| run.provider_account_id == account);
        Ok(json!({
            "other_runs": busy.len(),
            "other_account_runs": if account.is_empty() { 0 } else { same.count() },
            "max_runs": limits.max_concurrent_runs,
            "max_account_runs": limits.max_concurrent_per_account,
        }))
    }

    /// What the Pack did with a request for a run.
    pub(super) async fn admitted(
        &self,
        state: &ActorState,
        mut value: Value,
    ) -> Result<AdmitRunOutcome> {
        if let Some(id) = value["run_id"].as_str() {
            let run = match state.run(id) {
                Some(run) => Some(run.clone()),
                None => self.get_automation_run(id).await?,
            };
            value["run"] = json!(run.context("run_not_found")?);
        }
        Ok(serde_json::from_value(value)?)
    }

    pub async fn advance_automation_schedule_neutral(
        &self,
        input: &AdvanceScheduleNeutralInput,
    ) -> Result<bool> {
        let state = self.require(&input.automation_id).await?;
        self.granted(&state, &input.expected_revision_id).await?;
        let last = (input.last_scheduled_slot_ms, input.expected_next_due_at_ms);
        let turn = json!({
            "type": "slot", "claim": false,
            "run_id": "", "overlap_policy": "skip", "capacity": null,
            "expected_revision_id": input.expected_revision_id,
            "expected_pause_epoch": input.expected_pause_epoch,
            "expected": slot(Some((input.expected_next_slot_at_ms, input.expected_next_due_at_ms))),
            "nominal": slot(Some(last)),
            "next": slot(input.next_slot_at_ms.zip(input.next_due_at_ms)),
            "next_on_skip": null,
            "now_ms": input.now_ms,
        });
        let (_, value) = self.commit(&input.automation_id, turn).await?;
        Ok(value["outcome"] == "advanced")
    }

    pub async fn claim_scheduled_automation_slot(
        &self,
        input: &ClaimScheduledSlotInput,
    ) -> Result<AdmitRunOutcome> {
        let _held = self.lock().await;
        let id = &input.automation_id;
        let Some(state) = self.state(id).await? else {
            return Ok(not_found());
        };
        let revision = self.granted(&state, &input.expected_revision_id).await?;
        let account = revision.provider_account_id.as_deref().unwrap_or("");
        let turn = json!({
            "type": "slot", "claim": true,
            "run_id": mint_l("arun"), "overlap_policy": input.overlap_policy,
            "capacity": self.capacity(id, account, input.limits).await?,
            "expected_revision_id": input.expected_revision_id,
            "expected_pause_epoch": input.expected_pause_epoch,
            "expected": slot(Some((input.expected_next_slot_at_ms, input.expected_next_due_at_ms))),
            "nominal": slot(Some((input.nominal_slot_ms, input.due_at_ms))),
            "next": slot(input.next_slot_at_ms.zip(input.next_due_at_ms)),
            "next_on_skip": slot(input.next_slot_on_skip),
            "now_ms": input.now_ms,
        });
        let (state, value) = self.commit(id, turn).await?;
        self.admitted(&state, value).await
    }

    pub async fn admit_manual_automation_run(
        &self,
        input: &AdmitManualRunInput,
    ) -> Result<AdmitRunOutcome> {
        let _held = self.lock().await;
        let (owner, operation) = (&input.owner_user_id, &input.operation_id);
        if let Some((state, receipt)) = self.replay(owner, operation, &input.request_hash).await? {
            let outcome = self.admitted(&state, receipt.value).await?;
            return Ok(AdmitRunOutcome::Replayed {
                response_json: serde_json::to_string(&outcome)?,
            });
        }
        let id = &input.automation_id;
        let state = self.state(id).await?.filter(|state| state.owned_by(owner));
        let Some(state) = state else {
            return Ok(not_found());
        };
        let mut account = String::new();
        // The Pack answers for an automation that cannot run at all.
        if let Some(active) = &state.automation.active_revision_id
            && state.automation.state == AutomationState::Active
        {
            let revision = self.granted(&state, active).await?;
            account = revision.provider_account_id.unwrap_or_default();
        }
        let turn = json!({
            "type": "run_now", "run_id": mint_l("arun"),
            "caller": place(input.caller_placement.as_ref()),
            "min_interval_ms": input.limits.manual_run_min_interval_ms,
            "overlap_policy": input.overlap_policy,
            "capacity": self.capacity(id, &account, input.limits).await?,
            "operation_id": operation, "request_hash": input.request_hash,
            "now_ms": input.now_ms,
        });
        let (state, value) = self.commit(id, turn).await?;
        self.admitted(&state, value).await
    }

    pub async fn pause_automation(
        &self,
        owner: &str,
        id: &str,
        caller: Option<&CallerMachinePlacement>,
        operation: &str,
        request_hash: &str,
        now_ms: i64,
    ) -> Result<(AutomationRecord, bool)> {
        let _held = self.lock().await;
        if let Some((state, _)) = self.replay(owner, operation, request_hash).await? {
            return Ok((state.automation, true));
        }
        let state = self.require(id).await?;
        ensure!(state.owned_by(owner), "automation_not_found");
        let turn = json!({
            "type": "pause", "caller": place(caller), "operation_id": operation,
            "request_hash": request_hash, "now_ms": now_ms,
        });
        Ok((self.commit(id, turn).await?.0.automation, false))
    }

    /// Commit an input about one run. None if there is no such run.
    async fn on_run(&self, run: &str, turn: Value) -> Result<Option<(ActorState, Value)>> {
        let Some((state, _)) = self.find_run(run).await? else {
            return Ok(None);
        };
        self.commit(&state.automation.id, turn).await.map(Some)
    }

    async fn change_run(&self, run: &str, turn: Value) -> Result<bool> {
        let done = self.on_run(run, turn).await?;
        Ok(done.is_some_and(|(_, value)| value == true))
    }

    /// Ask for a run's slot under the limits: `turn` is "readmit" or "claim".
    async fn take_capacity(
        &self,
        id: &str,
        mut turn: Value,
        limits: AdmissionLimits,
    ) -> Result<Option<AutomationRunRecord>> {
        let _held = self.lock().await;
        let Some((state, run)) = self.find_run(id).await? else {
            return Ok(None);
        };
        self.run_grant(&state, &run).await?;
        let automation = &state.automation.id;
        turn["run_id"] = json!(id);
        turn["capacity"] = self
            .capacity(automation, &run.provider_account_id, limits)
            .await?;
        let (state, value) = self.commit(automation, turn).await?;
        Ok(state.run(id).filter(|_| value == true).cloned())
    }

    pub async fn re_admit_deferred_automation_run(
        &self,
        run: &str,
        limits: AdmissionLimits,
        next_backoff_ms: i64,
        now_ms: i64,
    ) -> Result<Option<AutomationRunRecord>> {
        let turn = json!({"type": "readmit", "backoff_ms": next_backoff_ms, "now_ms": now_ms});
        self.take_capacity(run, turn, limits).await
    }

    /// Take an admitted run for its preparation.
    pub async fn claim_admitted_run_for_dispatch(
        &self,
        run: &str,
        limits: AdmissionLimits,
        now_ms: i64,
    ) -> Result<Option<AutomationRunRecord>> {
        let turn = json!({"type": "claim", "now_ms": now_ms});
        self.take_capacity(run, turn, limits).await
    }

    /// Ask for the prepared run's prompt, which `effects` sends once.
    pub async fn start_automation_run(&self, run: &str, now_ms: i64) -> Result<bool> {
        let turn = json!({"type": "start", "run_id": run, "now_ms": now_ms});
        self.change_run(run, turn).await
    }

    pub async fn confirm_automation_fence(&self, run: &str, now_ms: i64) -> Result<bool> {
        for state in self.all().await? {
            if state.fences.iter().any(|fence| fence.run_id == run) {
                let turn = json!({"type": "fence_confirmed", "run_id": run, "now_ms": now_ms});
                let (_, value) = self.commit(&state.automation.id, turn).await?;
                return Ok(value == true);
            }
        }
        Ok(false)
    }

    /// The run ended; only its checkpoint and result are left to record.
    pub async fn mark_automation_run_settling(
        &self,
        run: &str,
        from: &[RunState],
        now_ms: i64,
    ) -> Result<bool> {
        let turn = json!({"type": "settling", "run_id": run, "from": from, "now_ms": now_ms});
        self.change_run(run, turn).await
    }

    pub async fn defer_automation_run(
        &self,
        run: &str,
        state: RunState,
        until_ms: i64,
        expires_at_ms: i64,
        reason: &str,
        now_ms: i64,
    ) -> Result<bool> {
        let turn = json!({
            "type": "defer", "run_id": run, "state": state, "until_ms": until_ms,
            "expires_at_ms": expires_at_ms, "reason": reason, "now_ms": now_ms,
        });
        self.change_run(run, turn).await
    }

    pub async fn request_stop_automation_run(
        &self,
        run: &str,
        reason: &str,
        now_ms: i64,
    ) -> Result<bool> {
        let turn = json!({"type": "stop", "run_id": run, "reason": reason, "now_ms": now_ms});
        self.change_run(run, turn).await
    }

    /// The unfinished runs, and only they, hold their session.
    pub(super) async fn reset_leases(&self) -> Result<()> {
        let states = self.all().await?.into_iter();
        let runs = states.flat_map(|state| state.runs);
        let held: Vec<_> = runs
            .filter(|run| run.state.has_started_execution())
            .filter_map(|run| Some((run.session_id?, run.id)))
            .collect();
        self.store.reset_work_leases(RUN, &held).await
    }

    /// Let go of a session unless its run is still unfinished. If this fails,
    /// the session stays held until the next start.
    async fn end_lease(&self, session: &str, id: &str) {
        let ended = async {
            let run = self.find_run(id).await?.map(|(_, run)| run);
            let held = run.is_some_and(|run| {
                run.state.has_started_execution() && run.session_id.as_deref() == Some(session)
            });
            if !held {
                self.store.end_work_lease(session, RUN, id).await?;
            }
            anyhow::Ok(())
        };
        if let Err(error) = ended.await {
            tracing::warn!(run = %id, %session, %error, "the session of an ended run stays held");
        }
    }

    /// The run gets its session, which it holds from before until it has ended.
    pub async fn bind_automation_run_launch(&self, input: &BindRunLaunchInput<'_>) -> Result<bool> {
        let (session, run) = (input.session_id, input.run_id);
        if !self.store.take_work_lease(session, RUN, run).await? {
            return Ok(false);
        }
        let turn = json!({
            "type": "bind", "run_id": input.run_id,
            "expected_pause_epoch": input.expected_pause_epoch,
            "session_id": input.session_id,
            "turn_id": input.turn_id,
            "worker_epoch": input.worker_epoch,
            "command_id": input.command_id,
            "provider_generation_digest": input.provider_generation_digest,
            "target_executor_digest": input.target_executor_digest,
            "workspace_incarnation_id": input.workspace_incarnation_id,
            "base_state_version": input.base_state_version,
            "now_ms": input.now_ms,
        });
        let bound = self.change_run(run, turn).await?;
        if !bound {
            self.end_lease(session, run).await;
        }
        Ok(bound)
    }

    pub async fn record_automation_run_report(
        &self,
        input: &RecordRunReportInput<'_>,
    ) -> Result<bool> {
        for (field, text) in [
            ("headline", Some(input.headline)),
            ("outcome_json", Some(input.outcome_json)),
            ("summary_md", input.summary_md),
        ] {
            let clean = text.is_none_or(|text| !text.contains('\0'));
            ensure!(clean, "NUL byte in {field}");
        }
        let run = self.get_automation_run(input.run_id).await?;
        let reporting = run.filter(|run| {
            run.active_turn_id.as_deref() == Some(input.turn_id)
                && matches!(
                    run.state,
                    RunState::Running | RunState::AwaitingInput | RunState::Settling
                )
        });
        let Some(run) = reporting else {
            return Ok(false);
        };
        let body = RunBody {
            summary_md: input.summary_md.map(str::to_owned),
            outcome_json: Some(input.outcome_json.to_owned()),
            artifacts_json: input.artifacts_json.map(str::to_owned),
            usage_json: run.usage_json,
            run: None,
        };
        self.put_body(input.run_id, body).await?;
        let turn = json!({
            "type": "report", "run_id": input.run_id, "turn_id": input.turn_id,
            "headline": input.headline, "now_ms": input.now_ms,
        });
        self.change_run(input.run_id, turn).await
    }

    /// The turn tried to report but its report was malformed. The run then
    /// fails instead of taking the outcome for a turn without a report.
    pub async fn mark_automation_run_malformed_outcome(
        &self,
        run: &str,
        turn_id: &str,
        detail: &str,
        now_ms: i64,
    ) -> Result<bool> {
        let detail: String = detail.chars().filter(|c| *c != '\0').take(512).collect();
        let turn = json!({
            "type": "malformed", "run_id": run, "turn_id": turn_id, "detail": detail,
            "now_ms": now_ms,
        });
        self.change_run(run, turn).await
    }

    pub async fn mark_automation_run_seen(
        &self,
        owner: &str,
        automation: &str,
        run: &str,
        now_ms: i64,
    ) -> Result<MarkSeenOutcome> {
        let state = self.state(automation).await?;
        let state = state.filter(|state| state.owned_by(owner));
        if state.is_none_or(|state| state.run(run).is_none()) {
            return Ok(MarkSeenOutcome::NotFound);
        }
        let turn = json!({"type": "seen", "run_id": run, "now_ms": now_ms});
        let (_, value) = self.commit(automation, turn).await?;
        Ok(match value.as_str() {
            Some("marked") => MarkSeenOutcome::Marked,
            Some("already_seen") => MarkSeenOutcome::AlreadySeen,
            _ => MarkSeenOutcome::NotTerminal,
        })
    }

    pub async fn settle_automation_run_terminal(
        &self,
        input: &SettleRunInput,
    ) -> Result<SettleRunResult> {
        let id = &input.run_id;
        ensure!(
            input.terminal_state.is_terminal(),
            "terminal_state must be a terminal RunState"
        );
        let run = self
            .get_automation_run(id)
            .await?
            .context("run_not_found")?;
        if run.state.is_terminal() {
            if let Some(session) = &run.session_id {
                self.end_lease(session, id).await;
            }
            return Ok(SettleRunResult {
                settled: false,
                run,
                circuit_opened: false,
                promoted_followup_run_id: None,
            });
        }
        let text = |new: &Option<String>, old: Option<String>| new.clone().or(old);
        let mut body = RunBody {
            summary_md: text(&input.summary_md, run.summary_md),
            outcome_json: text(&input.outcome_json, run.outcome_json),
            artifacts_json: text(&input.artifacts_json, run.artifacts_json),
            usage_json: text(&input.usage_json, run.usage_json),
            run: None,
        };
        if run.session_id.is_some() {
            self.put_body(id, &body).await?;
        }
        let turn = json!({
            "type": "settle", "run_id": id, "state": input.terminal_state,
            "max_consecutive_failures": input.max_consecutive_failures,
            "headline": input.headline,
            "unstructured": input.unstructured,
            "error_code": input.error_code,
            "error_detail": input.error_detail,
            "committed_state_version": input.committed_state_version,
            "state_digest": input.state_digest,
            "state_disposition": input.state_disposition,
            "notify_category": input.notify_category,
            "notify_expires_at_ms": input.notify_expires_at_ms,
            "next": slot(input.next_slot_after_completion),
            "update_schedule_anchor": input.update_schedule_anchor,
            "now_ms": input.now_ms,
        });
        let (state, value) = self.commit(&run.automation_id, turn).await?;
        let run = state.run(id).cloned().context("run_not_found")?;
        if value["settled"] == true {
            body.run = Some(run.clone());
            self.put_body(id, &body).await?;
        }
        if let Some(session) = &run.session_id {
            self.end_lease(session, id).await;
        }
        Ok(SettleRunResult {
            settled: value["settled"] == true,
            run: self.with_text(run).await?,
            circuit_opened: value["circuit_opened"] == true,
            promoted_followup_run_id: value["promoted_followup_run_id"]
                .as_str()
                .map(str::to_owned),
        })
    }
}

fn not_found() -> AdmitRunOutcome {
    AdmitRunOutcome::NotRunnable {
        reason: "automation_not_found".into(),
    }
}
