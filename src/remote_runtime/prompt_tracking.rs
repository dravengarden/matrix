//! Controller-held in-flight prompt registry and atomic durable salvage for
//! [`super::RemoteRuntime`] (R4-#8, R5-H1, R5-H2, R5-M7).
//!
//! Tracks exact `(command_id, turn_id, session_id, cmid, content, origin,
//! initiator, dispatch_boot_id, dispatch_epoch)` handed off by this Controller
//! BEFORE enqueueing into `pending`, committing the durable per-command record
//! and queue ownership transfer in one SQL transaction before `send_pending`
//! may transmit `CoreCommand::Prompt`.
//!
//! On `RuntimeEvent::UndeliveredPrompt`, `settle_undelivered_prompt` commits
//! receipt deduplication, tracked-prompt retirement, and queue insertion in
//! one atomic SQL transaction BEFORE `highwaters` advances and `Frame::Ack` is
//! sent, and releases only the matching dispatch epoch's in-flight guard.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::core::{PromptSalvageRequest, StoreAckRx, UndeliveredPromptSalvage};
use crate::prompt_origin::DeliveryOrigin;
use crate::runtime_wire::RuntimeEvent;
use crate::store::{
    InFlightPromptMutation, InFlightPromptOp, PersistedInFlightState,
    parse_persisted_in_flight_state, persisted_in_flight_key,
};

use super::Shared;

const MAX_IN_FLIGHT_PROMPTS: usize = 2048;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct InFlightPrompt {
    pub(super) session_id: String,
    pub(super) turn_id: String,
    pub(super) cmid: Option<String>,
    pub(super) content: Vec<serde_json::Value>,
    pub(super) origin: Option<DeliveryOrigin>,
    pub(super) initiator: Option<DeliveryOrigin>,
    /// Confirmed effective model captured at prompt dispatch for turn-bound
    /// 429 refusal attribution (`docs/antigravity-d3-background-commands.md` §7.2).
    pub(super) model: Option<String>,
    /// Controller boot identity that minted `dispatch_epoch` (R5-M7).
    #[serde(default)]
    pub(super) dispatch_boot_id: Option<String>,
    /// Exact `Session::in_flight_epoch` owned by this prompt dispatch (R5-M7).
    #[serde(default)]
    pub(super) dispatch_epoch: Option<u64>,
    /// The attempt of the session's actor that this is. See
    /// [`crate::core::attempt_cmid`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) actor_attempt: Option<String>,
}

impl InFlightPrompt {
    pub(super) fn matching_dispatch_epoch(&self, current_boot_id: &str) -> Option<u64> {
        (self.dispatch_boot_id.as_deref() == Some(current_boot_id))
            .then_some(self.dispatch_epoch)
            .flatten()
    }
}

pub(super) struct PendingUndeliveredPrompt {
    pub(super) session_id: String,
    pub(super) worker_epoch: String,
    pub(super) runtime_seq: u64,
    pub(super) command_id: String,
    pub(super) cmid: Option<String>,
    pub(super) content: Vec<serde_json::Value>,
    pub(super) error: String,
}

struct PendingPromptCommit {
    session_id: String,
    prompt_json: serde_json::Value,
    /// `Some(rx)` until `start_prompt_commit_waiter` spawns the waiter task;
    /// `None` while the waiter task is awaiting the store ACK (still gated!).
    rx: Option<StoreAckRx>,
}

#[derive(Default)]
pub(super) struct InFlightPrompts {
    entries: HashMap<String, InFlightPrompt>,
    order: VecDeque<String>,
    /// Commands whose durable `UpdatePendingInFlight(Upsert)` commit has not yet
    /// settled. `send_pending` refuses to transmit any command present here (R5-H2).
    pending_commits: HashMap<String, PendingPromptCommit>,
    /// Turn-bound confirmed effective model keyed by `(session_id, turn_id)`.
    /// Survives `user_message_chunk` echo so `TurnEnded` receives the exact
    /// model that ran the turn even if the user switched models mid-turn.
    turn_models: HashMap<(String, String), Option<String>>,
    turn_model_order: VecDeque<(String, String)>,
}

