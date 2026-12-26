//! Prompts handed to a Machine whose fate nobody will tell any more: those of
//! an earlier Controller process, and those of this one whose worker is gone.
//! Their in-flight record is the only place that has the
//! text, and nobody sees it. Once the Machine has told what it knows, each is
//! in the transcript or becomes a recovery draft. None is sent from here.
use std::collections::HashMap;

use super::{Hub, SessionMeta};
use crate::agent_model::is_runtime_ledger_notice_cmid;
use crate::runtime_wire::{WorkerSnapshot, WorkerState};
use crate::store::{
    InFlightPromptMutation, PersistedInFlightRow, parse_persisted_in_flight_state,
    persisted_in_flight_key,
};

/// What is known about the worker of a session.
pub enum HandoffOwner {
    /// Its Machine may still report one.
    Unknown,
    /// Its Machine reported none, or did not come back in time.
    Gone,
    Reported(Box<WorkerSnapshot>),
}

impl HandoffOwner {
    /// Whether the worker can still show that it has a prompt of whatever turn.
    #[must_use]
    pub fn may_have_any(&self) -> bool {
        match self {
            Self::Reported(worker) if worker.current_turn_id.is_some() => {
                !matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)
                    || worker.crashed_drain_active
            }
            _ => self.may_have(""),
        }
    }

    /// Whether the worker can still show that it has the prompt of `turn`.
    fn may_have(&self, turn: &str) -> bool {
        match self {
            Self::Unknown => true,
            Self::Gone => false,
            Self::Reported(worker) => {
                worker.crashed_drain_active
                    || (!matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)
                        && (worker.state == WorkerState::Starting
                            || worker.pending_prompt_count > 0
                            || worker.current_turn_id.as_deref() == Some(turn)))
            }
        }
    }
}

/// A draft as it was made here.
pub(super) struct Draft {
    pub id: String,
    pub text: String,
    pub content: Vec<serde_json::Value>,
}

/// By session and the message ID under which the prompt left. An entry is made
/// with its draft, under the lock of the sessions.
pub(super) type Drafts = parking_lot::Mutex<HashMap<(String, String), Draft>>;

/// What this process knows about the handed over prompts of the sessions.
#[derive(Default)]
pub(super) struct Left {
    /// By session, then by command. The entries of a session are touched only for a change
    /// of that session, however many others wait.
    known: parking_lot::Mutex<HashMap<String, HashMap<String, Known>>>,
    /// How many entries were looked at to forget them.
    #[cfg(test)]
    visited: std::sync::atomic::AtomicUsize,
    more: tokio::sync::Notify,
    /// The same for a notice.
    notices: tokio::sync::Notify,
    /// The sessions that have in-flight records, so that nobody walks through all sessions
    /// to find them. One that has none any more goes when somebody looks. Changed only
    /// while the settings are locked.
    open: parking_lot::Mutex<std::collections::BTreeSet<String>>,
}

#[derive(Default)]
struct Known {
    /// No worker has the prompt any more.
    left: bool,
    /// Since when a notice waits, once the log has a reason.
    since: Option<std::time::Instant>,
    /// The reasons that the log has.
    told: Vec<&'static str>,
}

impl Left {
    fn forget(&self, session_id: &str, command_id: &str) {
        let mut known = self.known.lock();
        if let Some(of_session) = known.get_mut(session_id) {
            of_session.remove(command_id);
            if of_session.is_empty() {
                known.remove(session_id);
            }
        }
    }
}

#[derive(serde::Deserialize)]
struct Handoff {
    turn_id: String,
    cmid: String,
    content: Vec<serde_json::Value>,
    #[serde(default)]
    dispatch_boot_id: Option<String>,
    #[serde(default)]
    origin: Option<crate::prompt_origin::DeliveryOrigin>,
    #[serde(default)]
    initiator: Option<crate::prompt_origin::DeliveryOrigin>,
    /// Set for a prompt that the actor of the session sent.
    #[serde(default)]
    actor_attempt: Option<String>,
}

