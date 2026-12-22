use super::*;
use std::cell::Cell;
use std::marker::PhantomData;
use std::sync::OnceLock;

thread_local! {
    static WORKER_IMAGES_PREPARED: Cell<bool> = const { Cell::new(false) };
}

pub(crate) struct PreparedWorkerImagesGuard {
    previous: bool,
    _not_send: PhantomData<*const ()>,
}

impl Drop for PreparedWorkerImagesGuard {
    fn drop(&mut self) {
        WORKER_IMAGES_PREPARED.with(|flag| flag.set(self.previous));
    }
}

/// One immutable live frame shared by every WebSocket and the Web Push observer.
/// Structured `Outbound` stays available for observers; JSON is serialized at
/// most once and reused for every socket write.
#[derive(Debug)]
pub struct FanoutFrame {
    outbound: Outbound,
    native_wait_started: bool,
    sessions_seq: Option<u64>,
    session_owner: Option<Option<String>>,
    json: OnceLock<String>,
}

impl FanoutFrame {
    fn new(
        outbound: Outbound,
        native_wait_started: bool,
        sessions_seq: Option<u64>,
        session_owner: Option<Option<String>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            outbound,
            native_wait_started,
            sessions_seq,
            session_owner,
            json: OnceLock::new(),
        })
    }

    #[must_use]
    pub fn outbound(&self) -> &Outbound {
        &self.outbound
    }

    /// The Hub saw a start transition in the canonical native snapshots.
    /// This hint is local to live subscribers.
    #[must_use]
    pub fn native_wait_started(&self) -> bool {
        self.native_wait_started
    }

    /// Monotonic Hub session-metadata watermark for `Sessions`,
    /// `SessionUpdated`, and `SessionRemoved` frames. Never serialized to the
    /// wire; used by WebSocket fan-out to skip frames already reflected in the
    /// client's bootstrap session snapshot.
    #[must_use]
    pub fn sessions_seq(&self) -> Option<u64> {
        self.sessions_seq
    }

    /// Owner user ID for a single-session metadata frame (`Some(None)` means an
    /// unowned shared session; `None` means not a single-session frame). Never
    /// serialized to the wire; preserves visibility checks on `SessionRemoved`
    /// after the session leaves `HubInner::sessions`.
    #[must_use]
    pub fn session_owner(&self) -> Option<Option<&str>> {
        self.session_owner.as_ref().map(Option::as_deref)
    }

    /// Cached JSON for this frame. Concurrent first writers may serialize twice;
    /// `OnceLock` keeps one buffer for the ring's lifetime.
    pub fn json(&self) -> Result<&str, serde_json::Error> {
        if let Some(json) = self.json.get() {
            return Ok(json);
        }
        let encoded = serde_json::to_string(&self.outbound)?;
        Ok(self.json.get_or_init(|| encoded))
    }
}

fn estimated_session_meta_bytes(meta: &SessionMeta) -> usize {
    let opt = |value: &Option<String>| value.as_ref().map_or(0, String::len);
    let mut size = 256usize
        .saturating_add(meta.id.len())
        .saturating_add(meta.provider.len())
        .saturating_add(meta.provider_version.len())
        .saturating_add(meta.provider_generation_digest.len())
        .saturating_add(meta.machine_id.len())
        .saturating_add(meta.cwd.len())
        .saturating_add(meta.title.len())
        .saturating_add(opt(&meta.workspace_id))
        .saturating_add(opt(&meta.workspace_name))
        .saturating_add(opt(&meta.workspace_source_path))
        .saturating_add(opt(&meta.owner_user_id))
        .saturating_add(opt(&meta.owner_username))
        .saturating_add(opt(&meta.resource_wait))
        .saturating_add(opt(&meta.continued_from))
        .saturating_add(opt(&meta.forked_from))
        .saturating_add(opt(&meta.parent_session_id))
        .saturating_add(opt(&meta.sidebar_parent_id))
        .saturating_add(opt(&meta.trashed_with))
        .saturating_add(opt(&meta.delegation_task_id))
        .saturating_add(opt(&meta.agent_session_id));
    if let Some(usage) = meta.usage.as_ref() {
        size = size
            .saturating_add(128)
            .saturating_add(estimated_json_bytes(&usage.raw));
    }
    if let Some(binding) = meta.execution_binding.as_ref() {
        let mut count = SerializedBytes(0);
        if serde_json::to_writer(&mut count, binding).is_ok() {
            size = size.saturating_add(count.0);
        }
    }
    if let Some(behavior) = meta.provider_behavior.as_ref() {
        let mut count = SerializedBytes(0);
        if serde_json::to_writer(&mut count, behavior).is_ok() {
            size = size.saturating_add(count.0);
        }
    }
    size
}

