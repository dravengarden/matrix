//! The commands that wait to be sent to their Machine, whole and only in memory.
//! What the ledger keeps of a command is cut and only for people to read, so
//! nothing may ever be started from there.
use std::collections::HashMap;

use parking_lot::Mutex;

use super::commands::NotStarted;
use crate::machine_protocol::background_command::Command as ToMachine;

#[derive(Default)]
pub struct Starts(Mutex<HashMap<String, ToMachine>>);

impl Starts {
    /// Before `Begin`, so that the effect finds it.
    pub fn keep(&self, id: &str, start: ToMachine) {
        self.0.lock().insert(id.to_owned(), start);
    }

    /// The whole start, once. Also for the caller to drop it when `Begin` was
    /// refused.
    ///
    /// # Errors
    /// When this process never had it: Matrix was restarted before the start
    /// went out. The effect must then say that it was not applied.
    pub fn take(&self, id: &str) -> Result<ToMachine, NotStarted> {
        self.0.lock().remove(id).ok_or_else(|| NotStarted {
            code: "not_dispatched".into(),
            message: "Matrix was restarted before this command was sent. It did not run.".into(),
        })
    }
}
