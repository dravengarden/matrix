//! The commands that wait to be sent to their Machine, whole and only in memory.
//! What the ledger keeps of a command is cut and only for people to read, so
//! nothing may ever be started from there.
use std::collections::HashMap;

use parking_lot::Mutex;
use tokio::sync::oneshot;

use super::commands::{NotStarted, Started};
use crate::machine_protocol::background_command::Command as ToMachine;

/// What the caller hears while it waits. Closed: nobody knows.
pub type Told = Result<Started, NotStarted>;

pub struct Start {
    pub owner: String,
    pub account: String,
    pub machine: String,
    pub command: ToMachine,
    pub caller: oneshot::Sender<Told>,
}

#[derive(Default)]
pub struct Starts(Mutex<HashMap<String, Start>>);

impl Starts {
    /// Before the actor is told to start it, so that the effect finds it.
    pub fn keep(&self, id: &str, start: Start) {
        self.0.lock().insert(id.to_owned(), start);
    }

    /// The whole start, once. The caller takes it back when it does not know
    /// whether the actor heard it: what is not here is never sent.
    ///
    /// # Errors
    /// When this process does not have it, mostly because Matrix was restarted
    /// before the start went out. The effect must then say that it was not applied.
    pub fn take(&self, id: &str) -> Result<Start, NotStarted> {
        self.0.lock().remove(id).ok_or_else(|| NotStarted {
            code: "not_dispatched".into(),
            message: "Matrix was restarted before this command was sent. It did not run.".into(),
        })
    }
}