/// The same live phase is reported by optimistic revive, a worker's status
/// event and its snapshot (and both TurnStarted and Status::Busy). All still
/// participate in runtime reconciliation, but are one transcript fact.
/// Repeated terminal statuses can carry new failure/cleanup evidence; leave
/// those alone. A new turn after TurnEnd is a new Busy edge.
fn repeated_live_lifecycle(log: &[Envelope], event: &Event) -> bool {
    let Event::Lifecycle {
        status: status @ (Status::Starting | Status::Running | Status::Busy),
        detail,
    } = event
    else {
        return false;
    };
    log.iter().rev().find_map(|env| match &env.event {
        Event::Lifecycle {
            status: previous,
            detail: previous_detail,
        } => Some(previous == status && previous_detail == detail),
        Event::TurnEnd { .. } => Some(false),
        _ => None,
    }) == Some(true)
}

impl Session {
    /// Clear the canonical hot tail and its in-progress echo/replay together.
    /// No echo from the discarded context can match the next context.
    pub(super) fn clear_transcript_tail(&mut self) {
        self.cold_tail = None;
        self.provider_auth_recovery_attempt = None;
        if self.restored_context_has_user_message.is_some() {
            self.restored_context_has_user_message = Some(false);
        }
        self.log.clear();
        self.history_boundary = context_rollover::HistoryBoundary::Known(None);
        self.log_bytes = 0;
        self.event_count = 0;
        self.reached_start = true;
        self.active_echo = None;
    }
}

fn estimated_outbound_bytes(outbound: &Outbound) -> usize {
    match outbound {
        Outbound::Event { envelope } => estimated_envelope_bytes(envelope),
        Outbound::Sessions { sessions } => sessions.iter().fold(32usize, |total, meta| {
            total.saturating_add(estimated_session_meta_bytes(meta))
        }),
        Outbound::SessionUpdated { session } => {
            32usize.saturating_add(estimated_session_meta_bytes(session))
        }
        Outbound::SessionRemoved { session_id } => 48usize.saturating_add(session_id.len()),
        Outbound::Snapshot {
            session_id, events, ..
        } => events
            .iter()
            .fold(64usize.saturating_add(session_id.len()), |total, env| {
                total.saturating_add(estimated_envelope_bytes(env))
            }),
        Outbound::SyncPatch {
            state,
            value,
            confirmed,
            ..
        } => 64usize
            .saturating_add(state.len())
            .saturating_add(estimated_json_bytes(value))
            .saturating_add(
                confirmed
                    .iter()
                    .fold(0usize, |total, id| total.saturating_add(id.len() + 3)),
            ),
        Outbound::Usage { snapshot } => 32usize.saturating_add(estimated_json_bytes(snapshot)),
        Outbound::ConfigOptions {
            session_id,
            options,
        } => 48usize
            .saturating_add(session_id.len())
            .saturating_add(estimated_json_bytes(options)),
        Outbound::Machines { machines, .. } => 64usize.saturating_add(machines.len() * 512),
        _ => 256,
    }
}

impl std::ops::Deref for FanoutFrame {
    type Target = Outbound;

    fn deref(&self) -> &Self::Target {
        &self.outbound
    }
}

