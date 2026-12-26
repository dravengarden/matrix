//! The queues that session actors keep, as maintenance sees them (Stage 7 of
//! `chg-n24pzc-hub-sunset`). The actor decides what leaves; maintenance only
//! tells it when the way is free.
use std::{borrow::Cow, collections::HashMap, sync::OnceLock, time::Instant};

use futures::future::BoxFuture;

use super::*;
use crate::{
    account_protection,
    core::SessionMeta,
    matrix_session_rules::{Status as RuleStatus, queue::Drain, request},
    supervisor::p10::EgressVendor,
};

/// The first prompt in the queue of an actor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActorHead {
    pub row: String,
    pub cmid: Option<String>,
    /// The rows of all notices that are queued or on their way.
    pub notices: Vec<String>,
    /// A person asked for it, and it had to wait.
    pub requested: bool,
    /// It left once and came back unsent, for a reason that goes away by itself
    /// or without a refusal.
    pub came_back: bool,
    /// It came back with a lasting refusal, so maintenance leaves it alone, but for
    /// [`slow_retries`].
    pub refused: bool,
    /// Its hour is over, so it takes part in this round.
    pub slow: bool,
    /// The rules let a refused one leave when its slow retry is due.
    pub by_wake: bool,
    /// The rules of the session let it leave when what it waits for is there.
    pub after_wait: bool,
    /// They let it leave without any wait on record.
    pub by_itself: bool,
    /// The queue waits for the execution Machine of its session.
    pub awaits_target: bool,
    /// What the prompt that came back waits for.
    pub reason: Option<String>,
    /// Only a restart ended the session's turn.
    pub cut_off: bool,
    /// Somebody asked to stop that turn.
    pub stop_asked: bool,
    /// It waits for a person, because the session failed again after an
    /// automatic restart.
    pub failed_again: bool,
    /// See [`SessionMeta::prompts_held_mark`].
    pub prompts_held_mark: Option<i64>,
}

/// The session's actor may send its head now, if it is still this row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActorDrain {
    pub session: String,
    pub row: String,
    pub by: Drain,
    /// It may start the session's worker again.
    pub revive: bool,
}

/// The sessions that belong to an actor, with their first prompt.
pub type Heads = HashMap<String, Option<ActorHead>>;

pub trait ActorQueues: Send + Sync {
    fn heads(&self) -> BoxFuture<'_, anyhow::Result<Heads>>;
    /// Whether a prompt leaves with it.
    fn go_on(&self, drain: ActorDrain) -> BoxFuture<'_, anyhow::Result<bool>>;
}

impl ActorHead {
    pub(super) const fn goes(&self, waits: bool) -> bool {
        if self.requested {
            self.after_wait
        } else if self.refused {
            self.slow && self.by_wake
        } else if waits {
            self.after_wait
        } else {
            self.by_itself
        }
    }

    /// It came back because the store took no record of it, so it certainly did not leave.
    pub(super) fn not_stored(&self) -> bool {
        self.refused && self.reason.as_deref() == Some(wait_reason::NOT_STORED)
    }

    /// Who wants it to leave. The queue of an actor does not say who that was.
    pub(super) fn asked(&self) -> crate::core::Asked {
        crate::core::Asked::of(self.cmid.as_deref(), None)
    }

    pub(in crate::server) fn drain(&self, session: &str, waits: bool) -> ActorDrain {
        ActorDrain {
            session: session.to_owned(),
            row: self.row.clone(),
            by: match (self.requested, self.refused, waits) {
                (true, _, _) => Drain::RepeatedRequest,
                (false, true, _) => Drain::SlowRetry,
                (false, false, true) => Drain::Retry,
                (false, false, false) => Drain::Automatic,
            },
            revive: self.requested || waits || self.refused,
        }
    }

    /// The reason to show while no other is on record. One that is not known
    /// here would look like a warning about the account.
    fn shown(&self) -> &str {
        let known = |reason: &&str| wait_reason::kind(reason).is_some();
        match self.reason.as_deref().filter(known) {
            _ if self.awaits_target => TARGET_WAIT_REASON,
            Some(reason) => reason,
            None => EXPLICIT_RETRY_WAIT,
        }
    }

