//! Feeds [`stop`]: a failed Claude session is started once by a prompt that no
//! person asked for. Its later wakeups, scheduled drafts and notices wait.

use super::*;
use crate::account_protection;
use crate::matrix_session_rules::session;
use stop::{Restart, Unasked};

/// Shown once in the timeline of a session whose automatic prompts wait. It is
/// a failure row of its own and never the reason of the failure before it.
pub(in crate::core) const HELD_DETAIL: &str = "The session failed again after an automatic restart. Its wakeups, scheduled drafts and notices wait until you send a message or retry.";

/// Why a program's draft or queued prompt stays where it is.
pub(in crate::core) const PROMPT_KEPT: &str = "The session failed, and this automatic prompt cannot start it again by itself. It is kept; send it yourself or retry the session.";

/// A wakeup or a scheduled draft that came due, or a program's retry of a
/// prompt that nobody asked for.
pub(in crate::core) fn is_timer(cmid: &str) -> bool {
    cmid.starts_with(crate::agent_model::WAKEUP_PREFIX)
        || cmid.starts_with(SCHED_PREFIX)
        || retry::by_program(cmid)
}

/// A wakeup, a scheduled draft or a completion notice.
#[must_use]
pub fn is_unasked(cmid: &str) -> bool {
    is_timer(cmid) || crate::agent_model::is_tracked_notice_cmid(cmid)
}

/// Who wants a prompt to leave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// The owner, or a program with a credential of the owner, with this client
    /// message id.
    Person(String),
    /// An agent, a call, an automation, or somebody who is not known.
    Other,
    /// See [`is_unasked`].
    Nobody,
}

impl Asked {
    #[must_use]
    pub fn of(cmid: Option<&str>, by: Option<&crate::prompt_origin::DeliveryOrigin>) -> Self {
        match cmid {
            Some(cmid) if is_unasked(cmid) => Self::Nobody,
            Some(cmid) if by.is_some_and(crate::prompt_origin::DeliveryOrigin::is_owner) => {
                Self::Person(cmid.to_owned())
            }
            _ => Self::Other,
        }
    }
}

tokio::task_local! {
    static SIGNED_IN: ();
}

/// How many prompts of each session [`Hub::sent_by_hand`] remembers. The first one
/// that leaves is what counts.
const SENT_BY_HAND: usize = 16;

/// Run `sends`, one submit of a person. `by_hand`: that person is signed in at a
/// browser or an app. The row that it adds to a queue is marked, under the lock that
/// adds it, so a submit that is refused or repeats another one marks nothing.
pub async fn signed_in<T>(by_hand: bool, sends: impl Future<Output = T>) -> T {
    if by_hand {
        SIGNED_IN.scope((), sends).await
    } else {
        sends.await
    }
}

/// What a start nobody asked for has to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::core) enum Start {
    Goes,
    /// `tell`: it is the first to wait, so the owner has to be told.
    Waits {
        tell: bool,
    },
}

/// Whether the starts of the session that nobody asked for are counted.
fn counted(meta: &SessionMeta) -> bool {
    let table = account_protection::of(&meta.provider, meta.provider_account_id.is_default());
    let older = meta.provider == "claude-code";
    account_protection::covers(
        "automatic_starts",
        &meta.provider,
        older,
        table.counts_restarts(),
    )
}

impl Hub {
    /// Who wants the first prompt in the queue to leave.
    #[must_use]
    pub fn asked_head(&self, session: &str) -> Asked {
        self.inspect_session(session, |s| {
            let head = s.queue.first();
            head.map(|head| Asked::of(head.cmid.as_deref(), head.initiator.as_ref()))
        })
        .flatten()
        .unwrap_or(Asked::Other)
    }

    /// Automatic prompts wait: the first one that somebody asked for passes them.
    pub fn pass_unasked(&self, session: &str) {
        self.reorder_queue_by(session, |queue| {
            let asked = |row: &QueuedMessage| !row.cmid.as_deref().is_some_and(is_unasked);
            let row = queue.iter().position(asked).filter(|row| *row > 0)?;
            Some(vec![queue[row].id.clone()])
        });
    }