impl Hub {
    /// Record the downstream agent's own session id for a session. Codex creates
    /// the id before it creates the rollout, so keep it in memory until the
    /// current context receives its first user turn; only then is it safe to
    /// persist for a future `session/load`. Unknown ids are ignored.
    pub fn set_agent_session_id(&self, session_id: &str, agent_session_id: String) {
        if agent_session_id.contains('\0') {
            tracing::warn!(
                session = %session_id,
                "ignoring malformed agent_session_id containing NUL byte"
            );
            return;
        }
        // A fork's first thread holds the copied conversation before any prompt.
        let forking = self.native_fork_pending(session_id);
        let (changed, persist) = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            let changed = s.meta.agent_session_id.as_deref() != Some(agent_session_id.as_str());
            s.meta.agent_session_id = Some(agent_session_id.clone());
            (changed, forking || current_context_has_user_message(s))
        };
        if persist && let Some(tx) = self.inner.store_tx.as_ref() {
            let _ = tx.send(StoreWrite::SetAgentSessionId {
                session_id: session_id.to_owned(),
                agent_session_id: Some(agent_session_id),
            });
        }
        // Queued after the native ID on the same writer: a crash between the two
        // leaves a pending fork whose ID is already saved, which never re-forks.
        if forking {
            self.settle_native_fork(session_id);
        }
        if changed {
            self.broadcast_session(session_id);
        }
    }

    pub(super) fn fanout(&self, outbound: Outbound) {
        self.publish_frame(outbound, false);
    }

    pub(super) fn publish_session_frame(
        &self,
        outbound: Outbound,
        sessions_seq: u64,
        session_owner: Option<Option<String>>,
    ) {
        let bytes = estimated_outbound_bytes(&outbound);
        self.inner
            .broadcast_last_bytes
            .store(bytes, Ordering::Relaxed);
        let _ = self.inner.tx.send(FanoutFrame::new(
            outbound,
            false,
            Some(sessions_seq),
            session_owner,
        ));
    }

    fn publish_frame(&self, outbound: Outbound, native_wait_started: bool) {
        // A send error just means no clients or internal observers are
        // connected. The canonical hot tail remains authoritative.
        let bytes = estimated_outbound_bytes(&outbound);
        self.inner
            .broadcast_last_bytes
            .store(bytes, Ordering::Relaxed);
        let _ = self
            .inner
            .tx
            .send(FanoutFrame::new(outbound, native_wait_started, None, None));
    }

    pub(crate) async fn prepare_worker_images(
        &self,
        session_id: &str,
        update: &mut serde_json::Value,
    ) -> anyhow::Result<()> {
        if !crate::artifacts::ArtifactStore::contains_image(update) {
            return Ok(());
        }
        let Some(artifacts) = self.inner.artifacts.lock().clone() else {
            return Ok(());
        };
        let mut value = update.take();
        let (prepared, result) = tokio::task::spawn_blocking(move || {
            crate::persistence::compact_tool_update(&mut value);
            let result = artifacts
                .externalize_images_for(&mut value, crate::artifacts::ArtifactCaller::HubEvent);
            (value, result)
        })
        .await?;
        *update = prepared;
        if let Err(error) = result {
            tracing::warn!(%error,session_id,"live image externalize failed");
        }
        Ok(())
    }

    pub(crate) fn enter_prepared_worker_images() -> PreparedWorkerImagesGuard {
        let previous = WORKER_IMAGES_PREPARED.with(|flag| flag.replace(true));
        PreparedWorkerImagesGuard {
            previous,
            _not_send: PhantomData,
        }
    }

    fn prepare_attention_event(
        &self,
        session_id: &str,
        mut event: Event,
        from_worker: bool,
    ) -> Event {
        crate::persistence::compact_inbound_event(&mut event);
        // Remote worker events already prepared images outside the account
        // transaction; never retry disk I/O under it.
        let images_prepared = from_worker && WORKER_IMAGES_PREPARED.with(std::cell::Cell::get);
        if !images_prepared
            && let Event::Update { update } = &mut event
            && crate::artifacts::ArtifactStore::contains_image(update)
            && let Some(artifacts) = { self.inner.artifacts.lock().clone() }
        {
            let mut publish = move || {
                artifacts.externalize_images_for(update, crate::artifacts::ArtifactCaller::HubEvent)
            };
            // Legacy synchronous producers must publish before returning.
            let result = match tokio::runtime::Handle::try_current() {
                Ok(handle)
                    if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread =>
                {
                    tokio::task::block_in_place(publish)
                }
                Ok(_) => std::thread::scope(|scope| {
                    scope.spawn(publish).join().expect("image publisher")
                }),
                Err(_) => publish(),
            };
            if let Err(error) = result {
                tracing::warn!(%error,session_id,"live image externalize failed");
            }
        }
        event
    }
    /// Append an event to a session's log under the next `seq` and fan it out.
    /// Unknown sessions are ignored (a race with teardown).
    pub fn push(&self, session_id: &str, event: Event) {
        self.push_tagged(session_id, event, None);
    }

    /// Controller notices may need an exact durable event reference. Never
    /// guess it from the session highwater while worker chunks are arriving.
    pub fn push_sequenced(&self, session_id: &str, event: Event) -> Option<u64> {
        self.push_tagged_inner(session_id, event, None, false, None)
    }

    /// Like [`Self::push`] but stamps a live `cmid` on the broadcast envelope —
    /// used to tag a dispatched prompt's user-message echo so the originating
    /// client reconciles its optimistic bubble (see Envelope::cmid).
    pub fn push_tagged(&self, session_id: &str, event: Event, cmid: Option<String>) {
        let _ = self.push_tagged_inner(session_id, event, cmid, false, None);
    }

    /// Like [`Self::push_tagged`] for live worker-emitted events: any
    /// `user_message_chunk` not backed by a Controller dispatch fails closed as
    /// non-owner.
    pub fn push_tagged_from_worker(
        &self,
        session_id: &str,
        mut event: Event,
        cmid: Option<String>,
    ) {
        // This namespace is a Controller projection of an owner-scoped
        // committed pin, never an ACP/provider observation.
        if let Event::Update { update } = &mut event
            && let Some(cowboy) = update
                .get_mut("_cowboy")
                .and_then(serde_json::Value::as_object_mut)
        {
            cowboy.remove("doc_card");
        }
        let _ = self.push_tagged_inner(session_id, event, cmid, true, None);
    }

    /// Atomically check `active_turn_id` under `sessions.lock()` before pushing
    /// `Event::TurnEnd`, so a superseded `TurnEnded` never clears root permission
    /// attention, compaction state, or records a newer reply as completed (R5-M6).
    /// Returns `true` when `Event::TurnEnd` was pushed, or `false` when fenced.
    pub fn push_turn_end_if_current(
        &self,
        session_id: &str,
        turn_id: &str,
        stop_reason: String,
        usage: Option<crate::agent_model::TurnUsage>,
    ) -> bool {
        self.push_tagged_inner(
            session_id,
            Event::TurnEnd { stop_reason, usage },
            None,
            true,
            Some(turn_id),
        )
        .is_some()
    }

    fn push_tagged_inner(
        &self,
        session_id: &str,
        event: Event,
        mut cmid: Option<String>,
        from_worker: bool,
        expected_turn_id: Option<&str>,
    ) -> Option<u64> {
        let mut event = self.prepare_attention_event(session_id, event, from_worker);
        // A subagent snapshot is fenced by its producer identity (I4) before
        // it receives a seq: an exact duplicate or an older revision of the
        // same worker incarnation never becomes a newer observation.
        let subagent_child = live_subagent_child(&event).map(str::to_owned);
        let mut subagent_anchor = None;
        let (envelope, attention_changed, inputs_changed, native_wait_started, cleared_handoff) = {
            let mut sessions = self.inner.sessions.lock();
            let s = sessions.get_mut(session_id)?;
            if s.cold_tail.is_some() {
                tracing::error!(session_id, "event ingress requires resident admission");
                return None;
            }
            if let Some(tid) = expected_turn_id
                && s.active_turn_id
                    .as_deref()
                    .is_some_and(|active| active != tid)
            {
                return None;
            }
            // Suppress repeats before assigning a sequence or touching the
            // active echo. In particular, a Busy snapshot between the tagged
            // preamble and the next content block is not a new turn boundary.
            if repeated_live_lifecycle(&s.log, &event) {
                return None;
            }
            if let Some(proven) = &mut s.restored_context_has_user_message
                && let Event::Update { update } = &event
            {
                match update
                    .get("sessionUpdate")
                    .and_then(serde_json::Value::as_str)
                {
                    Some("user_message_chunk" | session_fork::FORK_ORIGIN_UPDATE) => *proven = true,
                    Some(kind) if crate::context_rollover::is_boundary_update(kind) => {
                        *proven = crate::context_rollover::resumes_native(update)
                    }
                    _ => {}
                }
            }
            let seq = s.next_seq;
            let mut subagent_ending = None;
            if let (Some(child), Event::Update { update }) = (&subagent_child, &event) {
                subagent_ending =
                    Some(self.accept_subagent_snapshot(session_id, child, update, seq)?);
            }
            if !Self::annotate_dispatched_prompt(s, &mut event, &mut cmid, from_worker) {
                return None;
            }
            // A permission answered on two devices at once resolves once. The
            // second answer is the same fact: the first row stays and no
            // duplicate is appended (docs/offline-first-sync.md, conflict 7).
            //
            // "Same" means the same request, not the same id: the id is the
            // agent's JSON-RPC request id, which starts over with every agent
            // process. Only a resolution newer than the id's latest request
            // answers it; an older one belongs to an earlier request that
            // happened to reuse the number, and dropping this answer for it
            // would leave the request pending in every client forever.
            if let Event::PermissionResolved { request_id, .. } = &event
                && permission_already_resolved(s.log.iter().map(|entry| &entry.event), request_id)
            {
                return None;
            }
            let mut cleared_handoff = false;
            if matches!(event, Event::TurnEnd { .. }) {
                s.active_turn_compacting = false;
                cleared_handoff |=
                    Self::clear_durable_handoff_head_if_matching(s, Some(s.in_flight_epoch));
            }
            let inputs_changed = session_attention::observe(&mut s.pending_actions, &event)
                || matches!(event, Event::Lifecycle { .. });
            let attention = session_attention::summary(&s.pending_actions);
            let attention_changed =
                s.observe_startup_history(&event) || s.meta.attention != attention;
            s.meta.attention = attention;
            s.next_seq += 1;
            if let Some(boundary) = context_rollover::HistoryBoundary::from_event(&event) {
                s.history_boundary = boundary;
            }
            let native_wait_started = subagent_child
                .as_deref()
                .is_some_and(|child| native_wait_start(s, &event, child, subagent_ending));
            observe_activity(s, &event);
            if subagent_child.is_some() {
                stamp_subagent_snapshot(&mut event, seq, subagent_ending);
            }
            let envelope = Envelope {
                session_id: session_id.to_owned(),
                seq,
                event,
                cmid,
            };
            cleared_handoff |= Self::note_projected_prompt(s, &envelope);
            if let Some(canonical) = self.inner.history_reducer.lock().reduce(envelope.clone()) {
                if subagent_child.is_some() {
                    subagent_anchor = Some(canonical.seq);
                }
                Self::apply_canonical_hot_log(s, seq, canonical);
            }
            self.persist_pushed_envelope_locked(session_id, s, seq, &envelope);
            self.confirm_sol_delivery(s, &envelope);
            if self.inner.store_tx.is_some()
                && trim_hot_log(
                    &mut s.log,
                    &mut s.log_bytes,
                    true,
                    hot_tail_budget_bytes(s.meta.status),
                )
            {
                s.reached_start = false;
            }
            if let (Some(child), Some(anchor), Event::Update { update }) =
                (subagent_child, subagent_anchor, &envelope.event)
            {
                self.record_subagent_observation(session_id, child, anchor, update.clone());
            }
            (
                envelope,
                attention_changed,
                inputs_changed,
                native_wait_started,
                cleared_handoff,
            )
        };
        if cleared_handoff {
            self.emit_pending(session_id);
        }
        let seq = envelope.seq;
        self.finish_pushed_event(session_id, envelope, attention_changed, native_wait_started);
        if inputs_changed {
            self.broadcast_sidebar_parent_inputs(session_id);
        }
        Some(seq)
    }

    /// The carrying echo is still in the untrimmed tail. Order confirmation
    /// after its answer in the store writer's FIFO.
    fn confirm_sol_delivery(&self, session: &Session, envelope: &Envelope) {
        if !session.clear_pending
            && crate::sol_delegation_delivery::is_agent_output(&envelope.event)
        {
            self.update_sol_delegation_delivery(&envelope.session_id, |state| {
                crate::sol_delegation_delivery::confirm_on_agent_output(
                    state,
                    &session.log,
                    &envelope.event,
                )
            });
        }
    }

    fn persist_pushed_envelope_locked(
        &self,
        session_id: &str,
        s: &mut Session,
        seq: u64,
        envelope: &Envelope,
    ) {
        let durable_agent_session_id = is_user_message_chunk(envelope)
            .then(|| s.meta.agent_session_id.clone())
            .flatten();
        let turn_completion = if matches!(envelope.event, Event::TurnEnd { .. }) {
            Self::extract_turn_completion_in_session(session_id, s, envelope.seq)
        } else {
            None
        };
        let Some(tx) = self.inner.store_tx.as_ref() else {
            return;
        };
        if !tx.send(StoreWrite::AppendEvent(envelope.clone())) {
            s.unpersisted_min_seq = Some(
                s.unpersisted_min_seq
                    .map_or(seq, |existing| existing.min(seq)),
            );
        }
        if matches!(
            envelope.event,
            Event::Lifecycle {
                status: Status::Crashed,
                ..
            }
        ) {
            self.checkpoint_startup_history(s);
        }
        if let Some(completion) = turn_completion {
            let _ = tx.send(StoreWrite::RecordTurnCompletion(completion));
        }
        if let Some(agent_session_id) = durable_agent_session_id {
            if agent_session_id.contains('\0') {
                tracing::warn!(
                    session = %session_id,
                    "skipping malformed durable agent_session_id containing NUL byte"
                );
            } else {
                let _ = tx.send(StoreWrite::SetAgentSessionId {
                    session_id: session_id.to_owned(),
                    agent_session_id: Some(agent_session_id),
                });
            }
        }
    }

    pub(super) fn apply_canonical_hot_log(s: &mut Session, seq: u64, canonical: Envelope) {
        match s
            .log
            .binary_search_by_key(&canonical.seq, |entry| entry.seq)
        {
            Ok(index) => {
                s.log_bytes = s
                    .log_bytes
                    .saturating_sub(estimated_envelope_bytes(&s.log[index]))
                    .saturating_add(estimated_envelope_bytes(&canonical));
                s.log[index] = canonical;
            }
            Err(_) if canonical.seq == seq => {
                s.log_bytes = s
                    .log_bytes
                    .saturating_add(estimated_envelope_bytes(&canonical));
                s.log.push(canonical);
                s.event_count = s.event_count.saturating_add(1);
            }
            Err(_) => {}
        }
    }

    pub(super) fn finish_pushed_event(
        &self,
        session_id: &str,
        envelope: Envelope,
        attention_changed: bool,
        native_wait_started: bool,
    ) {
        self.observe_compaction(session_id, &envelope.event);
        if is_user_message_chunk(&envelope)
            && let Some(cmid) = envelope
                .cmid
                .as_deref()
                .filter(|id| crate::agent_model::is_runtime_ledger_notice_cmid(id))
        {
            self.clear_notice_claim(session_id, cmid);
        }
        self.publish_frame(Outbound::Event { envelope }, native_wait_started);
        if attention_changed {
            self.broadcast_session(session_id);
        }
    }
}