    /// An automatic prompt that came back to an interrupted session.
    pub(super) fn interrupted(&self, meta: &SessionMeta) -> bool {
        meta.status == Status::Interrupted && self.came_back && !self.requested
    }

    /// Its row, if it may start the stopped session again: a restart cut the
    /// turn off, or the wait of the crashed session names it as undelivered.
    pub(super) fn returned(&self, hub: &Hub, meta: &SessionMeta) -> Option<String> {
        if self.interrupted(meta) {
            return self.cut_off.then(|| self.row.clone());
        }
        let wait = wait_record(hub, &meta.id);
        let head = request::Head {
            cmid: self.cmid.as_deref(),
            requested: self.requested,
        };
        (meta.status == Status::Crashed
            && request::returned_dispatch(wait.as_ref(), RuleStatus::Crashed, false, head))
        .then(|| self.row.clone())
    }
}

/// Every prompt that comes back waits on record, as in the Hub. The lane gives
/// some back that the dispatcher never saw, after a restart above all.
pub(super) fn restore_waits(hub: &Hub, sessions: &[SessionMeta], heads: &Heads) {
    for meta in sessions {
        let Some(Some(head)) = heads.get(&meta.id) else {
            continue;
        };
        let stopped = matches!(meta.status, Status::Crashed | Status::Interrupted);
        let shown = head.requested
            || head.awaits_target
            || head.interrupted(meta)
            || head.came_back && !stopped;
        if shown && waiting(hub, &meta.id).is_none() {
            wait(hub, &meta.id, head.shown());
        }
    }
}

/// Why the head stays until a person sends it, or for long.
fn stays_for(head: &ActorHead) -> Option<&'static str> {
    if head.failed_again {
        Some(wait_reason::FAILED_AGAIN)
    } else if head.not_stored() {
        Some(wait_reason::NOT_STORED)
    } else {
        None
    }
}

/// Show why an automatic prompt stays after the session failed again, or why a prompt
/// stays that could not be recorded. That can last: the report that would end the first
/// may be lost with a process. Only shown, and no wait on record, so it changes nothing
/// about what leaves.
pub(super) fn show_what_stays(hub: &Hub, sessions: &[SessionMeta], heads: &Heads) {
    for (session, head) in heads {
        let held = head.as_ref().and_then(stays_for);
        let known = sessions.iter().any(|meta| meta.id == *session);
        let Some(info) = hub.session_info(session).filter(|_| known) else {
            continue;
        };
        let shown =
            info.meta.resource_wait.as_deref().filter(|shown| {
                [wait_reason::FAILED_AGAIN, wait_reason::NOT_STORED].contains(shown)
            });
        if let Some(held) = held {
            if shown != Some(held) {
                hub.set_resource_wait(session, Some(held.to_owned()));
            }
        } else if shown.is_some() {
            let reason = waiting(hub, session).map(|(_, reason)| reason);
            hub.set_resource_wait(session, reason);
        }
    }
}

/// Show that automatic prompts wait for the owner, and that they no longer do. A hold of
/// the account comes to a session in which nothing else changes.
pub(super) fn show_prompts_held(hub: &Hub, heads: &Heads) {
    for (session, head) in heads {
        let mark = head.as_ref().and_then(|head| head.prompts_held_mark);
        hub.show_prompts_held(session, mark);
    }
}

/// Not for a protected Provider. One that is not known here may be of Claude.
fn retries_slowly(sessions: &[SessionMeta], id: &str) -> bool {
    let meta = sessions.iter().find(|meta| meta.id == id);
    meta.is_some_and(|meta| {
        let provider = meta.provider.as_str();
        let default = meta.provider_account_id.is_default();
        let table = account_protection::of(provider, default).programs_only_propose();
        let older = EgressVendor::from_provider(provider) != EgressVendor::Ordinary;
        !account_protection::covers("slow_retry", provider, older, table)
    })
}