    /// The same for a prompt that is on its way to the worker. That of an actor is
    /// no person's: it keeps its ID, but nothing says how it came.
    #[must_use]
    pub fn asked_dispatch(&self, session: &str, cmid: Option<&str>) -> Asked {
        let record = cmid.and_then(|cmid| self.prompt_dispatch_record(session, cmid));
        match Asked::of(cmid, record.map(|record| record.trigger).as_ref()) {
            Asked::Person(id) if self.actor_carries(session, &id) => Asked::Other,
            asked => asked,
        }
    }

    /// `row` is admitted now: remember it if a person sends it by hand.
    pub(in crate::core) fn note_by_hand(s: &mut Session, row: &QueuedMessage) {
        let owner = |by: &Option<crate::prompt_origin::DeliveryOrigin>| {
            by.as_ref()
                .is_some_and(crate::prompt_origin::DeliveryOrigin::is_owner)
        };
        if SIGNED_IN.try_with(|()| ()).is_ok()
            && owner(&row.origin)
            && owner(&row.initiator)
            && let Some(cmid) = &row.cmid
        {
            if s.sent_by_hand.len() == SENT_BY_HAND {
                s.sent_by_hand.pop_front();
            }
            s.sent_by_hand.push_back(cmid.clone());
        }
    }

    /// Whether the prompt `cmid` came from [`signed_in`], since this process began.
    #[must_use]
    pub fn sent_by_hand(&self, session: &str, cmid: &str) -> bool {
        self.inspect_session(session, |s| s.sent_by_hand.iter().any(|sent| sent == cmid))
            .unwrap_or(false)
    }

    fn automatic_restart(&self, session_id: &str) -> Option<Restart> {
        let key = format!(
            "{}{session_id}",
            settings_keys::SESSION_AUTOMATIC_RESTART_PREFIX
        );
        serde_json::from_value(self.setting(&key)?).ok()
    }

    fn save_automatic_restart(&self, session_id: &str, restart: Option<&Restart>) {
        self.set_setting(
            format!(
                "{}{session_id}",
                settings_keys::SESSION_AUTOMATIC_RESTART_PREFIX
            ),
            serde_json::json!(restart),
        );
    }

    fn unasked(&self, s: &Session, cmid: Option<&str>) -> Unasked {
        let Some(cmid) = cmid.filter(|cmid| is_unasked(cmid)) else {
            return Unasked::Free;
        };
        if !counted(&s.meta) {
            return Unasked::Free;
        }
        let restart = self.automatic_restart(&s.meta.id);
        s.exit_flags
            .unasked(rule_status(s.meta.status), restart.as_ref(), cmid)
    }

    /// Ask for a start of prompt `cmid` by nobody. One that `leaves` now is
    /// counted before it can reach a worker.
    pub(in crate::core) fn start_unasked(
        &self,
        s: &Session,
        cmid: Option<&str>,
        leaves: bool,
    ) -> Start {
        let id = &s.meta.id;
        match self.unasked(s, cmid) {
            Unasked::Free => Start::Goes,
            Unasked::Counted => {
                if leaves {
                    let restart = Restart {
                        cmid: cmid.unwrap_or_default().to_owned(),
                        started: false,
                        held: false,
                    };
                    self.save_automatic_restart(id, Some(&restart));
                }
                Start::Goes
            }
            Unasked::Held => {
                let restart = self.automatic_restart(id).filter(|restart| !restart.held);
                let tell = restart.is_some();
                if let Some(mut restart) = restart {
                    restart.held = true;
                    self.save_automatic_restart(id, Some(&restart));
                }
                Start::Waits { tell }
            }
        }
    }

