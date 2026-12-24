//! Feeds [`stop`]: a failed Claude session is started once by a prompt that no
//! person asked for. Its later wakeups, scheduled drafts and notices wait.

use super::*;
use crate::matrix_session_rules::session;
use stop::{Restart, Unasked};

/// Shown once in the timeline of a session whose automatic prompts wait. It is
/// a failure row of its own and never the reason of the failure before it.
pub(in crate::core) const HELD_DETAIL: &str = "The session failed again after an automatic restart. Its wakeups, scheduled drafts and notices wait until you send a message or retry.";

/// Why a program's draft stays one.
pub(in crate::core) const DRAFT_HELD: &str = "The session failed, and this scheduled prompt cannot start it again by itself. The draft is kept; send it yourself or retry the session.";

/// A wakeup or a scheduled draft that came due.
pub(super) fn is_timer(cmid: &str) -> bool {
    cmid.starts_with(crate::agent_model::WAKEUP_PREFIX) || cmid.starts_with(SCHED_PREFIX)
}

/// A wakeup, a scheduled draft or a completion notice.
fn is_unasked(cmid: &str) -> bool {
    is_timer(cmid) || crate::agent_model::is_tracked_notice_cmid(cmid)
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

impl Hub {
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
        if s.meta.provider != "claude-code" {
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
