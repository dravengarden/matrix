//! Worker output of the sessions whose transcript the ledger keeps.
//!
//! The Hub still projects and numbers their events, and the store queue writes
//! the rows to the ledger. A worker event is acknowledged only once the ledger
//! has it, so its position comes from there and not from what was projected.
//!
//! While the ledger takes nothing, the session is paused; see [`super::output_pause`].
//! Only when the two can no longer agree is it held: it takes no output, starts
//! no worker and sends nothing. The Hub's copy may then have rows that
//! are stored nowhere, so nothing ends the hold but reading the session from
//! the ledger again, which only a start of the Controller does.
use std::collections::HashMap;

use super::output_pause::{Backlog, Pause};
use super::{Hub, MovedMark, Session, StoreWrite};
use crate::transcript::writer::Output;

#[derive(Default)]
pub(super) struct Moved {
    /// The last event of each worker that the ledger has. `None` until it is
    /// read, together with the history of a cold session.
    pub(super) durable: Option<HashMap<String, u64>>,
    pub(super) held: bool,
    /// The start could not read it, or it was held before the start already.
    /// So a hold now is one that a start does not end.
    failed_before: bool,
    /// The owner deletes it all the same.
    abandoned: bool,
    pub(super) backlog: Backlog,
    /// Output waits at the Machine until the ledger works again.
    pub(super) pause: Option<Pause>,
    /// A Clear is on its way through the store queue.
    clearing: bool,
}

impl Moved {
    pub(super) fn durable_of(&self, worker_epoch: &str) -> u64 {
        let durable = self.durable.as_ref();
        let durable = durable.and_then(|durable| durable.get(worker_epoch));
        durable.copied().unwrap_or(0)
    }

    fn hold(&mut self) -> bool {
        self.pause = None;
        !std::mem::replace(&mut self.held, true)
    }
}

/// The rows of one worker event. Dropped unfinished, by a panic or a cancelled
/// task, it holds the session: nobody knows which rows are missing.
pub(crate) struct OutputStep {
    hub: Hub,
    session_id: String,
    open: bool,
}

impl OutputStep {
    /// All rows are there. Without `output` the event still needs a write that
    /// may only follow them; [`Hub::finish_output`] ends it after that.
    pub(crate) fn end(mut self, output: Option<Output>) {
        self.open = false;
        self.hub
            .mark_output(&self.session_id, MovedMark::End { output });
    }
}

impl Drop for OutputStep {
    fn drop(&mut self) {
        if self.open {
            self.hub.mark_output(&self.session_id, MovedMark::Abort);
            self.hub
                .hold_output(&self.session_id, "the projection of a worker event stopped");
        }
    }
}

impl Hub {
    /// The ledger keeps this session. Say so before any of its output is taken,
    /// and then tell what the ledger has with [`Self::learn_durable_output`].
    pub fn keep_output_in_ledger(&self, session_id: &str) {
        let mut moved = self.inner.moved.lock();
        moved.entry(session_id.to_owned()).or_default();
    }

    /// The workers' events that the ledger has.
    pub fn learn_durable_output(
        &self,
        session_id: &str,
        durable: impl IntoIterator<Item = (String, u64)>,
    ) {
        if let Some(moved) = self.inner.moved.lock().get_mut(session_id) {
            moved.durable.get_or_insert_default().extend(durable);
        }
    }

    /// Whether [`Self::learn_durable_output`] has to come first.
    pub(super) fn lacks_durable_output(&self, session_id: &str) -> bool {
        let moved = self.inner.moved.lock();
        moved
            .get(session_id)
            .is_some_and(|moved| moved.durable.is_none())
    }

    #[must_use]
    pub fn output_is_in_ledger(&self, session_id: &str) -> bool {
        self.inner.moved.lock().contains_key(session_id)
    }

    #[must_use]
    pub fn output_is_held(&self, session_id: &str) -> bool {
        let moved = self.inner.moved.lock();
        moved.get(session_id).is_some_and(|moved| moved.held)
    }

    /// The last event of the worker that the ledger has, 0 for none.
    #[must_use]
    pub fn durable_output(&self, session_id: &str, worker_epoch: &str) -> u64 {
        let moved = self.inner.moved.lock();
        let moved = moved.get(session_id);
        moved.map_or(0, |moved| moved.durable_of(worker_epoch))
    }

    /// The same for every worker that the ledger names.
    #[must_use]
    pub fn durable_outputs(&self, session_id: &str) -> Vec<(String, u64)> {
        let moved = self.inner.moved.lock();
        let durable = moved.get(session_id).and_then(|one| one.durable.as_ref());
        let each = durable.into_iter().flatten();
        each.map(|(epoch, seq)| (epoch.clone(), *seq)).collect()
    }

    /// The ledger has the worker's events up to here.
    pub fn output_stored(&self, session_id: &str, worker_epoch: &str, runtime_seq: u64) {
        if let Some(moved) = self.inner.moved.lock().get_mut(session_id) {
            let durable = moved.durable.get_or_insert_default();
            let durable = durable.entry(worker_epoch.to_owned()).or_default();
            *durable = (*durable).max(runtime_seq);
            moved.backlog.stored(worker_epoch, runtime_seq);
        }
    }

