//! The wait of a prompt that came back without having reached a worker. Session
//! maintenance sends it again; nothing else does while its session has none.
use super::hub_queue::wait_serial;
use super::settings_keys::SESSION_RESOURCE_WAIT_PREFIX;
use super::{Hub, QueuedMessage, Session, next_wait};
use crate::agent_model::Status;

/// The Machine that runs the session's worker is not connected.
pub const MACHINE_CONNECTION_WAIT: &str = "waiting for Machine connection";

const RETURNED: &str = "retry_dispatch";

#[cfg(test)]
thread_local! {
    /// What a test does between a prompt's return and the wait for it.
    pub(crate) static BEFORE_THE_WAIT: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
    /// The same after the look at the returned prompt.
    pub(crate) static WITH_THE_WAIT: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// What the stored wait does not tell about a returned prompt.
#[derive(Default)]
pub(super) struct Returns {
    /// The prompt that comes back and whose wait is not written yet.
    unwritten: Option<String>,
    /// The latest dispatch when a prompt last came back to wait.
    during: Option<u64>,
}

impl Returns {
    /// Whether a prompt came back to wait after `dispatch` had left.
    pub(super) fn since(&self, dispatch: u64) -> bool {
        self.during.is_some_and(|during| during >= dispatch)
    }

    /// `cmid` leaves again.
    pub(super) fn leaves(&mut self, cmid: &str) {
        self.unwritten.take_if(|back| back == cmid);
    }
}

impl Hub {
    /// Keep the automatic retry of `cmid`, even across a crashed worker,
    /// without acquiring an explicit send's Pause bypass.
    pub fn wait_for_dispatch(&self, session: &str, reason: &str, cmid: Option<&str>) {
        let _serial = wait_serial();
        if cmid.is_some()
            && let Some(s) = self.inner.sessions.lock().get_mut(session)
        {
            s.explicit.returns.during = Some(s.in_flight_epoch);
        }
        self.wait_for_dispatch_locked(session, reason, cmid);
    }

    fn wait_for_dispatch_locked(&self, session: &str, reason: &str, cmid: Option<&str>) {
        self.set_resource_wait(session, Some(reason.to_owned()));
        // The Hub serializes every wait write. The wait keeps when it began and
        // an admitted prompt's right to the execution-Machine retry.
        self.edit_resource_wait_locked(session, |current| {
            let mut wait = next_wait(current.as_ref(), reason);
            if let Some(cmid) = cmid {
                wait[RETURNED] = serde_json::json!(cmid);
            }
            Some(wait)
        });
    }

    /// `cmid` comes back to the queue and waits there. Said before its row is
    /// back, so whoever finds the row knows it; [`Self::returned_to_wait`]
    /// writes the wait after the row.
    pub fn returns_to_wait(&self, session: &str, cmid: &str) {
        if let Some(s) = self.inner.sessions.lock().get_mut(session) {
            s.explicit.returns.unwritten = Some(cmid.to_owned());
            s.explicit.returns.during = Some(s.in_flight_epoch);
        }
    }

    /// The row of `cmid` is back: write its wait, unless it has left again or
    /// was removed. A dispatch that takes it from here on is newer than this
    /// return, and ends the wait after it is written.
    pub fn returned_to_wait(&self, session: &str, reason: &str, cmid: &str) {
        #[cfg(test)]
        if let Some(meanwhile) = BEFORE_THE_WAIT.take() {
            meanwhile();
        }
        let _serial = wait_serial();
        {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session) else {
                return;
            };
            let returns = &mut s.explicit.returns;
            if returns.unwritten.as_deref() != Some(cmid) {
                return;
            }
            if !s.queue.iter().any(|row| row.cmid.as_deref() == Some(cmid)) {
                *returns = Returns::default();
                return;
            }
            returns.during = Some(s.in_flight_epoch);
        }
        #[cfg(test)]
        if let Some(meanwhile) = WITH_THE_WAIT.take() {
            meanwhile();
        }
        self.wait_for_dispatch_locked(session, reason, Some(cmid));
        if let Some(s) = self.inner.sessions.lock().get_mut(session) {
            s.explicit.returns.leaves(cmid);
        }
    }

    /// The current row of the prompt the wait names, while it leads the queue.
    /// Requeueing gives a prompt a new row.
    pub fn returned_row_at_head(&self, session: &str) -> Option<String> {
        self.inspect_session(session, |s| {
            self.returned_head(s).map(|head| head.id.clone())
        })?
    }

    fn returned_head<'a>(&self, s: &'a Session) -> Option<&'a QueuedMessage> {
        let head = s.queue.first()?;
        let cmid = head.cmid.as_deref()?;
        let named = || {
            let wait = self.setting(&format!("{SESSION_RESOURCE_WAIT_PREFIX}{}", s.meta.id));
            wait.is_some_and(|wait| wait.get(RETURNED).and_then(|id| id.as_str()) == Some(cmid))
        };
        (s.explicit.returns.unwritten.as_deref() == Some(cmid) || named()).then_some(head)
    }

    /// Whether the head is an automatic prompt that came back, and more than a
    /// restart interrupted the session: only a person sends it. The return of
    /// its execution Machine outweighs that, but not a stop. A drain asks this
    /// under the lock that takes the head, because whoever began the drain
    /// looked at the session earlier. An actor has the same rule.
    pub(super) fn waits_for_a_person(&self, s: &Session) -> bool {
        s.meta.status == Status::Interrupted
            && !s.explicit_head()
            && !self.cut_off_by_restart(s)
            && (!s.explicit.awaits_target() || self.is_stop_asked(&s.meta.id))
            && self.returned_head(s).is_some()
    }
}