    /// Whether a program may not send `draft`, a prompt nobody asked for that
    /// went back to the drafts. After a failure it only takes the one start,
    /// and does not wait in the queue, where a new message ID would hide what
    /// it is. An owner may always send it.
    pub(in crate::core) fn refuses_draft(
        &self,
        s: &Session,
        draft: &QueuedMessage,
        by: &crate::prompt_origin::DeliveryOrigin,
        leaves: impl FnOnce() -> bool,
    ) -> bool {
        let own = draft.cmid.as_deref();
        let own = own.map(|id| id.strip_prefix("recovery-").unwrap_or(id));
        !by.is_owner()
            && match self.unasked(s, own) {
                Unasked::Free => false,
                Unasked::Counted => !leaves(),
                Unasked::Held => true,
            }
    }

    /// Whether `by`, who is not the owner, may not start with prompt `cmid`,
    /// because the one start after the failure is used.
    pub(in crate::core) fn refuses_start(
        &self,
        s: &Session,
        cmid: Option<&str>,
        by: &crate::prompt_origin::DeliveryOrigin,
    ) -> bool {
        !by.is_owner() && self.unasked(s, cmid) == Unasked::Held
    }

    /// Whether a program retries a prompt that nobody asked for, or has nothing
    /// to retry, for example while the prompt still counts as on its way. That
    /// is decided on before anything prepares a worker for it.
    pub fn retry_decides_first(
        &self,
        session_id: &str,
        caller: &crate::prompt_origin::RequestCaller,
        resolved_original: Option<&(String, crate::prompt_origin::DeliveryOrigin)>,
    ) -> bool {
        let counted = self.inspect_session(session_id, |s| counted(&s.meta));
        if caller.is_person() || counted != Some(true) {
            return false;
        }
        // Only the actor knows whether the one start is used.
        if self.is_actor_session(session_id) {
            return true;
        }
        let queued = |id: Option<String>| {
            let (queue, _) = self.queue_and_drafts(session_id, |_| true)?;
            let mut rows = queue.into_iter();
            rows.find(|row| id.as_ref().is_none_or(|id| row.id == *id))?
                .cmid
        };
        let cmid = match self.plan_retry(session_id, caller, resolved_original.cloned()) {
            Retry::Nothing => return true,
            Retry::SendHead => queued(None),
            Retry::SendQueued(id) => queued(Some(id)),
            Retry::Again { cmid, .. } => Some(cmid),
        };
        // Without a prompt in the queue there is nothing to retry either.
        cmid.as_deref().is_none_or(is_unasked)
    }