/// A prompt of the Controller itself is recovered by the ledger that made it.
fn has_ledger(cmid: &str) -> bool {
    crate::agent_model::is_runtime_reserved_notice_cmid(cmid)
        || cmid.starts_with(super::MANAGED_CALL_CMID_PREFIX)
        || cmid.starts_with(crate::agent_model::PEER_NOTICE_PREFIX)
        || crate::agent_model::is_peer_reminder_cmid(cmid)
        // The prompt of a superagent.
        || (Hub::tracks_delivery(cmid) && !Hub::is_client_cmid(cmid))
}

impl Handoff {
    /// Whether somebody else finds out what became of it. An actor has every prompt
    /// that it sends as its own, whoever wrote it, except one of the superagent, which
    /// is never sent again.
    fn has_keeper(&self) -> bool {
        let supervised = || self.cmid.starts_with(crate::superagent::PROMPT_PREFIX);
        has_ledger(&self.cmid) && (self.actor_attempt.is_none() || supervised())
    }
}

/// Such a prompt, as its in-flight record has it.
pub struct LostHandoff {
    pub session: SessionMeta,
    command_id: String,
    handoff: Handoff,
    /// This process saw its worker end.
    left: bool,
}

impl LostHandoff {
    #[must_use]
    pub fn cmid(&self) -> &str {
        &self.handoff.cmid
    }

    /// Whether this process saw the worker end that had it.
    #[must_use]
    pub const fn is_left(&self) -> bool {
        self.left
    }

    /// The message IDs under which it can have left.
    #[must_use]
    pub fn left_as(&self) -> Vec<String> {
        let attempt = self.handoff.actor_attempt.iter();
        attempt.chain([&self.handoff.cmid]).cloned().collect()
    }

    /// Whether it is one of these attempts of an actor.
    #[must_use]
    pub fn is_attempt(&self, sought: &[String]) -> bool {
        let attempt = self.handoff.actor_attempt.as_ref();
        attempt.is_some_and(|attempt| sought.contains(attempt))
    }
}

impl Hub {
    /// The worker of a session is gone. What it had accepted and never showed is
    /// looked for from now on. `waits`: a command that no worker has accepted yet.
    pub fn worker_left(&self, session_id: &str, waits: impl Fn(&str) -> bool) {
        let stored = self.setting(&persisted_in_flight_key(session_id));
        let (mut found, mut notices) = (false, false);
        for row in parse_persisted_in_flight_state(stored.as_ref()).prompts {
            let ours = serde_json::from_value::<Handoff>(row.prompt).ok();
            let ours = ours.filter(|handoff| {
                handoff.dispatch_boot_id.as_deref() == Some(self.boot_id())
                    && (!handoff.has_keeper() || is_runtime_ledger_notice_cmid(&handoff.cmid))
            });
            if let Some(handoff) = ours
                && !waits(&row.command_id)
            {
                let mut known = self.inner.left_handoffs.known.lock();
                let of_session = known.entry(session_id.to_owned()).or_default();
                let one = of_session.entry(row.command_id).or_default();
                if !std::mem::replace(&mut one.left, true) {
                    // The notice of an actor is both: its actor asks for it too.
                    found |= !handoff.has_keeper();
                    notices |= is_runtime_ledger_notice_cmid(&handoff.cmid);
                }
            }
        }
        if found {
            self.inner.left_handoffs.more.notify_one();
        }
        if notices {
            self.inner.left_handoffs.notices.notify_one();
        }
    }

    /// Until a worker has left a prompt of this process.
    pub async fn handoff_left(&self) {
        self.inner.left_handoffs.more.notified().await;
    }

    /// Until a worker has left a notice of this process. A round of its connection finds it.
    pub async fn notice_left(&self) {
        self.inner.left_handoffs.notices.notified().await;
    }

    /// This session has an in-flight record now. The settings are still locked.
    pub(super) fn note_open_handoff(&self, session_id: &str) {
        let mut open = self.inner.left_handoffs.open.lock();
        if !open.contains(session_id) {
            open.insert(session_id.to_owned());
        }
    }

