//! Post-ACK, generation-scoped `ScheduleWakeup` arming (`chg-0hf36e` §2).
//!
//! With a Store the live scheduler timer arms only after durable admission
//! (`Store::upsert_wakeup`) acknowledged `Ok(true)` for the session's current
//! `wakeup_generation`. A wakeup Trash refused never arms, so it cannot fire
//! after a later Restore, and an older admission's late ACK never replaces a
//! newer generation. Without a Store (in-memory mode) the timer arms at once.

use super::{Hub, PromptAdmission, Session, StoreWrite};
use crate::scheduler::ScheduleCmd;
use crate::store::{parse_persisted_in_flight_state, persisted_in_flight_key};

/// When the channel fills, keep at most one count and one timer per session.
/// A returned session's count must reach the scheduler before its timer.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum WaitingKey {
    Count(String),
    Timer(String),
}

pub(super) type Waiting = std::collections::BTreeMap<WaitingKey, ScheduleCmd>;

/// One due wakeup: the admitted generation and its scheduled time.
#[derive(Clone, Copy)]
pub(in crate::core) struct FiredWakeup {
    generation: u64,
    pub(in crate::core) fire_at_ms: i64,
}

impl FiredWakeup {
    /// Whether this is still the wakeup the session holds: no newer one is
    /// pending, and the session is neither trashed, closing nor handed over.
    pub(in crate::core) fn is_current(self, session: &Session) -> bool {
        is_current(session, self.generation)
    }
}

fn is_current(session: &Session, generation: u64) -> bool {
    session
        .committed_wakeup
        .as_ref()
        .is_some_and(|(committed, _, _)| *committed == generation)
        && session.pending_wakeup_generation.is_none()
        && session.meta.trashed_at_ms.is_none()
        // Queued now, it would leave after a restore. It stays recorded: the
        // restore settles it, or the end of a failed move arms it again.
        && !session.trash_pending
        && !session.meta.closing
        // The settlement hands it to the session that took over.
        && session.handoff_fences.superseded_by.is_none()
}

/// How long after a start a Machine may take to report its workers: the
/// `RUNTIME_RECONCILIATION_GRACE` of the server.
pub const WORKERS_BACK_MS: i64 = 45_000;

const RETIRED_TITLE: &str = "Scheduled wakeup not sent";
const RETIRED_DETAIL: &str = "The agent of this session wakes itself, so Matrix did not send a wakeup that was stored for it. Matrix knows of no running process that will wake for it. If the session does not go on, send it a message.";

impl Hub {
    /// Wire the background scheduler's hand-off channel (mirrors
    /// [`Self::set_dispatch_tx`]). Until set, [`Self::schedule_wakeup`] is a no-op.
    pub fn set_scheduler_tx(&self, tx: tokio::sync::mpsc::Sender<ScheduleCmd>) {
        *self.inner.scheduler_tx.lock() = Some(tx);
    }

    /// The Claude CLI wakes itself: a prompt of Matrix would be a second one.
    /// Whatever arms, moves or fires a wakeup asks this, also for one that an
    /// earlier release stored.
    #[must_use]
    pub fn wakes_itself(&self, session_id: &str) -> bool {
        let family = |provider: &str| crate::account_controls::custody_family(provider);
        self.session_account(session_id)
            .is_some_and(|(provider, _)| family(&provider) == "anthropic")
    }

    /// The end of a stored wakeup whose agent wakes itself. Nothing is sent.
    /// Whether a worker is there is known only once its Machine is back.
    fn retire_wakeup(&self, session_id: &str, generation: u64, fire_at_ms: i64, prompt: String) {
        if self.session_runtime_reconciliation_pending(session_id) {
            self.arm_wakeup_timer(session_id, generation, fire_at_ms, prompt);
        } else if self.clear_persisted_wakeup_if_current(session_id, generation) {
            tracing::info!(session = %session_id, "the agent wakes itself; dropped its stored wakeup");
            self.tell_wakeup_retired(session_id);
        }
    }

    /// Say so in the timeline, unless a worker is there that wakes itself.
    pub(in crate::core) fn tell_wakeup_retired(&self, session_id: &str) {
        let works = {
            let sessions = self.inner.sessions.lock();
            sessions.get(session_id).is_none_or(|session| {
                !super::rule_inputs::rule_status(session.meta.status).stopped()
                    || session.meta.recoverable_live_worker
            })
        };
        if !works {
            self.tell_wakeup_not_sent(session_id);
        }
    }