    /// Stop everything the session does by itself, until the next start.
    pub fn hold_output(&self, session_id: &str, reason: &str) {
        {
            let mut moved = self.inner.moved.lock();
            let Some(moved) = moved.get_mut(session_id) else {
                return;
            };
            if !moved.hold() {
                return;
            }
        }
        if let Some(session) = self.inner.sessions.lock().get_mut(session_id) {
            session.history_unavailable = true;
            session.output_pause = None;
        }
        tracing::error!(session = %session_id, reason, "the output of a moved session is held");
        self.note_hold(session_id);
        self.broadcast_session(session_id);
    }

    /// The start could not read what it needs of the session, or the Controller
    /// before had held it. If it is held now, no start ends that.
    pub fn output_failed_before(&self, session_id: &str) {
        if let Some(moved) = self.inner.moved.lock().get_mut(session_id) {
            moved.failed_before = true;
        }
    }

    /// Whether a start has tried the held session in vain.
    #[must_use]
    pub fn output_stays_held(&self, session_id: &str) -> bool {
        let moved = self.inner.moved.lock();
        let moved = moved.get(session_id);
        moved.is_some_and(|moved| moved.held && moved.failed_before)
    }

    /// For the next start. Without the note it takes one more to know that the
    /// session stays broken.
    fn note_hold(&self, session_id: &str) {
        let (Some(store), Ok(runtime)) = (
            self.residency_store(),
            tokio::runtime::Handle::try_current(),
        ) else {
            return;
        };
        let id = session_id.to_owned();
        runtime.spawn(async move {
            if let Err(error) = store.note_held(&id).await {
                tracing::warn!(session = %id, error = %format!("{error:#}"), "a hold is not noted");
            }
        });
    }

    /// Whether a held session may be deleted with what is not stored of it.
    /// Only its owner decides that.
    pub fn abandon_output(&self, session_id: &str, abandoned: bool) {
        if let Some(moved) = self.inner.moved.lock().get_mut(session_id) {
            moved.abandoned = abandoned;
        }
    }

    #[must_use]
    pub fn output_is_abandoned(&self, session_id: &str) -> bool {
        let moved = self.inner.moved.lock();
        moved.get(session_id).is_some_and(|moved| moved.abandoned)
    }

    /// The store queue did not take a row of `s`, so the ledger gets a gap.
    pub(super) fn hold_lost_row(&self, session_id: &str, s: &mut Session) {
        if let Some(moved) = self.inner.moved.lock().get_mut(session_id) {
            moved.hold();
            s.history_unavailable = true;
            s.output_pause = None;
            tracing::error!(session = %session_id, "a row of a moved session is lost; it is held");
            self.note_hold(session_id);
        }
    }

    /// The store queue took a Clear that somebody waits for.
    pub(super) fn begin_ledger_clear(&self, session_id: &str) {
        if let Some(moved) = self.inner.moved.lock().get_mut(session_id) {
            moved.clearing = true;
        }
    }

    /// Tell the store queue how the Clear ended here.
    pub(super) fn end_ledger_clear(&self, session_id: &str, s: &mut Session, applied: bool) {
        let clearing = {
            let mut moved = self.inner.moved.lock();
            let moved = moved.get_mut(session_id);
            moved.is_some_and(|moved| std::mem::take(&mut moved.clearing))
        };
        if !clearing {
            return;
        }
        let write = StoreWrite::Moved {
            session_id: session_id.to_owned(),
            mark: MovedMark::Cleared { applied },
        };
        let sink = self.inner.store_tx.as_ref();
        if !sink.is_some_and(|tx| tx.send(write)) {
            self.hold_lost_row(session_id, s);
        }
    }

    /// The Controller stopped before the ledger had cleared the session. Until
    /// [`Self::end_clear_conversation`] it waits as during any Clear.
    pub fn restore_clear(&self, session_id: &str) {
        if let Some(session) = self.inner.sessions.lock().get_mut(session_id) {
            tracing::info!(session = %session_id, "a Clear is not finished yet");
            session.clear_pending = true;
        }
    }

    /// Begin the rows of a worker event. `None` for a session in the main
    /// Store.
    pub(crate) fn begin_output(&self, session_id: &str) -> Option<OutputStep> {
        self.output_is_in_ledger(session_id).then(|| {
            self.mark_output(session_id, MovedMark::Begin);
            OutputStep {
                hub: self.clone(),
                session_id: session_id.to_owned(),
                open: true,
            }
        })
    }

    /// End an event whose rows, if it has any, are stored already.
    pub(crate) fn finish_output(&self, session_id: &str, output: Output) {
        if let Some(step) = self.begin_output(session_id) {
            step.end(Some(output));
        }
    }

    pub(super) fn mark_output(&self, session_id: &str, mark: MovedMark) {
        let write = StoreWrite::Moved {
            session_id: session_id.to_owned(),
            mark,
        };
        let sent = self
            .inner
            .store_tx
            .as_ref()
            .is_some_and(|tx| tx.send(write));
        if !sent {
            self.hold_output(session_id, "the store queue did not take a mark");
        }
    }
}