fn observe_activity(s: &mut Session, event: &Event) {
    if matches!(event, Event::TurnEnd { .. })
        || matches!(event, Event::Update { update } if matches!(update["sessionUpdate"].as_str(), Some("agent_message_chunk" | "agent_thought_chunk" | "usage_update" | "cowboy_cache_request_observed")))
    {
        s.last_model_activity = Some(std::time::Instant::now());
    }
    if counts_as_activity(event) {
        s.last_activity = std::time::Instant::now();
    }
}

fn stamp_subagent_snapshot(event: &mut Event, seq: u64, ending: Option<SubagentEnding>) {
    let Event::Update { update } = event else {
        return;
    };
    let Some(object) = update.as_object_mut() else {
        return;
    };
    // I2: order snapshots by Controller receipt seq.
    object.insert("observedSeq".to_owned(), serde_json::Value::from(seq));
    // One terminal occurrence keeps its seq through later metadata updates.
    let terminal = match ending {
        Some(SubagentEnding::Ended(terminal)) => Some(terminal),
        Some(SubagentEnding::AlreadyEnded(terminal)) => terminal,
        _ => None,
    };
    if let Some(terminal) = terminal {
        object.insert("terminalSeq".to_owned(), serde_json::Value::from(terminal));
    } else {
        object.remove("terminalSeq");
    }
}