    pub(in crate::core) fn tell_wakeup_not_sent(&self, session_id: &str) {
        let update = serde_json::json!({
            "sessionUpdate": "notice",
            "severity": "warning",
            "title": RETIRED_TITLE,
            "description": RETIRED_DETAIL,
        });
        self.push(session_id, super::Event::Update { update });
        self.broadcast_session(session_id);
    }

    /// Re-arm a persisted wakeup on startup (absolute `fire_at_ms`, no re-persist
    /// — it's already in the DB). Already-overdue ones fire one at a time per account
    /// (catch-up for time the daemon was down). One whose agent wakes itself is
    /// armed too, to be retired when it is due and the workers are known.
    pub fn rearm_wakeup(&self, session_id: &str, fire_at_ms: i64, prompt: String) {
        // The actor has its own; that of the main Store is from before the move.
        if self.is_actor_session(session_id) {
            return;
        }
        let mut sessions = self.inner.sessions.lock();
        let generation = if let Some(session) = sessions.get_mut(session_id) {
            let generation = session.wakeup_generation;
            session.committed_wakeup = Some((generation, fire_at_ms, prompt.clone()));
            generation
        } else {
            0
        };
        drop(sessions);
        let known_at_ms = chrono::Utc::now().timestamp_millis() + WORKERS_BACK_MS;
        let at_ms = if self.wakes_itself(session_id) {
            fire_at_ms.max(known_at_ms)
        } else {
            fire_at_ms
        };
        self.arm_wakeup_timer(session_id, generation, at_ms, prompt);
    }

    /// Tell the scheduler a human turn arrived for a session, resetting its
    /// consecutive-wakeup runaway guard. No-op if the scheduler isn't wired.
    pub fn notify_human_turn(&self, session_id: &str) {
        self.lift_automatic_hold(session_id);
        self.person_acted_for_notices(session_id);
        let turn = crate::matrix_session_rules::session::Command::HumanTurn;
        self.tell_actor(session_id, turn);
        if let Some(tx) = self.inner.scheduler_tx.lock().as_ref() {
            let _ = tx.try_send(crate::scheduler::ScheduleCmd::HumanTurn {
                session_id: session_id.to_owned(),
            });
        }
    }

    /// Arm (replace) a session's pending `ScheduleWakeup` — `acp.rs` calls this
    /// when it intercepts the tool. `delay_seconds` is the agent-requested delay
    /// (clamped by the scheduler); the wakeup fires `prompt` as its own turn.
    /// Also persisted in the durable baseline so it survives a restart.
    pub fn schedule_wakeup(&self, session_id: &str, delay_seconds: i64, prompt: String) {
        let fire_at_ms = crate::scheduler::fire_at_from_delay(delay_seconds);
        self.schedule_wakeup_at(session_id, fire_at_ms, prompt);
    }

    /// The same with the time of the wakeup. An actor hears of it by a report,
    /// which is repeated until it is stored.
    pub fn schedule_wakeup_at(&self, session_id: &str, fire_at_ms: i64, prompt: String) {
        if let Some(report) = self.schedule_asked_wakeup(session_id, fire_at_ms, prompt, None) {
            self.report_to_actor(*report);
        }
    }

    /// A worker wakeup of an actor must be stored before acknowledging the
    /// event. Keep the chosen owner even if the session changes hands.
    pub(crate) fn schedule_asked_wakeup(
        &self,
        session_id: &str,
        fire_at_ms: i64,
        prompt: String,
        asked: Option<crate::matrix_session_rules::session::Asked>,
    ) -> Option<Box<super::ActorReport>> {
        if !self.actor_has_rows(session_id) {
            self.schedule_hub_wakeup(session_id, fire_at_ms, prompt);
            return None;
        }
        let rule = crate::matrix_session_rules::session::Command::ArmWakeup {
            id: format!("w-{}", uuid::Uuid::new_v4().simple()),
            at_ms: fire_at_ms,
            asked,
        };
        let late = super::Late {
            rule: rule.clone(),
            text: prompt,
            content: Vec::new(),
        };
        Some(Box::new(super::ActorReport {
            session: session_id.to_owned(),
            rule,
            generation: None,
            quiet: false,
            late: Some(Box::new(late)),
            stored: None,
        }))
    }