    /// Forget what is known about the commands of a session that have no record any more.
    /// These are its records now. The settings are still locked.
    pub(super) fn forget_ended_handoffs(&self, session_id: &str, rows: &[PersistedInFlightRow]) {
        let left = &self.inner.left_handoffs;
        let mut known = left.known.lock();
        let Some(of_session) = known.get_mut(session_id) else {
            return;
        };
        of_session.retain(|command, _| {
            #[cfg(test)]
            left.visited
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            rows.iter().any(|row| row.command_id == *command)
        });
        if of_session.is_empty() {
            known.remove(session_id);
        }
    }

    /// Load settings, with the in-flight records among them.
    pub(super) fn extend_settings(
        &self,
        settings: &mut HashMap<String, serde_json::Value>,
        entries: Vec<(String, serde_json::Value)>,
    ) {
        for (key, value) in &entries {
            let session = key.strip_prefix(super::settings_keys::SESSION_IN_FLIGHT_PROMPTS_PREFIX);
            if let Some(session) = session.filter(|_| !value.is_null()) {
                self.note_open_handoff(session);
            }
        }
        settings.extend(entries);
    }

    /// The first session with in-flight records behind `after`, by ID.
    pub(crate) fn next_open_handoff(&self, after: Option<&str>) -> Option<String> {
        use std::ops::Bound::{Excluded, Unbounded};
        let open = self.inner.left_handoffs.open.lock();
        let from = after.map_or(Unbounded, Excluded);
        open.range::<str, _>((from, Unbounded)).next().cloned()
    }

    /// The in-flight records of a session, if it is one of this Machine.
    pub(crate) fn handoffs_on(&self, session_id: &str, machine: &str) -> Vec<PersistedInFlightRow> {
        let there = self.inspect_session(session_id, |s| s.meta.machine_id == machine);
        let key = persisted_in_flight_key(session_id);
        let rows = {
            let settings = self.inner.settings.lock();
            let rows = parse_persisted_in_flight_state(settings.get(&key)).prompts;
            if rows.is_empty() {
                self.inner.left_handoffs.open.lock().remove(session_id);
            }
            self.forget_ended_handoffs(session_id, &rows);
            rows
        };
        if there == Some(true) {
            rows
        } else {
            Vec::new()
        }
    }

    /// How long the notice of this command has been known to wait, None if not before now,
    /// and whether the log has this reason already.
    pub(crate) fn has_waited(
        &self,
        session_id: &str,
        command_id: &str,
        why: &'static str,
    ) -> (Option<std::time::Duration>, bool) {
        let mut known = self.inner.left_handoffs.known.lock();
        let of_session = known.entry(session_id.to_owned()).or_default();
        let one = of_session.entry(command_id.to_owned()).or_default();
        let waited = one.since.map(|since| since.elapsed());
        one.since.get_or_insert_with(std::time::Instant::now);
        let has_reason = one.told.contains(&why);
        if !has_reason {
            one.told.push(why);
        }
        (waited, has_reason)
    }

    /// How many commands something is noted about, and how many were looked at so far to
    /// forget them.
    #[cfg(test)]
    pub(crate) fn known_handoffs(&self) -> (usize, usize) {
        let left = &self.inner.left_handoffs;
        let visited = left.visited.load(std::sync::atomic::Ordering::Relaxed);
        let known = left.known.lock();
        (known.values().map(HashMap::len).sum(), visited)
    }

    /// The notice of this command no longer waits.
    pub(crate) fn has_told(&self, session_id: &str, command_id: &str) {
        self.inner.left_handoffs.forget(session_id, command_id);
    }

    /// Whether this process saw the worker end that had accepted the command.
    pub(crate) fn is_left(&self, session_id: &str, command_id: &str) -> bool {
        let known = self.inner.left_handoffs.known.lock();
        let one = known
            .get(session_id)
            .and_then(|commands| commands.get(command_id));
        one.is_some_and(|one| one.left)
    }