/// Where the queues of actors come from, once there are any.
#[derive(Default)]
pub struct Source {
    queues: OnceLock<Arc<dyn ActorQueues>>,
    /// The sessions that belonged to an actor when they were last read, and
    /// whether their first prompt, if they have one, was asked for by a person.
    known: parking_lot::Mutex<Option<HashMap<String, Option<bool>>>>,
    slow: slow_retries::SlowRetries,
}

/// What one round decides about.
pub(super) struct Read<'a> {
    pub sessions: Cow<'a, [SessionMeta]>,
    pub heads: Heads,
}

impl Source {
    pub fn install(&self, queues: Arc<dyn ActorQueues>) -> bool {
        self.queues.set(queues).is_ok()
    }

    /// None when nobody knows which sessions belong to an actor. While the
    /// queues cannot be read, the sessions of actors are left out: the Hub's
    /// own empty queue would end their waits.
    pub(super) async fn heads<'a>(&self, sessions: &'a [SessionMeta]) -> Option<Read<'a>> {
        let mut sessions = Cow::Borrowed(sessions);
        let Some(queues) = self.queues.get() else {
            let heads = Heads::new();
            return Some(Read { sessions, heads });
        };
        let heads = match queues.heads().await {
            Ok(mut heads) => {
                let may_retry = |id: &str| retries_slowly(&sessions, id);
                self.slow.begin_round(&mut heads, Instant::now(), may_retry);
                let asked = |head: &Option<ActorHead>| head.as_ref().map(|head| head.requested);
                let known = heads.iter().map(|(id, head)| (id.clone(), asked(head)));
                *self.known.lock() = Some(known.collect());
                heads
            }
            Err(error) => {
                tracing::error!(%error, "the queues of session actors cannot be read");
                let known = self.known.lock();
                let known = known.as_ref()?;
                sessions
                    .to_mut()
                    .retain(|meta| !known.contains_key(&meta.id));
                Heads::new()
            }
        };
        Some(Read { sessions, heads })
    }

    /// Whether something is queued in a session, and whether a person asked for
    /// what is first: from its actor when it was last read, or from the Hub.
    pub(super) fn queued(&self, hub: &Hub, info: &crate::core::SessionInfo) -> (bool, bool) {
        let id = &info.meta.id;
        let known = self.known.lock();
        match known.as_ref().and_then(|known| known.get(id)) {
            Some(asked) => (asked.is_some(), *asked == Some(true)),
            None => (info.queue_count > 0, hub.explicit_wait(id)),
        }
    }

    /// See [`slow_retries::SlowRetries::end_waits`].
    #[cfg(test)]
    pub fn end_slow_waits(&self) {
        self.slow.end_waits();
    }

    /// See [`slow_retries::SlowRetries::begin_waits`].
    #[cfg(test)]
    pub fn begin_slow_waits(&self) {
        self.slow.begin_waits();
    }

    pub(super) async fn go_on(&self, drains: Vec<ActorDrain>) {
        let Some(queues) = self.queues.get() else {
            return;
        };
        for drain in drains {
            let sent = queues.go_on(drain.clone()).await;
            let session = &drain.session;
            if let Err(error) = &sent {
                tracing::error!(session, %error, "the queue of a session actor did not go on");
            }
            (self.slow).offered(&drain, sent.unwrap_or(false), Instant::now());
        }
    }
}

#[cfg(test)]
#[test]
fn no_protected_provider_is_tried_again_by_itself() {
    let meta = |provider: &str| {
        let value = serde_json::json!({
            "id": provider, "provider": provider, "cwd": "/tmp", "title": "t",
            "status": "exited", "origin": "web",
        });
        serde_json::from_value::<SessionMeta>(value).unwrap()
    };
    let known = ["claude-code", "antigravity", "matrix-pi-anthropic", "codex"].map(meta);
    let tried = |id| retries_slowly(&known, id);
    assert!(tried("codex"));
    for id in [
        "claude-code",
        "antigravity",
        "matrix-pi-anthropic",
        "unknown",
    ] {
        assert!(!tried(id), "{id}");
    }
}