impl InFlightPrompts {
    pub(super) fn record(&mut self, command_id: String, entry: InFlightPrompt) {
        let turn_key = (entry.session_id.clone(), entry.turn_id.clone());
        if self.turn_models.contains_key(&turn_key) {
            self.turn_model_order.retain(|k| k != &turn_key);
        }
        while self.turn_model_order.len() >= MAX_IN_FLIGHT_PROMPTS {
            if let Some(oldest) = self.turn_model_order.pop_front() {
                self.turn_models.remove(&oldest);
            }
        }
        self.turn_model_order.push_back(turn_key.clone());
        self.turn_models.insert(turn_key, entry.model.clone());

        if self.entries.contains_key(&command_id) {
            self.order.retain(|id| id != &command_id);
        }
        while self.order.len() >= MAX_IN_FLIGHT_PROMPTS {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
        self.order.push_back(command_id.clone());
        self.entries.insert(command_id, entry);
    }

    /// A cold revival may configure the model after the Controller queues
    /// the prompt. Fill in missing attribution at the actual turn start,
    /// but never replace an already captured model with a later selection.
    fn confirm_started_model(&mut self, session: &str, turn: &str, model: String) {
        let key = (session.to_owned(), turn.to_owned());
        if let Some(value) = self.turn_models.get_mut(&key)
            && value.is_none()
        {
            *value = Some(model);
        }
    }

    pub(super) fn take_turn_model(&mut self, session_id: &str, turn_id: &str) -> Option<String> {
        let key = (session_id.to_owned(), turn_id.to_owned());
        self.turn_model_order.retain(|k| k != &key);
        self.turn_models.remove(&key).flatten()
    }

    pub(super) fn take_command(&mut self, command_id: &str) -> Option<InFlightPrompt> {
        self.pending_commits.remove(command_id);
        let entry = self.entries.remove(command_id)?;
        self.order.retain(|id| id != command_id);
        Some(entry)
    }

    pub(super) fn carries(&self, command_id: &str) -> bool {
        self.entries.contains_key(command_id)
    }

    pub(super) fn turn_cmid(&self, command: &str, session: &str, turn: &str) -> Option<String> {
        let entry = self.entries.get(command)?;
        if entry.session_id != session || entry.turn_id != turn {
            return None;
        }
        entry.cmid.clone()
    }

    pub(super) fn peek_matching(
        &self,
        command_id: &str,
        session_id: &str,
        cmid: Option<&str>,
    ) -> Option<InFlightPrompt> {
        self.entries
            .get(command_id)
            .filter(|entry| entry.session_id == session_id && entry.cmid.as_deref() == cmid)
            .cloned()
    }

    pub(super) fn retire_command(&mut self, command_id: &str) {
        let _ = self.take_command(command_id);
    }

    pub(super) fn retire_cmid(&mut self, session_id: &str, cmid: &str) {
        let matching_keys: Vec<String> = self
            .entries
            .iter()
            .filter(|(_, entry)| {
                entry.session_id == session_id && entry.cmid.as_deref() == Some(cmid)
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in matching_keys {
            self.entries.remove(&key);
            self.pending_commits.remove(&key);
            self.order.retain(|id| id != &key);
        }
    }

    pub(super) fn retire_turn(&mut self, session_id: &str, turn_id: &str) {
        let matching_keys: Vec<String> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.session_id == session_id && entry.turn_id == turn_id)
            .map(|(key, _)| key.clone())
            .collect();
        for key in matching_keys {
            self.entries.remove(&key);
            self.pending_commits.remove(&key);
            self.order.retain(|id| id != &key);
        }
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.pending_commits.clear();
        self.turn_models.clear();
        self.turn_model_order.clear();
    }
}

/// Confirmed effective model of `session_id` at prompt dispatch. Returns `None`
/// whenever a model switch is still in flight, unconfirmed, or disagrees
/// between durable preference and the agent's last reported options.
fn confirmed_dispatch_model(hub: &crate::core::Hub, session_id: &str) -> Option<String> {
    if hub.config_option_change_pending(session_id, "model") {
        return None;
    }
    let advertised = hub
        .persisted_config_options(session_id)
        .and_then(|options| {
            options
                .as_array()?
                .iter()
                .find(|opt| opt.get("id").and_then(serde_json::Value::as_str) == Some("model"))?
                .get("currentValue")?
                .as_str()
                .map(str::to_owned)
        })
        .filter(|m| !m.trim().is_empty());
    let preferred = hub
        .config_preferences(session_id)
        .and_then(|prefs| prefs.get("model")?.as_str().map(str::to_owned))
        .filter(|m| !m.trim().is_empty());
    match (advertised, preferred) {
        (Some(adv), Some(pref)) if adv == pref => Some(adv),
        (Some(adv), None) => Some(adv),
        _ => None,
    }
}

/// Non-owner provenance implied by a Controller-reserved `cmid` prefix, used
/// when a Controller-owned command's dispatch row was evicted from the bounded
/// in-memory Hub cache or when handling a post-restart fallback for a reserved
/// non-owner dispatch.
pub(super) fn reserved_origin_for_cmid(cmid: &str) -> Option<DeliveryOrigin> {
    if crate::agent_model::is_runtime_reserved_notice_cmid(cmid)
        || cmid.starts_with(crate::core::MANAGED_CALL_CMID_PREFIX)
    {
        Some(DeliveryOrigin::cowboy("managed_call"))
    } else if cmid.starts_with(crate::agent_model::PEER_NOTICE_PREFIX) {
        Some(DeliveryOrigin::cowboy("session_notice"))
    } else if cmid.starts_with("cowboy-superagent:") {
        Some(DeliveryOrigin::cowboy("superagent"))
    } else {
        None
    }
}

/// Build an [`InFlightPrompt`] from Hub provenance and dispatch epoch outside
/// runtime locks so callers can admit it durably BEFORE queueing into `pending`.
pub(super) fn prepare_sent_prompt(
    hub: &crate::core::Hub,
    session_id: &str,
    turn_id: &str,
    cmid: Option<&str>,
    content: &[serde_json::Value],
) -> InFlightPrompt {
    let (origin, initiator) = provenance_from_hub_or_reserved(hub, session_id, cmid);
    let model = confirmed_dispatch_model(hub, session_id);
    InFlightPrompt {
        session_id: session_id.to_owned(),
        turn_id: turn_id.to_owned(),
        cmid: cmid.map(str::to_owned),
        content: content.to_vec(),
        origin,
        initiator,
        model,
        dispatch_boot_id: Some(hub.boot_id().to_owned()),
        dispatch_epoch: hub.current_in_flight_epoch(session_id),
        actor_attempt: cmid.and_then(|cmid| hub.actor_attempt(session_id, cmid)),
    }
}

/// Atomically admit the durable per-command recovery record + queue ownership
/// transfer and arm the per-command send gate BEFORE `CoreCommand::Prompt` enters
/// `shared.pending` (R5-H2). Call [`start_prompt_commit_waiter`] immediately
/// after inserting the command into `shared.pending`.
pub(super) fn admit_and_track_prompt(
    shared: &Arc<Shared>,
    session_id: &str,
    command_id: &str,
    prompt: InFlightPrompt,
) -> std::result::Result<(), String> {
    if let Some(cmid) = &prompt.cmid
        && !(shared.hub).may_be_carried(session_id, cmid, command_id)
    {
        // A wait, so that the dispatcher reports no failure.
        return Err("Waiting for resources: the agent has this prompt already".to_owned());
    }
    let prompt_json = serde_json::to_value(&prompt)
        .map_err(|err| format!("failed to encode in-flight prompt: {err}"))?;
    let ack_rx = shared
        .hub
        .admit_durable_in_flight_prompt(session_id, command_id, prompt_json.clone())
        .map_err(str::to_owned)?;
    if let Some(cmid) = &prompt.cmid {
        (shared.hub).carry_actor_prompt(session_id, cmid, command_id);
    }
    let mut tracked = shared.in_flight_prompts.lock();
    tracked.record(command_id.to_owned(), prompt);
    if let Some(rx) = ack_rx {
        tracked.pending_commits.insert(
            command_id.to_owned(),
            PendingPromptCommit {
                session_id: session_id.to_owned(),
                prompt_json,
                rx: Some(rx),
            },
        );
    }
    drop(tracked);
    Ok(())
}

/// Spawn the background waiter for an admitted durable prompt commit if a Tokio
/// runtime is active and the waiter has not been spawned yet.
pub(super) fn start_prompt_commit_waiter(shared: &Arc<Shared>, command_id: &str) {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let taken = {
        let mut tracked = shared.in_flight_prompts.lock();
        tracked
            .pending_commits
            .get_mut(command_id)
            .and_then(|slot| {
                slot.rx
                    .take()
                    .map(|rx| (slot.session_id.clone(), slot.prompt_json.clone(), rx))
            })
    };
    let Some((session_id, prompt_json, rx)) = taken else {
        return;
    };
    let shared = Arc::clone(shared);
    let command_id = command_id.to_owned();
    handle.spawn(async move {
        let committed = matches!(rx.await, Ok(Ok(true)));
        if committed {
            shared.hub.mirror_in_flight_op_memory_only(
                &session_id,
                &InFlightPromptOp::Upsert {
                    command_id: command_id.clone(),
                    prompt: prompt_json,
                    update_pending_queue: false,
                },
            );
            shared
                .in_flight_prompts
                .lock()
                .pending_commits
                .remove(&command_id);
            let _ = shared.notify.send(());
            return;
        }
        // Durable commit failed: command was gated and NEVER transmitted on the wire.
        let removed_cmd = {
            let mut pending = shared.pending.lock();
            let removed = pending.remove(&command_id);
            if removed.is_some() {
                shared.sent.lock().remove(&command_id);
                shared.attempted_sends.lock().remove(&command_id);
                shared.retransmitted_sends.lock().remove(&command_id);
                shared.fenced_commands.lock().remove(&command_id);
            }
            removed
        };
        if let Some(cmd) = removed_cmd {
            super::notice_recovery::requeue_rejected_command(
                &shared,
                &session_id,
                Some(cmd),
                Some("failed to persist in-flight prompt; prompt remains queued".to_owned()),
            );
        } else {
            shared.in_flight_prompts.lock().retire_command(&command_id);
        }
    });
}

/// True while `command_id`'s durable in-flight record has not yet committed to
/// storage; `send_pending` skips transmitting the prompt until this clears (R5-H2).
pub(super) fn is_prompt_commit_pending(
    shared: &Arc<Shared>,
    _session_id: &str,
    command_id: &str,
) -> bool {
    let needs_spawn = {
        let tracked = shared.in_flight_prompts.lock();
        match tracked.pending_commits.get(command_id) {
            None => return false,
            Some(slot) => slot.rx.is_some(),
        }
    };
    if needs_spawn {
        start_prompt_commit_waiter(shared, command_id);
    }
    shared
        .in_flight_prompts
        .lock()
        .pending_commits
        .contains_key(command_id)
}

fn load_persisted_state_from_hub(
    hub: &crate::core::Hub,
    session_id: &str,
) -> PersistedInFlightState {
    parse_persisted_in_flight_state(hub.setting(&persisted_in_flight_key(session_id)).as_ref())
}

fn find_persisted_matching(
    state: &PersistedInFlightState,
    session_id: &str,
    command_id: &str,
    cmid: Option<&str>,
) -> Option<InFlightPrompt> {
    state.prompts.iter().find_map(|row| {
        if row.command_id != command_id {
            return None;
        }
        let parsed: InFlightPrompt = serde_json::from_value(row.prompt.clone()).ok()?;
        (parsed.session_id == session_id && parsed.cmid.as_deref() == cmid).then_some(parsed)
    })
}

/// Retire a tracked prompt from both in-memory and durable Controller state
/// without disturbing `seen_receipts`.
pub(super) fn retire_command(shared: &Shared, session_id: &str, command_id: &str) {
    shared.in_flight_prompts.lock().retire_command(command_id);
    shared.hub.mutate_in_flight_prompts(
        session_id,
        InFlightPromptMutation::RetireCommand {
            command_id: command_id.to_owned(),
        },
    );
}

/// The worker of the session is gone, with every prompt that it had accepted.
/// Call it before anything hears of the end: a later prompt is not among them.
pub(super) fn worker_left(shared: &Shared, session_id: &str) {
    let waits = |command_id: &str| shared.pending.lock().contains_key(command_id);
    shared.hub.worker_left(session_id, waits);
}

/// The message ID of the prompt that an event shows.
pub(super) struct Shown(Option<String>);

impl Shown {
    /// See [`observe_worker_event`].
    pub(super) fn observe(shared: &Shared, session_id: &str, event: &RuntimeEvent) -> Self {
        observe_worker_event(shared, session_id, event);
        let RuntimeEvent::Update { update, cmid } = event else {
            return Self(None);
        };
        let echo = update
            .get("sessionUpdate")
            .and_then(serde_json::Value::as_str);
        let shows = echo == Some("user_message_chunk");
        Self(cmid.clone().filter(|_| shows))
    }

    /// After the transcript has it: until then a draft can still be made of it.
    pub(super) fn withdraw_draft(self, shared: &Shared, session_id: &str) {
        if let Some(cmid) = self.0 {
            // A message of somebody else under the same ID does not show the notice.
            let hub = &shared.hub;
            if !crate::agent_model::is_runtime_ledger_notice_cmid(&cmid)
                || hub.is_actor_session(session_id)
                || hub.shows_notice(session_id, &cmid) == Some(true)
            {
                hub.withdraw_echoed_draft(session_id, &cmid);
            }
        }
    }
}

/// Retire tracked in-flight prompts once the worker confirms delivery via a
/// matching `user_message_chunk` echo or finishes the turn via `TurnEnded`.
///
/// Intentionally does NOT retire on `TurnStarted`: the worker emits
/// `TurnStarted` before forwarding the prompt to the ACP thread, and cold-start
/// salvage emits `UndeliveredPrompt` after `TurnStarted`.
pub(super) fn observe_worker_event(shared: &Shared, session_id: &str, event: &RuntimeEvent) {
    match event {
        RuntimeEvent::TurnStarted { turn_id, .. } => {
            if let Some(model) = confirmed_dispatch_model(&shared.hub, session_id) {
                shared
                    .in_flight_prompts
                    .lock()
                    .confirm_started_model(session_id, turn_id, model);
            }
        }
        RuntimeEvent::TurnEnded { turn_id, .. } => {
            shared
                .in_flight_prompts
                .lock()
                .retire_turn(session_id, turn_id);
            shared.hub.mutate_in_flight_prompts(
                session_id,
                InFlightPromptMutation::RetireTurn {
                    turn_id: turn_id.clone(),
                },
            );
        }
        RuntimeEvent::Update {
            update,
            cmid: Some(id),
        } if update
            .get("sessionUpdate")
            .and_then(serde_json::Value::as_str)
            == Some("user_message_chunk") =>
        {
            // The acknowledgement may be lost; the echo proves the same.
            let of = crate::core::Of::Message(id, None);
            (shared.hub).end_actor_prompt(session_id, of, crate::core::ActorPromptEnd::Delivered);
            shared.in_flight_prompts.lock().retire_cmid(session_id, id);
            shared.hub.mutate_in_flight_prompts(
                session_id,
                InFlightPromptMutation::RetireCmid { cmid: id.clone() },
            );
        }
        _ => {}
    }
}

/// Look up provenance and bound dispatch epoch for a Controller-owned
/// `CoreCommand::Prompt` (from `shared.pending`, never worker-authored) when
/// rejected or parked on recovery.
pub(super) fn provenance_for_controller_command(
    shared: &Shared,
    session_id: &str,
    command_id: &str,
    cmid: Option<&str>,
) -> (Option<DeliveryOrigin>, Option<DeliveryOrigin>, Option<u64>) {
    let tracked = shared.in_flight_prompts.lock().take_command(command_id);
    shared.hub.mutate_in_flight_prompts(
        session_id,
        InFlightPromptMutation::RetireCommand {
            command_id: command_id.to_owned(),
        },
    );
    if let Some(tracked) = tracked
        && tracked.session_id == session_id
    {
        let epoch = tracked.matching_dispatch_epoch(shared.hub.boot_id());
        return (tracked.origin, tracked.initiator, epoch);
    }
    let (origin, initiator) = provenance_from_hub_or_reserved(&shared.hub, session_id, cmid);
    (origin, initiator, None)
}

pub(super) fn provenance_from_hub_or_reserved(
    hub: &crate::core::Hub,
    session_id: &str,
    cmid: Option<&str>,
) -> (Option<DeliveryOrigin>, Option<DeliveryOrigin>) {
    cmid.and_then(|id| hub.prompt_dispatch_record(session_id, id))
        .map(|record| (Some(record.origin), Some(record.trigger)))
        .or_else(|| {
            cmid.and_then(reserved_origin_for_cmid)
                .map(|origin| (Some(origin.clone()), Some(origin)))
        })
        .unwrap_or((None, None))
}

fn join_content_text(content: &[serde_json::Value]) -> String {
    content
        .iter()
        .filter_map(|value| value.get("text").and_then(serde_json::Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The worker gave the prompt of this command back, and that is stored. The command can
/// still wait for an answer that was lost with a connection.
fn retire_returned(shared: &Shared, session: &str, cmid: Option<&str>, command: &str) {
    if let Some(cmid) = cmid {
        super::notice_recovery::retire_settled_prompt(shared, session, cmid, command);
    }
}

async fn run_durable_prompt_salvage(
    shared: &Shared,
    req: PromptSalvageRequest,
    command_id: &str,
    error: String,
) -> Result<()> {
    let session_id = req.session_id.clone();
    let cmid = req.cmid.clone();
    match shared.hub.preview_and_send_undelivered_prompt_salvage(req) {
        UndeliveredPromptSalvage::NoStore { applied } => {
            shared.in_flight_prompts.lock().retire_command(command_id);
            if applied {
                retire_returned(shared, &session_id, cmid.as_deref(), command_id);
                shared.hub.broadcast_error(Some(session_id), error);
            }
            Ok(())
        }
        UndeliveredPromptSalvage::Rejected(reason) => {
            anyhow::bail!("undelivered prompt salvage rejected for {session_id}: {reason}")
        }
        UndeliveredPromptSalvage::Pending(mut preview, rx) => match rx.await {
            Ok(Ok(true)) => {
                // Before the queue row can leave.
                retire_returned(shared, &session_id, cmid.as_deref(), command_id);
                shared.hub.commit_undelivered_prompt_salvage(&mut preview);
                shared.in_flight_prompts.lock().retire_command(command_id);
                shared.hub.broadcast_error(Some(session_id), error);
                Ok(())
            }
            Ok(Ok(false)) => {
                shared.hub.abort_undelivered_prompt_salvage(&mut preview);
                shared.in_flight_prompts.lock().retire_command(command_id);
                Ok(())
            }
            Ok(Err(err)) => {
                shared.hub.abort_undelivered_prompt_salvage(&mut preview);
                anyhow::bail!("durable undelivered prompt salvage failed for {session_id}: {err}")
            }
            Err(_) => {
                shared.hub.abort_undelivered_prompt_salvage(&mut preview);
                anyhow::bail!(
                    "store writer closed before confirming undelivered prompt salvage for {session_id}"
                )
            }
        },
    }
}

/// Durably settle a non-`call-notice:` `UndeliveredPrompt` BEFORE advancing
/// `highwaters` and sending `Frame::Ack`: commits receipt deduplication,
/// tracked-prompt retirement, and `sessions.queue` insertion in ONE SQL
/// transaction, releasing ONLY the matching dispatch epoch's guard (R5-H1, R5-M7).
pub(super) async fn settle_undelivered_prompt(
    shared: &Shared,
    pending: PendingUndeliveredPrompt,
) -> Result<()> {
    if !shared.hub.accepts_runtime_projection(&pending.session_id) {
        return Ok(());
    }
    let _commit_guard = shared.hub.pending_commit_lock(&pending.session_id).await;
    let receipt_key = format!("worker:{}:{}", pending.worker_epoch, pending.runtime_seq);
    let store = shared
        .native_store
        .lock()
        .as_ref()
        .map(|(_, store)| store.clone());
    let persisted = if let Some(store) = store.as_ref() {
        store
            .load_in_flight_prompt_state(&pending.session_id)
            .await?
    } else {
        load_persisted_state_from_hub(&shared.hub, &pending.session_id)
    };
    if persisted.seen_receipts.iter().any(|k| k == &receipt_key) {
        shared
            .in_flight_prompts
            .lock()
            .retire_command(&pending.command_id);
        return Ok(());
    }

    let tracked = shared
        .in_flight_prompts
        .lock()
        .peek_matching(
            &pending.command_id,
            &pending.session_id,
            pending.cmid.as_deref(),
        )
        .or_else(|| {
            find_persisted_matching(
                &persisted,
                &pending.session_id,
                &pending.command_id,
                pending.cmid.as_deref(),
            )
        });
    if let Some(tracked) = tracked {
        let is = |known: fn(&crate::core::Hub, &str, &str) -> bool| {
            let id = tracked.cmid.as_deref();
            id.is_some_and(|id| known(&shared.hub, &pending.session_id, id))
        };
        if stale_peer_reminder(&shared.hub, &tracked)
            || is(crate::core::Hub::is_cmid_already_echoed)
            || is(crate::core::Hub::is_cmid_parked_or_fenced)
        {
            tracing::warn!(
                session = %pending.session_id,
                command_id = %pending.command_id,
                "dropping UndeliveredPrompt for already-echoed or parked-draft dispatch"
            );
            if is(crate::core::Hub::is_draft_on_its_way) {
                // The draft takes the record with it.
                (shared.in_flight_prompts.lock()).retire_command(&pending.command_id);
            } else {
                retire_command(shared, &pending.session_id, &pending.command_id);
            }
            return Ok(());
        }
        let expected_in_flight_epoch = tracked.matching_dispatch_epoch(shared.hub.boot_id());
        if tracked.actor_attempt.is_some() || shared.hub.is_actor_session(&pending.session_id) {
            return settle_return_of_actor(shared, pending, tracked, expected_in_flight_epoch)
                .await;
        }
        let text = join_content_text(&tracked.content);
        let req = PromptSalvageRequest {
            session_id: pending.session_id,
            text,
            content: tracked.content,
            cmid: tracked.cmid,
            origin: tracked.origin,
            initiator: tracked.initiator,
            expected_in_flight_epoch,
            command_id: pending.command_id.clone(),
            receipt_key,
            require_tracked: true,
        };
        return run_durable_prompt_salvage(shared, req, &pending.command_id, pending.error).await;
    }

    settle_untracked_undelivered_prompt(shared, pending, receipt_key).await
}

/// The same for a prompt that the session's actor sent: it goes back there, and
/// nothing of it into the Hub's queue. One that the Hub sent before the actor had
/// the session becomes a draft of the actor. Until the actor has stored the return,
/// the record stays and the worker hears no acknowledgement, so it repeats the
/// return, also to the next process. The actor knows one that it has.
async fn settle_return_of_actor(
    shared: &Shared,
    pending: PendingUndeliveredPrompt,
    tracked: InFlightPrompt,
    epoch: Option<u64>,
) -> Result<()> {
    let session = pending.session_id;
    let (hub, command) = (&shared.hub, &pending.command_id);
    let sent_by_hub = tracked.actor_attempt.is_none();
    let returned = crate::core::ActorEvidence {
        attempt: tracked.actor_attempt.unwrap_or_default(),
        cmid: tracked.cmid,
        content: tracked.content,
        origin: tracked.origin,
        initiator: tracked.initiator,
    };
    let cmid = returned.cmid.clone();
    let give = || {
        if sent_by_hub {
            hub.leave_to_actor(&session, command, &returned, epoch, false)
        } else {
            hub.return_to_actor(&session, returned, epoch, &pending.error)
        }
    };
    anyhow::ensure!(
        hub.is_return_stored(&session, command, give).await,
        "the actor of {session} has not stored a returned prompt"
    );
    retire_command(shared, &session, &pending.command_id);
    retire_returned(shared, &session, cmid.as_deref(), &pending.command_id);
    shared.hub.broadcast_error(Some(session), pending.error);
    Ok(())
}

async fn settle_untracked_undelivered_prompt(
    shared: &Shared,
    pending: PendingUndeliveredPrompt,
    receipt_key: String,
) -> Result<()> {
    // Its record is gone: the agent showed the prompt, or this return is
    // settled.
    if shared.hub.is_actor_session(&pending.session_id) {
        tracing::warn!(
            session = %pending.session_id,
            command_id = %pending.command_id,
            "dropping an UndeliveredPrompt that no record of the actor's session names"
        );
        return Ok(());
    }
    // Fail-closed unverified fallback (only with an armed un-echoed cmid).
    let Some(id) = pending.cmid else {
        tracing::warn!(
            session = %pending.session_id,
            "dropping unverified UndeliveredPrompt without cmid"
        );
        return Ok(());
    };
    if crate::agent_model::is_peer_reminder_cmid(&id) {
        return Ok(());
    }
    if !shared
        .hub
        .has_pending_echo_for_undelivered(&pending.session_id, &id)
    {
        tracing::warn!(
            session = %pending.session_id,
            cmid = %id,
            "dropping unverified or already-echoed UndeliveredPrompt"
        );
        return Ok(());
    }
    if id.starts_with("cowboy-superagent:") {
        let _ = shared
            .hub
            .take_pending_echo_for_undelivered(&pending.session_id, &id);
        shared.hub.record_session_error(
            &pending.session_id,
            &format!("Super-agent delivery returned without replay: {id}"),
        );
        shared
            .hub
            .abandon_superagent_prompt(&pending.session_id, &id);
        shared
            .hub
            .broadcast_error(Some(pending.session_id), pending.error);
        return Ok(());
    }
    if crate::agent_model::is_runtime_reserved_notice_cmid(&id) {
        tracing::warn!(
            session = %pending.session_id,
            cmid = %id,
            "dropping unverified call-notice UndeliveredPrompt outside notice_recovery"
        );
        return Ok(());
    }
    if shared.hub.settle_cancelled_return(&pending.session_id, &id) {
        return Ok(());
    }
    let text = join_content_text(&pending.content);
    let (requeue_cmid, origin, initiator) =
        if let Some(reserved_origin) = reserved_origin_for_cmid(&id) {
            (
                Some(id),
                Some(reserved_origin.clone()),
                Some(reserved_origin),
            )
        } else {
            let downgraded = DeliveryOrigin::cowboy("worker_requeue");
            (None, Some(downgraded.clone()), Some(downgraded))
        };
    let req = PromptSalvageRequest {
        session_id: pending.session_id,
        text,
        content: pending.content,
        cmid: requeue_cmid,
        origin,
        initiator,
        expected_in_flight_epoch: None,
        command_id: pending.command_id.clone(),
        receipt_key,
        require_tracked: false,
    };
    run_durable_prompt_salvage(shared, req, &pending.command_id, pending.error).await
}

#[cfg(test)]
pub(super) fn handle_undelivered_prompt(
    shared: &Shared,
    session_id: &str,
    command_id: &str,
    cmid: Option<&str>,
    content: Vec<serde_json::Value>,
    error: String,
) {
    static TEST_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = TEST_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let pending = PendingUndeliveredPrompt {
        session_id: session_id.to_owned(),
        worker_epoch: "test-epoch".to_owned(),
        runtime_seq: seq,
        command_id: command_id.to_owned(),
        cmid: cmid.map(str::to_owned),
        content,
        error,
    };
    let _ = futures::executor::block_on(settle_undelivered_prompt(shared, pending));
}

/// Sync fallback for direct `apply_event` callers (tests without a full runtime
/// stream), consulting durable `SESSION_IN_FLIGHT_PROMPTS_PREFIX` records and
/// releasing only the matching dispatch epoch (R5-M7).
pub(super) fn handle_undelivered_from_hub_or_unverified(
    hub: &crate::core::Hub,
    session_id: &str,
    command_id: &str,
    cmid: Option<&str>,
    content: Vec<serde_json::Value>,
    error: String,
) {
    if !hub.accepts_runtime_projection(session_id) {
        return;
    }
    let persisted = load_persisted_state_from_hub(hub, session_id);
    if let Some(tracked) = find_persisted_matching(&persisted, session_id, command_id, cmid) {
        hub.mutate_in_flight_prompts(
            session_id,
            InFlightPromptMutation::RetireCommand {
                command_id: command_id.to_owned(),
            },
        );
        if stale_peer_reminder(hub, &tracked)
            || tracked.cmid.as_deref().is_some_and(|id| {
                hub.is_cmid_already_echoed(session_id, id)
                    || hub.is_cmid_parked_or_fenced(session_id, id)
            })
        {
            return;
        }
        let text = join_content_text(&tracked.content);
        let expected_epoch = tracked.matching_dispatch_epoch(hub.boot_id());
        hub.requeue_prompt_for_epoch(
            session_id,
            text,
            tracked.content,
            tracked.cmid,
            tracked.origin,
            tracked.initiator,
            expected_epoch,
        );
        hub.broadcast_error(Some(session_id.to_owned()), error);
        return;
    }
    handle_unverified_undelivered_prompt(hub, session_id, cmid, content, error);
}

fn stale_peer_reminder(hub: &crate::core::Hub, prompt: &InFlightPrompt) -> bool {
    prompt
        .cmid
        .as_deref()
        .is_some_and(crate::agent_model::is_peer_reminder_cmid)
        && prompt.matching_dispatch_epoch(hub.boot_id()).is_none()
}

/// Fail-closed fallback for an `UndeliveredPrompt` without a matching
/// Controller-held in-flight command (direct `apply_event`).
pub(super) fn handle_unverified_undelivered_prompt(
    hub: &crate::core::Hub,
    session_id: &str,
    cmid: Option<&str>,
    content: Vec<serde_json::Value>,
    error: String,
) {
    let Some(id) = cmid else {
        tracing::warn!(
            session = %session_id,
            "dropping unverified UndeliveredPrompt without cmid"
        );
        return;
    };
    if crate::agent_model::is_peer_reminder_cmid(id) {
        return;
    }
    if hub
        .take_pending_echo_for_undelivered(session_id, id)
        .is_none()
    {
        tracing::warn!(
            session = %session_id,
            cmid = %id,
            "dropping unverified or already-echoed UndeliveredPrompt"
        );
        return;
    }
    if id.starts_with("cowboy-superagent:") {
        hub.record_session_error(
            session_id,
            &format!("Super-agent delivery returned without replay: {id}"),
        );
        hub.abandon_superagent_prompt(session_id, id);
        hub.broadcast_error(Some(session_id.to_owned()), error);
        return;
    }
    if crate::agent_model::is_runtime_reserved_notice_cmid(id) {
        tracing::warn!(
            session = %session_id,
            cmid = %id,
            "dropping unverified call-notice UndeliveredPrompt outside notice_recovery"
        );
        return;
    }
    if hub.settle_cancelled_return(session_id, id) {
        return;
    }
    let text = join_content_text(&content);
    if let Some(reserved_origin) = reserved_origin_for_cmid(id) {
        hub.requeue_prompt_for_epoch(
            session_id,
            text,
            content,
            Some(id.to_owned()),
            Some(reserved_origin.clone()),
            Some(reserved_origin),
            None,
        );
    } else {
        let downgraded = DeliveryOrigin::cowboy("worker_requeue");
        hub.requeue_prompt_for_epoch(
            session_id,
            text,
            content,
            None,
            Some(downgraded.clone()),
            Some(downgraded),
            None,
        );
    }
    hub.broadcast_error(Some(session_id.to_owned()), error);
}

pub(super) fn project_turn_ended(
    hub: &crate::core::Hub,
    session_id: &str,
    turn_id: &str,
    stop_reason: &str,
    usage: Option<crate::agent_model::TurnUsage>,
) {
    let refused = stop_reason.eq_ignore_ascii_case("refusal");
    if !hub.push_turn_end_if_current(session_id, turn_id, stop_reason.to_owned(), usage) {
        // Apply the turn-identity fence before mutating active permissions,
        // compaction state, or turn_completions; preserve historical completion
        // metadata through a scoped non-mutating projection (R5-M6).
        let row =
            matrix_store::transcript::projection::historical_turn_end(turn_id, stop_reason, usage);
        hub.push(session_id, row);
        return;
    }
    if refused {
        // Set the hold before releasing the dispatch guard, including
        // when a reconnect has already projected an idle worker.
        hub.set_status(
            session_id,
            crate::core::Status::Crashed,
            Some(crate::core::MODEL_REFUSAL_DETAIL.to_owned()),
        );
    }
    let normal = crate::core::normal_turn_completion(stop_reason);
    if !refused {
        hub.restored_turn_ended(session_id, normal);
    }
    hub.end_turn(session_id, Some(turn_id), normal);
}

pub(super) fn handle_rejected_command_with_provenance(
    hub: &crate::core::Hub,
    session_id: &str,
    command: Option<crate::runtime_wire::CoreCommand>,
    reason: Option<String>,
    provenance: Option<(Option<DeliveryOrigin>, Option<DeliveryOrigin>, Option<u64>)>,
) {
    let reason = reason.unwrap_or_else(|| "runtime rejected command".to_owned());
    // Hibernating a session whose worker is already gone has reached its goal;
    // reporting it would only toast an error at whoever opened a session.
    if super::pending_commands::is_benign_hibernation_refusal(command.as_ref(), &reason) {
        tracing::debug!(session = %session_id, "hibernation found no live worker");
        return;
    }
    if let Some(crate::runtime_wire::CoreCommand::Prompt { content, cmid, .. }) = command {
        let text = join_content_text(&content);
        match provenance {
            Some((origin, initiator, Some(epoch))) => {
                hub.requeue_prompt_for_epoch(
                    session_id,
                    text,
                    content,
                    cmid,
                    origin,
                    initiator,
                    Some(epoch),
                );
            }
            Some((origin, initiator, None)) => {
                hub.requeue_prompt(session_id, text, content, cmid, origin, initiator);
            }
            None => {
                let (origin, initiator) =
                    provenance_from_hub_or_reserved(hub, session_id, cmid.as_deref());
                hub.requeue_prompt(session_id, text, content, cmid, origin, initiator);
            }
        }
    }
    hub.broadcast_error(Some(session_id.to_owned()), reason);
}

#[cfg(test)]
mod turn_end_tests {
    use super::project_turn_ended;
    use crate::core::{Hub, SessionOrigin, Status, settings_keys};

    /// Only a turn that ended normally lets a failed session restart by
    /// itself again.
    #[test]
    fn a_normal_turn_end_allows_another_automatic_restart() {
        for (reason, cleared) in [
            ("end_turn", true),
            ("error: exit 1", false),
            ("refusal", false),
        ] {
            let hub = Hub::new();
            hub.create_local_session(
                "s".to_owned(),
                "claude-code".to_owned(),
                "/tmp".to_owned(),
                "t".to_owned(),
                SessionOrigin::Web,
                false,
            );
            let key = format!("{}s", settings_keys::SESSION_AUTOMATIC_RESTART_PREFIX);
            hub.set_setting(
                key.clone(),
                serde_json::json!({"cmid": "__wake__s-1", "started": true, "held": false}),
            );
            hub.set_status("s", Status::Busy, None);
            hub.note_turn_started("s", "turn-1");
            project_turn_ended(&hub, "s", "turn-1", reason, None);
            let left = hub.setting(&key).is_some_and(|value| !value.is_null());
            assert_eq!(left, !cleared, "{reason}");
        }
    }
}