    /// Every such prompt whose fate is still open here. A cold session does
    /// not know what its transcript has: ask that before giving one up.
    ///
    /// Those of an actor's session are not among them: see
    /// [`Self::lost_actor_handoffs`].
    pub fn lost_handoffs(&self) -> Vec<LostHandoff> {
        let mut sessions = self.session_list();
        sessions.retain(|session| !self.is_actor_session(&session.id));
        let mut lost = self.lost_in(sessions);
        // The session came back from its actor, which kept what was open.
        lost.retain(|lost| !has_ledger(lost.cmid()));
        lost
    }

    /// The same for the session of an actor. What becomes of them is up to it.
    #[must_use]
    pub fn lost_actor_handoffs(&self, session_id: &str) -> Vec<LostHandoff> {
        let session = self.session_info(session_id).map(|info| info.meta);
        self.lost_in(session.into_iter().collect())
    }

    /// The transcript has nothing of this prompt of an actor. The receiver
    /// hears when the actor has stored it as a draft, or knows better. It may
    /// also be one that the Hub sent before the actor had the session.
    pub fn park_actor_handoff(&self, lost: &LostHandoff) -> tokio::sync::oneshot::Receiver<()> {
        let handoff = &lost.handoff;
        let sent_by_hub = handoff.actor_attempt.is_none();
        let prompt = super::ActorEvidence {
            attempt: handoff.actor_attempt.clone().unwrap_or_default(),
            cmid: Some(handoff.cmid.clone()),
            content: handoff.content.clone(),
            origin: handoff.origin.clone(),
            initiator: handoff.initiator.clone(),
        };
        if sent_by_hub {
            let (session, command) = (&lost.session.id, &lost.command_id);
            return self.leave_to_actor(session, command, &prompt, None, true);
        }
        self.park_with_actor(&lost.session.id, &prompt)
    }

    fn lost_in(&self, sessions: Vec<SessionMeta>) -> Vec<LostHandoff> {
        let mut lost = Vec::new();
        for session in sessions {
            let stored = self.setting(&persisted_in_flight_key(&session.id));
            for row in parse_persisted_in_flight_state(stored.as_ref()).prompts {
                let Ok(handoff) = serde_json::from_value::<Handoff>(row.prompt) else {
                    continue;
                };
                let left = self.is_left(&session.id, &row.command_id);
                let ours = handoff.dispatch_boot_id.as_deref() == Some(self.boot_id());
                if (ours && !left) || handoff.has_keeper() {
                    continue;
                }
                let one = LostHandoff {
                    session: session.clone(),
                    command_id: row.command_id,
                    handoff,
                    left,
                };
                if self.is_cmid_already_echoed(&session.id, one.cmid())
                    || self.recovery_draft_stored(&session.id, one.cmid())
                {
                    self.retire_lost_handoff(&one);
                } else {
                    lost.push(one);
                }
            }
        }
        lost
    }

    /// Whether its worker, output that the Machine keeps, or the draft on its way
    /// to the store decides.
    #[must_use]
    pub fn lost_handoff_waits(&self, lost: &LostHandoff, owner: &HandoffOwner) -> bool {
        self.misses_output(&lost.session.id)
            || self.is_cmid_parked_or_fenced(&lost.session.id, lost.cmid())
            || if lost.left {
                // Another worker may be there by now, and never had it.
                matches!(owner, HandoffOwner::Reported(worker) if worker.crashed_drain_active)
            } else {
                owner.may_have(&lost.handoff.turn_id)
            }
    }

    /// The prompt is in the transcript or in a stored draft.
    pub fn retire_lost_handoff(&self, lost: &LostHandoff) {
        // The echo or the draft answers a cancel that came too late.
        self.forget_cancel(&lost.session.id, lost.cmid());
        let (session, command) = (&lost.session.id, &lost.command_id);
        self.inner.left_handoffs.forget(session, command);
        self.retire_handoff(&lost.session.id, Some(&lost.command_id));
    }