fn native_wait_start(
    session: &Session,
    event: &Event,
    child: &str,
    transition: Option<SubagentEnding>,
) -> bool {
    let Some(SubagentEnding::Working {
        first_snapshot,
        after_idle,
    }) = transition
    else {
        return false;
    };
    if !matches!(event, Event::Update { update } if update["state"] == "running") {
        return false;
    }
    // Restarts may only warm a suffix of the durable transcript. An absent
    // mark can prove a first occurrence only with complete known history.
    after_idle
        || (first_snapshot
            && session.reached_start
            && session
                .log
                .iter()
                .all(|row| live_subagent_child(&row.event) != Some(child)))
}

fn live_subagent_child(event: &Event) -> Option<&str> {
    match event {
        Event::Update { update }
            if update
                .get("sessionUpdate")
                .and_then(serde_json::Value::as_str)
                == Some(crate::transcript_anchors::SUBAGENT_UPDATE) =>
        {
            update
                .get("sessionId")
                .and_then(serde_json::Value::as_str)
                .filter(|child| crate::transcript_anchors::valid_id(child))
        }
        _ => None,
    }
}

/// An idle sandboxed agent whose account-sandbox connection closed (the
/// daemon restarted for maintenance) ended without losing any work: record a
/// sleeping session, which the next prompt starts again, instead of a crash.
/// A loss during a turn or startup stays a crash.
pub(super) fn idle_sandbox_loss(
    was: Status,
    in_flight: bool,
    status: Status,
    detail: Option<&str>,
) -> bool {
    was == Status::Running
        && !in_flight
        && status == Status::Crashed
        && detail.is_some_and(|detail| {
            detail.starts_with("agent subprocess exited mid-session (account sandbox ")
        })
}