    /// A repeat while the actor is busy checks the same receipt. After a
    /// restart the actor recognizes the original worker epoch and sequence.
    pub(crate) async fn store_actor_wakeup(
        &self,
        mut report: super::ActorReport,
        epoch: &str,
        seq: u64,
    ) -> bool {
        let session = report.session.clone();
        let key = format!("wake/{epoch}/{seq}");
        self.is_return_stored(&session, &key, || {
            let (stored, heard) = tokio::sync::oneshot::channel();
            report.stored = Some(stored);
            self.report_to_actor(report);
            heard
        })
        .await
    }

    fn schedule_hub_wakeup(&self, session_id: &str, fire_at_ms: i64, prompt: String) {
        let Some(tx) = self.inner.store_tx.as_ref() else {
            let mut sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get_mut(session_id) else {
                return;
            };
            session.wakeup_generation += 1;
            let generation = session.wakeup_generation;
            session.pending_wakeup_generation = None;
            session.committed_wakeup = Some((generation, fire_at_ms, prompt.clone()));
            self.arm_wakeup_timer(session_id, generation, fire_at_ms, prompt);
            return;
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let acks = self.inner.store_acks.clone();
        let (ack_id, admitted) = acks.allocate();
        let generation = {
            let mut sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get_mut(session_id) else {
                acks.cancel(ack_id);
                return;
            };
            let generation = session.wakeup_generation + 1;
            // Enqueue under the session lock so Store FIFO order matches
            // generation order; a rejected enqueue leaves the prior admitted
            // wakeup intact.
            if !tx.send(StoreWrite::UpsertWakeup {
                session_id: session_id.to_owned(),
                fire_at_ms,
                prompt: prompt.clone(),
                generation,
                ack_id: Some(ack_id),
            }) {
                acks.cancel(ack_id);
                return;
            }
            session.wakeup_generation = generation;
            session.pending_wakeup_generation = Some(generation);
            generation
        };
        let hub = self.clone();
        let session_id = session_id.to_owned();
        runtime.spawn(async move {
            if matches!(admitted.await, Ok(Ok(true))) {
                hub.arm_wakeup_if_current(&session_id, generation, fire_at_ms, prompt);
            } else {
                hub.release_failed_pending_wakeup(&session_id, generation);
            }
        });
    }

    /// Whether the agent of this session waits to be woken, whoever has it.
    #[must_use]
    pub fn has_wakeup(&self, session_id: &str) -> bool {
        if let Some(view) = self.actor_view(session_id) {
            return view.wakeup.is_some();
        }
        let sessions = self.inner.sessions.lock();
        sessions
            .get(session_id)
            .is_some_and(|session| session.committed_wakeup.is_some())
    }

    /// The wakeup that a session brings back from its actor, and how many came
    /// before it since the owner's last turn. The timer is armed anew: one from
    /// before the move is stale.
    pub(in crate::core) fn returned_wakeup(
        &self,
        session_id: &str,
        wakeup: Option<(i64, String)>,
        unattended: u32,
    ) {
        self.send_wakeup(ScheduleCmd::Unattended {
            session_id: session_id.to_owned(),
            count: unattended,
        });
        let mut sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get_mut(session_id) else {
            return;
        };
        session.wakeup_generation += 1;
        let generation = session.wakeup_generation;
        session.pending_wakeup_generation = None;
        session.committed_wakeup = wakeup
            .clone()
            .map(|(at_ms, prompt)| (generation, at_ms, prompt));
        if let Some((at_ms, prompt)) = wakeup {
            self.arm_wakeup_timer(session_id, generation, at_ms, prompt);
        }
    }

    /// The session's current wakeup generation (`0` before any wakeup).
    #[must_use]
    pub fn wakeup_generation(&self, session_id: &str) -> Option<u64> {
        let sessions = self.inner.sessions.lock();
        sessions.get(session_id).map(|s| s.wakeup_generation)
    }

    /// Arm the live timer for a durably admitted wakeup, only while
    /// `generation` is still the session's current one and the session is
    /// neither in Trash, closing nor deleted. Returns whether it armed.
    pub fn arm_wakeup_if_current(
        &self,
        session_id: &str,
        generation: u64,
        fire_at_ms: i64,
        prompt: String,
    ) -> bool {
        let mut sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get_mut(session_id) else {
            return false;
        };
        let live = session.meta.trashed_at_ms.is_none() && !session.meta.closing;
        // A session trashed since keeps the wakeup too: its restore decides.
        if !session.meta.closing
            && session
                .committed_wakeup
                .as_ref()
                .is_none_or(|(committed_gen, _, _)| generation > *committed_gen)
        {
            // Record the highest durably admitted generation even if a newer
            // replacement is already pending, so a failed later replacement
            // restores this durable wakeup rather than an older one.
            session.committed_wakeup = Some((generation, fire_at_ms, prompt.clone()));
        }
        let latest = session.wakeup_generation == generation;
        if latest {
            session.pending_wakeup_generation = None;
        }
        let current = live && latest;
        if current {
            self.arm_wakeup_timer(session_id, generation, fire_at_ms, prompt);
        }
        current
    }

    /// Release a failed/rejected replacement wakeup and restore the previously
    /// committed wakeup timer if the session is still live.
    fn release_failed_pending_wakeup(&self, session_id: &str, generation: u64) {
        let mut sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get_mut(session_id) else {
            return;
        };
        if session.pending_wakeup_generation != Some(generation) {
            return;
        }
        session.pending_wakeup_generation = None;
        if session.meta.trashed_at_ms.is_none()
            && !session.meta.closing
            && let Some((committed_gen, fire_at_ms, prompt)) = session.committed_wakeup.clone()
        {
            self.arm_wakeup_timer(session_id, committed_gen, fire_at_ms, prompt);
        }
    }

    /// Clear a session's persisted wakeup only if `generation` is still its
    /// committed generation with no newer replacement pending (and the session
    /// is neither trashed nor closing). Returns whether the fired wakeup should
    /// submit.
    #[must_use]
    pub fn clear_persisted_wakeup_if_current(&self, session_id: &str, generation: u64) -> bool {
        let mut sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get_mut(session_id) else {
            return false;
        };
        let current = is_current(session, generation);
        if current {
            session.committed_wakeup = None;
            if let Some(tx) = self.inner.store_tx.as_ref() {
                let _ = tx.send(StoreWrite::DeleteWakeup {
                    session_id: session_id.to_owned(),
                });
            }
        }
        current
    }

    /// Submit a due wakeup as its own turn. Its record is deleted in the
    /// transaction that stores the prompt, and the prompt's id names the
    /// scheduled time, so a crash anywhere leaves one or the other and a
    /// replay finds the prompt it already produced. Returns whether this
    /// firing used up the wakeup and its turn: one that is retired takes none.
    pub fn fire_wakeup(&self, session_id: &str, generation: u64, prompt: String) -> bool {
        if self.missed_in_trash(session_id) {
            return false;
        }
        let fire_at_ms = {
            let sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get(session_id) else {
                return false;
            };
            match session.committed_wakeup.as_ref() {
                Some((_, at, _)) if is_current(session, generation) => *at,
                _ => return false,
            }
        };
        if self.wakes_itself(session_id) {
            self.retire_wakeup(session_id, generation, fire_at_ms, prompt);
            return false;
        }
        if self.is_managed_child(session_id) || self.is_automation_run(session_id) {
            // Another controller owns this conversation and refuses the prompt.
            return self.clear_persisted_wakeup_if_current(session_id, generation);
        }
        let cmid = format!(
            "{}{session_id}-{fire_at_ms}",
            crate::agent_model::WAKEUP_PREFIX
        );
        let fired = FiredWakeup {
            generation,
            fire_at_ms,
        };
        let admission =
            self.submit_automatic_firing(session_id, prompt, cmid, "schedule", Some(fired));
        match admission {
            PromptAdmission::Accepted { .. } => true,
            PromptAdmission::Duplicate => self.discard_wakeup(session_id, generation),
            PromptAdmission::Rejected => {
                tracing::warn!(session = %session_id, "scheduled wakeup not admitted; keeping it");
                false
            }
        }
    }

    /// The provider account a session's prompts count against.
    #[must_use]
    pub fn session_account(&self, session_id: &str) -> Option<(String, String)> {
        let sessions = self.inner.sessions.lock();
        sessions.get(session_id).map(|session| {
            (
                session.meta.provider.clone(),
                session.meta.provider_account_id.as_str().to_owned(),
            )
        })
    }

    /// Wakeups dispatched since the owner's last turn, from the durable
    /// dispatch records, for a scheduler that has not counted this session.
    #[must_use]
    pub fn unattended_wakeups(&self, session_id: &str) -> u32 {
        let sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get(session_id) else {
            return 0;
        };
        let records = || {
            session
                .dispatched_origins
                .values()
                .filter(|record| !record.undelivered_retired)
        };
        let order = |record: &crate::prompt_origin::PromptDispatchRecord| {
            (record.dispatch_seq, record.dispatched_at_ms)
        };
        let owner = records()
            .filter(|record| record.origin.is_owner())
            .map(order)
            .max();
        let count = records()
            .filter(|record| record.cmid.starts_with(crate::agent_model::WAKEUP_PREFIX))
            .filter(|record| owner.is_none_or(|owner| order(record) > owner))
            .count();
        u32::try_from(count).unwrap_or(u32::MAX)
    }

    /// Whether this wakeup's prompt already left the queue for a worker. Its
    /// id is not a client id, so ordinary submit deduplication ignores that.
    pub(in crate::core) fn wakeup_already_dispatched(
        &self,
        session_id: &str,
        session: &Session,
        cmid: &str,
    ) -> bool {
        let recorded = self.setting(&persisted_in_flight_key(session_id));
        session
            .dispatched_cmids
            .iter()
            .any(|seen| seen.cmid == cmid)
            || session
                .log
                .iter()
                .any(|entry| entry.cmid.as_deref() == Some(cmid))
            || Self::records_cmid(&parse_persisted_in_flight_state(recorded.as_ref()), cmid)
    }

    /// Drop a wakeup another session received. Returns whether none is left.
    pub(in crate::core) fn discard_wakeup(&self, session_id: &str, generation: u64) -> bool {
        let mut sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get_mut(session_id) else {
            return true;
        };
        if session.pending_wakeup_generation.is_some()
            || session
                .committed_wakeup
                .as_ref()
                .is_none_or(|(committed, _, _)| *committed != generation)
        {
            return false;
        }
        session.committed_wakeup = None;
        if let Some(tx) = self.inner.store_tx.as_ref() {
            let _ = tx.send(StoreWrite::DeleteWakeup {
                session_id: session_id.to_owned(),
            });
        }
        true
    }

    pub(in crate::core) fn arm_wakeup_timer(
        &self,
        session_id: &str,
        generation: u64,
        fire_at_ms: i64,
        prompt: String,
    ) {
        self.send_wakeup(ScheduleCmd::Arm {
            session_id: session_id.to_owned(),
            generation,
            fire_at_ms,
            prompt,
        });
    }

    fn send_wakeup(&self, cmd: ScheduleCmd) {
        let sender = self.inner.scheduler_tx.lock();
        let Some(tx) = sender.as_ref() else { return };
        let mut waiting = self.inner.waiting_wakeups.lock();
        if waiting.is_empty()
            && let Ok(slot) = tx.try_reserve()
        {
            slot.send(cmd);
            return;
        }
        let key = match &cmd {
            ScheduleCmd::Unattended { session_id, .. } => WaitingKey::Count(session_id.clone()),
            ScheduleCmd::Arm {
                session_id,
                generation,
                ..
            } => {
                let key = WaitingKey::Timer(session_id.clone());
                if let Some(ScheduleCmd::Arm {
                    generation: newer, ..
                }) = waiting.get(&key)
                    && newer > generation
                {
                    return;
                }
                key
            }
            _ => unreachable!("only wakeup commands wait here"),
        };
        waiting.insert(key, cmd);
    }

    /// The receiver calls this after freeing a slot. Never wait for room under
    /// the session lock, and never start a separate timer or dispatch task.
    pub(crate) fn refill_scheduler(&self) {
        let sender = self.inner.scheduler_tx.lock();
        let Some(tx) = sender.as_ref() else { return };
        let mut waiting = self.inner.waiting_wakeups.lock();
        while !waiting.is_empty() {
            let Ok(slot) = tx.try_reserve() else { break };
            if let Some((_, cmd)) = waiting.pop_first() {
                slot.send(cmd);
            }
        }
    }
}
