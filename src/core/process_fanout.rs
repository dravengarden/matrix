//! One ordered, bounded stream per service. No session storage or socket policy.
use std::sync::Arc;
use tokio::sync::broadcast::{self, Receiver, Sender, error::RecvError, error::SendError};

const CAPACITY: usize = 1_024;

pub struct Publisher<T, Guard> {
    sender: Sender<Arc<T>>,
    allow: Guard,
}

impl<T, Guard: Fn(&T) -> bool> Publisher<T, Guard> {
    /// The caller supplies the creation guard. A suppressed update takes no slot.
    pub fn new(allow: Guard) -> Self {
        let (sender, _) = broadcast::channel(CAPACITY);
        Self { sender, allow }
    }

    pub fn send(&self, frame: Arc<T>) -> Result<usize, SendError<Arc<T>>> {
        if !(self.allow)(&frame) {
            return Ok(0);
        }
        self.sender.send(frame)
    }

    /// Internal observers keep their own recovery policy on lag.
    pub fn subscribe(&self) -> Receiver<Arc<T>> {
        self.sender.subscribe()
    }

    /// A client must bootstrap again after a gap.
    pub fn client(&self) -> Client<T> {
        Client(Some(self.subscribe()))
    }
}

pub struct Client<T>(Option<Receiver<Arc<T>>>);

impl<T> Client<T> {
    pub async fn recv(&mut self) -> Result<Arc<T>, RecvError> {
        let result = self.0.as_mut().ok_or(RecvError::Closed)?.recv().await;
        if result.is_err() {
            self.0 = None;
        }
        result
    }
}

#[derive(Clone, Copy)]
pub struct Viewer<'a> {
    pub user: &'a str,
    pub sees_all: bool,
}

/// A known row with no owner is distinct from an unknown row.
#[derive(Clone, Copy, Debug)]
pub struct Identity<'a> {
    pub owner: Option<&'a str>,
    pub automation: bool,
}

impl Identity<'_> {
    fn visible(self, viewer: Viewer<'_>) -> bool {
        if self.automation {
            self.owner == Some(viewer.user)
        } else {
            viewer.sees_all || self.owner.is_none_or(|owner| owner == viewer.user)
        }
    }
}

#[derive(Debug)]
pub enum Message<'a> {
    Usage,
    Machines,
    AccountUsageChanged(&'a str),
    CallApproval {
        current: Option<Identity<'a>>,
    },
    PublicError,
    SessionError {
        current: Option<Identity<'a>>,
        left_out: Option<Identity<'a>>,
        captured: Option<Identity<'a>>,
    },
}

#[must_use]
pub fn receives(viewer: Viewer<'_>, message: &Message<'_>) -> bool {
    match message {
        Message::Usage | Message::Machines | Message::PublicError => true,
        Message::AccountUsageChanged(owner) => viewer.user == *owner,
        Message::CallApproval { current } => current.is_some_and(|row| row.visible(viewer)),
        Message::SessionError {
            current,
            left_out,
            captured,
        } => current
            .or(*left_out)
            .or(*captured)
            .map_or(viewer.sees_all, |row| row.visible(viewer)),
    }
}

#[cfg(test)]
mod tests;