#[cfg(test)]
mod idle_sandbox_loss_tests {
    use super::*;

    #[test]
    fn only_an_idle_sandbox_connection_loss_becomes_a_sleep() {
        let lost = Some(
            "agent subprocess exited mid-session (account sandbox connection lost: writing to the account sandbox daemon: Broken pipe (os error 32))",
        );
        assert!(idle_sandbox_loss(
            Status::Running,
            false,
            Status::Crashed,
            lost
        ));
        assert!(!idle_sandbox_loss(
            Status::Busy,
            false,
            Status::Crashed,
            lost
        ));
        assert!(!idle_sandbox_loss(
            Status::Running,
            true,
            Status::Crashed,
            lost
        ));
        assert!(!idle_sandbox_loss(
            Status::Starting,
            false,
            Status::Crashed,
            lost
        ));
        assert!(!idle_sandbox_loss(
            Status::Running,
            false,
            Status::Crashed,
            Some("acp connection: x")
        ));
        assert!(!idle_sandbox_loss(
            Status::Running,
            false,
            Status::Exited,
            lost
        ));
    }

    #[test]
    fn a_hub_records_the_idle_loss_as_exited() {
        let hub = Hub::new();
        hub.create_local_session(
            "agy".to_owned(),
            "antigravity".to_owned(),
            "/tmp".to_owned(),
            "t".to_owned(),
            SessionOrigin::Web,
            false,
        );
        hub.set_status("agy", Status::Running, None);
        hub.set_status(
            "agy",
            Status::Crashed,
            Some(
                "agent subprocess exited mid-session (account sandbox unit cga-x ended (failed))"
                    .into(),
            ),
        );
        assert_eq!(hub.status("agy"), Some(Status::Exited));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::runtime_reconciliation_tests::restored_busy;

    #[test]
    fn live_frame_only_marks_proven_subagent_starts() {
        for complete_history in [true, false] {
            let hub = Hub::new();
            let mut session = restored_busy("parent");
            session.reached_start = complete_history;
            hub.restore_reconciling_runtime(vec![session]);
            let mut stream = hub.subscribe();
            for (revision, (state, incarnation, expected)) in [
                ("running", "worker", complete_history),
                ("running", "worker", false),
                ("idle", "worker", false),
                ("running", "worker", true),
                ("running", "reconnected-worker", false),
            ]
            .into_iter()
            .enumerate()
            {
                hub.push(
                    "parent",
                    Event::Update {
                        update: serde_json::json!({
                            "sessionUpdate": crate::transcript_anchors::SUBAGENT_UPDATE,
                            "sessionId": "child", "incarnation": incarnation,
                            "state": state, "revision": revision + 1,
                        }),
                    },
                );
                let frame = stream.try_recv().unwrap();
                assert_eq!(frame.native_wait_started(), expected);
                assert!(!frame.json().unwrap().contains("native_wait_started"));
            }
        }
    }

    #[test]
    fn terminal_metadata_updates_retain_canonical_terminal_seq_without_fabricating_one() {
        let hub = Hub::new();
        let mut session = restored_busy("parent");
        session.reached_start = true;
        hub.restore_reconciling_runtime(vec![session]);
        let mut stream = hub.subscribe();
        let mut push_snapshot = |child: &str, state: &str, rev: u64, summary: &str| {
            hub.push(
                "parent",
                Event::Update {
                    update: serde_json::json!({
                        "sessionUpdate": crate::transcript_anchors::SUBAGENT_UPDATE,
                        "sessionId": child, "incarnation": "worker",
                        "state": state, "revision": rev, "summary": summary,
                    }),
                },
            );
            let frame = stream.try_recv().unwrap();
            let Outbound::Event { envelope } = frame.outbound() else {
                panic!("expected event frame");
            };
            let Event::Update { update } = &envelope.event else {
                panic!("expected update event");
            };
            (
                envelope.seq,
                update["observedSeq"].as_u64(),
                update["terminalSeq"].as_u64(),
            )
        };
        let (_, _, running_terminal) = push_snapshot("child-live", "running", 1, "working");
        assert_eq!(running_terminal, None);
        let (ended_seq, obs1, term1) = push_snapshot("child-live", "idle", 2, "done");
        assert_eq!((obs1, term1), (Some(ended_seq), Some(ended_seq)));
        // Later terminal metadata updates retain the original terminalSeq atomically.
        let (meta_seq, obs2, term2) = push_snapshot("child-live", "idle", 3, "done with summary");
        assert_eq!((obs2, term2), (Some(meta_seq), Some(ended_seq)));
        assert_ne!(meta_seq, ended_seq);

        // Warmed legacy terminal mark without any sequence stays unstamped instead of
        // fabricating a new terminalSeq on every metadata update.
        hub.warm_subagent_marks(vec![(
            "parent".into(),
            crate::store::transcript_anchors::AnchoredRow {
                key: format!("{}child-legacy", crate::transcript_anchors::SUBAGENT_PREFIX),
                anchor_seq: 1,
                update: serde_json::json!({
                    "sessionUpdate": crate::transcript_anchors::SUBAGENT_UPDATE,
                    "sessionId": "child-legacy", "incarnation": "worker",
                    "state": "idle", "revision": 1, "summary": "legacy",
                }),
            },
        )]);
        // Even if an incoming legacy metadata update supplies its own
        // terminalSeq, Hub strips it when deriving None.
        hub.push(
            "parent",
            Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": crate::transcript_anchors::SUBAGENT_UPDATE,
                    "sessionId": "child-legacy", "incarnation": "worker",
                    "state": "idle", "revision": 2, "summary": "legacy metadata update",
                    "terminalSeq": 1,
                }),
            },
        );
        let frame = stream.try_recv().unwrap();
        let Outbound::Event { envelope } = frame.outbound() else {
            panic!("expected event frame");
        };
        let Event::Update { update } = &envelope.event else {
            panic!("expected update event");
        };
        assert_eq!(update["observedSeq"].as_u64(), Some(envelope.seq));
        assert_eq!(update.get("terminalSeq"), None);
    }
}

/// Whether `request_id`'s latest request already has its answer in `log`.
/// Walks back to the nearest row about that id: a resolution means answered,
/// the request itself (or no row at all) means this answer is the first.
fn permission_already_resolved<'a>(
    log: impl DoubleEndedIterator<Item = &'a Event>,
    request_id: &str,
) -> bool {
    log.rev()
        .find_map(|event| match event {
            Event::PermissionResolved {
                request_id: seen, ..
            } if seen == request_id => Some(true),
            Event::PermissionRequest {
                request_id: seen, ..
            } if seen == request_id => Some(false),
            _ => None,
        })
        .unwrap_or(false)
}

pub(super) fn is_user_message_chunk(envelope: &Envelope) -> bool {
    matches!(
        &envelope.event,
        Event::Update { update }
            if update.get("sessionUpdate").and_then(serde_json::Value::as_str)
                == Some("user_message_chunk")
    )
}

pub(super) fn is_turn_end(envelope: &Envelope) -> bool {
    matches!(envelope.event, Event::TurnEnd { .. })
}
