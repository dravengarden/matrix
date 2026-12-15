//! Output boundary for one ACP worker.
//!
//! A detached worker implements this contract by emitting versioned runtime
//! frames, keeping ACP's connection/futures out of the Cowboy control plane.

use crate::agent_model::{Event, SessionUsage, Status};

pub trait AgentSink: Send + Sync + 'static {
    fn btw_capabilities(
        &self,
        _session: &str,
        _caps: Option<crate::runtime_wire::BtwCapabilities>,
    ) {
    }
    fn btw_event(
        &self,
        _session: &str,
        _request: &str,
        _conversation: &str,
        _event: crate::runtime_wire::BtwEventPayload,
    ) {
    }
    fn delivery_target_is_current(
        &self,
        _session_id: &str,
        _target: &crate::send_delivery::DeliveryTarget,
    ) -> bool {
        false
    }
    /// Coalesced 1-slot wrap-up hint channel for verified P2 Antigravity workers.
    fn wrap_up_hint_slot(
        &self,
        _session_id: &str,
    ) -> Option<std::sync::Arc<crate::acp_wrap_up::WrapUpHintSlot>> {
        None
    }
    /// Whether this worker's broker-verified signed launch satisfies P2 Antigravity requirements.
    fn raw_wrap_up_launch_eligible(&self, _session_id: &str) -> bool {
        false
    }
    /// Whether this worker's broker-verified signed launch satisfies Antigravity
    /// native mid-turn steering (`>= 0.2.79` with non-empty generation digest).
    fn raw_native_steering_launch_eligible(&self, _session_id: &str) -> bool {
        false
    }
    /// Whether `target` matches this worker's live active turn and wrap-up capability.
    fn wrap_up_target_matches(
        &self,
        _session_id: &str,
        _target: &crate::send_delivery::DeliveryTarget,
    ) -> bool {
        false
    }
    /// Record a validated proxy fallback `cowboy.uncertain_effect` into the
    /// worker's trusted ledger before `Event::TurnEnd` is published.
    fn record_proxy_uncertain_effect(&self, _session_id: &str, _method: &str) {}
    /// If the agent subprocess exited while a sandboxed prompt remained
    /// unanswered after bounded drain, durably hold the session uncertain.
    fn record_unconfirmed_exit_if_sandboxed(&self, _session_id: &str) {}
    /// Publish or clear the active Antigravity `(turn_id, attempt_nonce)` used
    /// to bind proxy-initiated post-edit diagnostic pulls to the exact live
    /// prompt attempt.
    fn set_active_turn_nonce(&self, _session_id: &str, _turn: Option<(String, String)>) {}
    /// Explicit execution hooks carry only local correlation, never prompt
    /// content or a Provider credential/environment binding.
    fn prompt_started(&self, _session_id: &str, _cmid: Option<&str>) {}
    fn prompt_completed(&self, _session_id: &str, _cmid: Option<&str>, _outcome: &str) {}
    /// Content-free diagnostic turn observation (e.g. Antigravity proxy metadata).
    fn record_prompt_observation(
        &self,
        _session_id: &str,
        _stop_reason: &str,
        _usage: Option<crate::agent_model::TurnUsage>,
        _meta: Option<&serde_json::Map<String, serde_json::Value>>,
    ) {
    }
    /// Read-only check of turn admission (workspace + uncertainty sequence)
    /// without mutating ledger state or emitting `TurnStarted`.
    fn check_turn_admission(
        &self,
        _session_id: &str,
        _acknowledged_uncertain_sequence: Option<u64>,
    ) -> Result<(), String> {
        Ok(())
    }
    /// Optional completion watch for a prior turn whose async execution-ledger
    /// settlement has not yet emitted `TurnEnded`.
    fn prior_turn_settlement(
        &self,
        _session_id: &str,
    ) -> Option<tokio::sync::watch::Receiver<bool>> {
        None
    }
    /// Retire an accepted prompt command that settled before `begin_turn`
    /// (for example, pre-start cancellation or configuration rejection).
    fn retire_unstarted_prompt(&self, _session_id: &str, _command_id: Option<&str>) {}
    /// Atomically open `turn_id` in the execution ledger and emit `TurnStarted`
    /// once `prompt_lock` is acquired and recycle checks pass.
    fn begin_turn(
        &self,
        _session_id: &str,
        _turn_id: &str,
        _command_id: &str,
        _acknowledged_uncertain_sequence: Option<u64>,
    ) -> Result<(), String> {
        Ok(())
    }
    /// Publish turn completion bound explicitly to `turn_id` rather than reading
    /// mutable shared snapshot state.
    fn end_turn(
        &self,
        session_id: &str,
        _turn_id: Option<&str>,
        usage: Option<crate::agent_model::TurnUsage>,
        stop_reason: String,
    ) {
        self.push(session_id, Event::TurnEnd { usage, stop_reason });
    }
    fn set_status(&self, session_id: &str, status: Status, detail: Option<String>);
    fn push(&self, session_id: &str, event: Event);
    fn push_tagged(&self, session_id: &str, event: Event, cmid: Option<String>);
    fn set_config_options(&self, session_id: &str, options: serde_json::Value);
    fn set_agent_session_id(&self, session_id: &str, agent_session_id: String);
    /// A thread created by `session/fork`, which already holds history and is
    /// resumable before its first prompt.
    fn set_forked_agent_session_id(&self, session_id: &str, agent_session_id: String) {
        self.set_agent_session_id(session_id, agent_session_id);
    }
    fn set_session_usage(&self, session_id: &str, usage: SessionUsage);
    /// One of a subagent's own ACP updates, offered for its observed full
    /// transcript (docs/subagents.md#observed-transcripts). Presentation
    /// only: it must never block, fail or change the agent; a sink that
    /// cannot take it now drops it and reports the gap later.
    fn observe_subagent(
        &self,
        _session_id: &str,
        _child_session_id: &str,
        _update: serde_json::Value,
    ) {
    }
    /// Live native background tasks that count as activity. A level, not an
    /// edge: every call replaces the previous count.
    fn set_background_tasks(&self, _session_id: &str, _count: u32) {}
    /// Receive both levels together for in-process projection. Count-only
    /// consumers can continue to implement `set_background_tasks`.
    fn observe_local_worker_background(&self, session_id: &str, legacy: u32, _pins: Option<u32>) {
        self.set_background_tasks(session_id, legacy);
    }
    fn set_worker_background_pins(&self, session_id: &str, legacy: u32, pins: Option<u32>) {
        self.observe_local_worker_background(session_id, legacy, pins);
    }
    /// The cycle the agent runs on its own with no Cowboy turn, or `None`
    /// when it ends. Current-turn delivery addresses exactly this cycle.
    fn report_worker_tasks(
        &self,
        _session_id: &str,
        _report: crate::runtime_wire::worker_task::Report,
    ) {
    }
    fn set_native_cycle(&self, _session_id: &str, _cycle_id: Option<&str>) {}
    /// The account-sandbox unit now running this session's Provider; part
    /// of the worker's launch record so teardown can confirm it gone.
    fn set_account_unit(
        &self,
        _session_id: &str,
        _unit: Option<crate::runtime_wire::AccountUnitHandle>,
    ) {
    }
    fn schedule_wakeup(&self, session_id: &str, delay_seconds: i64, prompt: String);
    fn session_is_system(&self, session_id: &str) -> bool;
    /// Immutable native profile, independent of the system-session UI flag.
    fn session_is_managed_read_only(&self, _session_id: &str) -> bool {
        false
    }
    /// A managed child accepts only the options its signed presets set, such
    /// as model and reasoning; mode and permission options stay fixed.
    fn managed_config_option_allowed(&self, _session_id: &str, _config_id: &str) -> bool {
        false
    }
    /// Native turn metadata for a managed child prompt. `Err` refuses the
    /// turn: a managed child never runs without its Machine-written round.
    fn managed_prompt_meta(
        &self,
        _session_id: &str,
    ) -> Result<Option<serde_json::Map<String, serde_json::Value>>, String> {
        Ok(None)
    }
    /// Completes once `managed_prompt_meta` can answer: a remote managed
    /// child reads its round from the execution target before its prompt.
    fn managed_round_fence(
        &self,
        _session_id: &str,
    ) -> Option<tokio::sync::watch::Receiver<Option<Result<(), String>>>> {
        None
    }
    fn broadcast_error(&self, session_id: Option<String>, message: String);
    fn requeue_prompt(
        &self,
        session_id: &str,
        text: String,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
    );
    /// Return an accepted prompt carrying its exact `WorkerCommand::Prompt`
    /// `command_id` so reverse-order salvage preserves each prompt's identity.
    fn requeue_prompt_with_command_id(
        &self,
        session_id: &str,
        text: String,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
        _command_id: Option<String>,
    ) {
        self.requeue_prompt(session_id, text, content, cmid);
    }
}

pub(crate) fn worker_background_pins_update(legacy: u32, pins: Option<u32>) -> serde_json::Value {
    let mut update = crate::runtime_wire::background_tasks_update(legacy);
    update["workerPins"] = serde_json::json!(pins);
    update
}