    /// The text of this command's prompt is stored elsewhere, or nobody needs it.
    pub(super) fn retire_handoff(&self, session: &str, command: Option<&str>) {
        if let Some(command) = command {
            let command_id = command.to_owned();
            let retired = InFlightPromptMutation::RetireCommand { command_id };
            self.mutate_in_flight_prompts(session, retired);
        }
    }

    /// The Machine refused a command that this process does not know. What it wrote to
    /// a session stays on record for [`Self::lost_handoffs`], and a completion notice for
    /// the search that ends it. Any other prompt of the Controller itself is settled by
    /// the ledger that made it, unless an actor sent it.
    pub(crate) fn unknown_refused(&self, session: &str, command: &str) {
        let stored = self.setting(&persisted_in_flight_key(session));
        let of_ledger = parse_persisted_in_flight_state(stored.as_ref())
            .prompts
            .into_iter()
            .filter(|row| row.command_id == command)
            .filter_map(|row| serde_json::from_value::<Handoff>(row.prompt).ok())
            .any(|sent| sent.has_keeper() && !is_runtime_ledger_notice_cmid(&sent.cmid));
        if of_ledger {
            self.retire_handoff(session, Some(command));
        }
    }

    /// The transcript does not have it. The prompt keeps its record until the
    /// draft is stored. The draft answers a cancel.
    pub fn park_lost_handoff(&self, lost: LostHandoff) {
        let LostHandoff {
            session,
            handoff,
            left,
            ..
        } = lost;
        let session = session.id.as_str();
        // The worker may have spoken while the transcript was read.
        if !self.handed_over(session, &handoff.cmid)
            || self.is_cmid_already_echoed(session, &handoff.cmid)
        {
            return;
        }
        let cmid = Some(handoff.cmid);
        let content = crate::session_context::without_preamble(
            self,
            session,
            cmid.as_deref(),
            handoff.content,
        );
        let text = content
            .iter()
            .filter_map(|part| part.get("text")?.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        self.park_recovery_draft(session, text, content, cmid);
        let reason = if left {
            "The agent stopped before it showed this prompt; retained as draft"
        } else {
            "Matrix stopped before it knew whether this prompt was delivered; retained as draft"
        };
        self.broadcast_error(Some(session.to_owned()), reason.to_owned());
    }

    /// The transcript shows the prompt now: its draft is a duplicate, unless the
    /// owner changed it. Only the process that made it knows it.
    pub(crate) fn withdraw_echoed_draft(&self, session: &str, cmid: &str) {
        if self.is_actor_session(session) {
            return self.withdraw_shown_draft(session, cmid);
        }
        let key = (session.to_owned(), cmid.to_owned());
        let made = self.inner.lost_drafts.lock().remove(&key);
        if let Some(draft) = made {
            self.remove_draft_if_unchanged(session, &draft.id, &draft.text, &draft.content);
        }
    }

    /// The same for an actor's prompt once its draft is stored: the echo can have
    /// come before that.
    pub fn withdraw_echoed_drafts(&self, session: &str, left_as: &[String]) {
        for cmid in left_as {
            self.withdraw_echoed_draft(session, cmid);
        }
    }

    /// Parked, and the store does not have the draft yet.
    pub(crate) fn is_draft_on_its_way(&self, session: &str, cmid: &str) -> bool {
        self.is_cmid_parked_or_fenced(session, cmid) && !self.recovery_draft_stored(session, cmid)
    }

    /// Unlike [`Self::is_cmid_parked_or_fenced`], not before the store has it.
    fn recovery_draft_stored(&self, session: &str, cmid: &str) -> bool {
        self.inspect_session(session, |s| {
            s.drafts.iter().any(|row| row.cmid.as_deref() == Some(cmid))
                || self.actor_parks(s, cmid)
                || s.committed_parked_cmids.iter().any(|parked| parked == cmid)
                || s.dispatched_origins
                    .get(cmid)
                    .is_some_and(|record| record.undelivered_retired)
        })
        .unwrap_or(false)
    }
}