    /// The end of the message ID of a retry by `caller` of the prompt `cmid`:
    /// it tells for good that nobody asked for that prompt. A prompt that is
    /// not known, or that follows the counted start, is taken for one.
    pub(super) fn retry_mark(
        &self,
        s: &Session,
        cmid: Option<&str>,
        caller: &crate::prompt_origin::RequestCaller,
    ) -> &'static str {
        let program = !caller.is_person();
        let unasked = cmid.map_or(program, |cmid| is_unasked(cmid) || retry::of_unasked(cmid));
        let after = || program && self.automatic_restart(&s.meta.id).is_some();
        match (counted(&s.meta), program) {
            (true, true) if unasked || after() => retry::BY_PROGRAM,
            (true, false) if unasked => retry::BY_PERSON,
            _ => "",
        }
    }

    /// Whether a program may not send the queued prompt `row` now, one that
    /// nobody asked for ([`Self::refuses_draft`]). The row stays as it is.
    pub(in crate::core) fn refuses_send_now(
        &self,
        session_id: &str,
        row: &str,
        caller: &crate::prompt_origin::RequestCaller,
        command: Option<&str>,
        may_leave: bool,
    ) -> bool {
        let by = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
        let wired = may_leave && self.inner.dispatch_tx.lock().is_some();
        let refused = self.inspect_session(session_id, |s| {
            let row = s.queue.iter().find(|queued| queued.id == row)?;
            let leaves = || wired && self.leaves_if_asked(session_id, s, row);
            Some(self.refuses_draft(s, row, &by, leaves))
        });
        let refused = refused.flatten().unwrap_or(false);
        if refused {
            self.tell_prompt_kept(session_id, command);
        }
        refused
    }

    pub(in crate::core) fn tell_prompt_kept(&self, session_id: &str, command: Option<&str>) {
        if let Some(command) = command {
            self.command_result(session_id, command, CommandOutcome::Rejected, PROMPT_KEPT);
        }
        self.broadcast_error(Some(session_id.to_owned()), PROMPT_KEPT.to_owned());
    }

    /// The counted start reached its worker: another failure is a new one.
    pub(in crate::core) fn automatic_restart_started(&self, session_id: &str) {
        if let Some(mut restart) = self.automatic_restart(session_id)
            && !restart.started
        {
            restart.started = true;
            self.save_automatic_restart(session_id, Some(&restart));
        }
    }

    /// Tell the owner about the `first` prompt that waits, without the session
    /// lock.
    pub(in crate::core) fn tell_automatic_hold(&self, session_id: &str, first: bool) {
        if !first {
            return;
        }
        self.push(
            session_id,
            Event::Lifecycle {
                status: Status::Crashed,
                detail: Some(HELD_DETAIL.to_owned()),
            },
        );
        self.broadcast_session(session_id);
    }

    /// Whether a message of the owner goes ahead of the queued notices.
    pub(in crate::core) fn passes_notices(
        &self,
        s: &Session,
        origin: &crate::prompt_origin::DeliveryOrigin,
    ) -> bool {
        origin.is_owner() && self.automatic_restart(&s.meta.id).is_some()
    }

    pub(in crate::core) fn only_unasked_rows(s: &Session) -> bool {
        s.queue
            .iter()
            .all(|row| row.cmid.as_deref().is_some_and(is_unasked))
    }

    /// Queue a new prompt in `front`, last, or ahead of the notices it passes.
    pub(in crate::core) fn queue_row(
        s: &mut Session,
        row: QueuedMessage,
        front: bool,
        passes: bool,
    ) {
        let asked = |row: &QueuedMessage| !row.cmid.as_deref().is_some_and(is_unasked);
        let at = if front {
            0
        } else if passes {
            s.queue.iter().rposition(asked).map_or(0, |last| last + 1)
        } else {
            s.queue.len()
        };
        s.queue.insert(at, row);
    }

    /// An owner acted or a turn ended normally: the count starts again, and
    /// the timers that waited are due. Queued notices follow with the queue.
    /// A stop from before is over as well; a new one is noted after this.
    pub fn lift_automatic_hold(&self, session_id: &str) {
        self.tell_actor(session_id, session::Command::LiftHold);
        self.lift_hold(session_id);
    }

    pub(in crate::core) fn lift_hold(&self, session_id: &str) {
        self.forget_stop_asked(session_id);
        let (wakeup, drafts) = {
            let sessions = self.inner.sessions.lock();
            let Some(restart) = self.automatic_restart(session_id) else {
                return;
            };
            self.save_automatic_restart(session_id, None);
            let Some(s) = sessions.get(session_id).filter(|_| restart.held) else {
                return;
            };
            let now = now_ms();
            let wakeup = s
                .committed_wakeup
                .clone()
                .filter(|(_, at, _)| *at <= now && s.pending_wakeup_generation.is_none());
            let drafts: Vec<(String, i64)> = s
                .drafts
                .iter()
                .filter_map(|draft| Some((draft.id.clone(), draft.schedule.as_ref()?.fire_at_ms)))
                .filter(|(_, at)| *at <= now)
                .collect();
            (wakeup, drafts)
        };
        if let Some((generation, at, prompt)) = wakeup {
            self.arm_wakeup_timer(session_id, generation, at, prompt);
        }
        for (draft, at) in drafts {
            self.arm_draft_timer(session_id, &draft, at);
        }
    }
}

#[cfg(test)]
#[path = "automatic_restart_tests.rs"]
mod tests;
