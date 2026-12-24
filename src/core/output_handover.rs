//! Handing a session's transcript over between the main Store and the ledger
//! while the Controller runs.
//!
//! The store queue first writes everything that it has of the session, and from
//! then on sets aside what comes for it. The ledger decides meanwhile who keeps
//! the session. That one gets what was set aside, in the order in which it came.
//! The caller holds the session's advance gate, so no worker event is projected
//! in between.

use std::sync::Arc;

use parking_lot::Mutex;
use tokio::sync::oneshot;

use super::{Hub, MovedMark, Status, StoreWrite};
use crate::persistence::blocks::OpenKind;

/// The rows that later events of the session still change.
pub type OpenRows = Vec<(u64, OpenKind)>;

/// Tells that the store queue has written everything before the mark. Dropped,
/// it says that it could not.
#[derive(Debug, Clone)]
pub struct AsideReport(Arc<Mutex<Option<oneshot::Sender<OpenRows>>>>);

impl AsideReport {
    pub fn stored(&self, open: OpenRows) {
        if let Some(tell) = self.0.lock().take() {
            let _ = tell.send(open);
        }
    }
}

/// Who writes the transcript from now on.
#[derive(Debug, Clone)]
pub enum Keeper {
    /// As before.
    Same,
    Ledger {
        /// The session takes no output until the next start, and why.
        held: Option<String>,
    },
    /// The rows below the floor belong to forks.
    Main { freeze_floor: u64 },
}

/// What was set aside waits for this. Dropped, it leaves the session with whom
/// it was, or holds it once the ledger may have decided.
pub struct Aside {
    hub: Hub,
    session_id: String,
    stored: oneshot::Receiver<OpenRows>,
    deciding: bool,
    over: bool,
}

impl Aside {
    /// Wait until everything before is stored. `None` when it cannot be.
    pub async fn stored(&mut self) -> Option<OpenRows> {
        (&mut self.stored).await.ok()
    }

    /// From here on only the ledger can tell who keeps the session.
    pub fn deciding(&mut self) {
        self.deciding = true;
    }

    /// The ledger keeps the session, and has these events of its workers.
    pub fn to_ledger(mut self, durable: impl IntoIterator<Item = (String, u64)>) {
        self.hub.keep_output_in_ledger(&self.session_id);
        self.hub.learn_durable_output(&self.session_id, durable);
        self.give(Keeper::Ledger { held: None });
    }

    pub fn to_main(mut self, freeze_floor: u64) {
        self.hub.inner.moved.lock().remove(&self.session_id);
        self.give(Keeper::Main { freeze_floor });
    }

    /// The ledger has answered that nothing changed.
    pub fn back(mut self) {
        self.give(Keeper::Same);
    }

    fn give(&mut self, keeper: Keeper) {
        if !std::mem::replace(&mut self.over, true) {
            self.hub
                .mark_output(&self.session_id, MovedMark::Keep(keeper));
        }
    }
}

impl Drop for Aside {
    fn drop(&mut self) {
        if self.over {
            return;
        }
        if self.deciding {
            let reason = "nobody knows whether the transcript moved";
            self.hub.keep_output_in_ledger(&self.session_id);
            self.hub.hold_output(&self.session_id, reason);
            let held = Some(reason.to_owned());
            self.give(Keeper::Ledger { held });
        } else {
            self.give(Keeper::Same);
        }
    }
}

impl Hub {
    /// Let the store queue write what it has of the session, and set aside what
    /// comes after. `None` without a store queue.
    #[must_use]
    pub fn set_output_aside(&self, session_id: &str) -> Option<Aside> {
        let (tell, stored) = oneshot::channel();
        let report = AsideReport(Arc::new(Mutex::new(Some(tell))));
        let write = StoreWrite::Moved {
            session_id: session_id.to_owned(),
            mark: MovedMark::SetAside(report),
        };
        let sent = self.inner.store_tx.as_ref()?.send(write);
        sent.then(|| Aside {
            hub: self.clone(),
            session_id: session_id.to_owned(),
            stored,
            deciding: false,
            over: false,
        })
    }

    /// Why the session's transcript cannot be handed over now. Reserve the
    /// session's lifecycle first, so that no Clear begins right after.
    #[must_use]
    pub fn handover_refusal(&self, session_id: &str) -> Option<&'static str> {
        if self.output_is_behind(session_id) {
            return Some("output_not_stored");
        }
        let sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get(session_id) else {
            return Some("no_session");
        };
        if session.history_unavailable {
            return Some("history_unavailable");
        }
        if session.clear_pending || session.trash_pending || session.lineage_pins > 0 {
            return Some("changing");
        }
        // Rows that were lost on the way to the Store cannot be compared.
        if session.unpersisted_min_seq.is_some() {
            return Some("rows_lost");
        }
        let active = matches!(session.meta.status, Status::Starting | Status::Busy);
        // Its queue may belong to an actor.
        let waits = self.waiting(session);
        (active || waits.in_flight || waits.leaving || waits.queued > 0).then_some("busy")
    }
}
