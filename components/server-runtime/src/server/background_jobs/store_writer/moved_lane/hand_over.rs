//! Sessions that come to the ledger, or leave it, while the queue runs.

use super::*;
use crate::core::Keeper;
use crate::server::EventReducer;

impl MovedLane {
    /// Take writes in arrival order. What comes back belongs to the queue now.
    pub(in super::super) fn take_batch(
        &mut self,
        writes: Vec<StoreWrite>,
        reducer: &mut EventReducer,
        usage: &mut passive::Pending,
    ) -> Vec<StoreWrite> {
        let mut ready = Vec::with_capacity(writes.len());
        let mut writes = VecDeque::from(writes);
        while let Some(write) = writes.pop_front() {
            if let Some(id) = self.aside_for(&write)
                && let Some(aside) = self.aside.get_mut(&id)
            {
                aside.push(write);
                continue;
            }
            match write {
                StoreWrite::Moved {
                    session_id,
                    mark: MovedMark::Keep(keeper),
                } => {
                    let aside = self.aside.remove(&session_id).unwrap_or_default();
                    self.keep(&session_id, keeper, reducer, usage);
                    // They came before the rest of the batch.
                    for write in aside.into_iter().rev() {
                        writes.push_front(write);
                    }
                }
                StoreWrite::Moved {
                    ref session_id,
                    mark: MovedMark::SetAside(_),
                } => {
                    let id = session_id.clone();
                    ready.extend(self.take(write));
                    self.aside.insert(id, Vec::new());
                }
                write => ready.extend(self.take(write)),
            }
        }
        ready
    }

    /// Drop what waits for the session, and let its deletion pass.
    pub(super) fn abandon(&mut self, id: &str) {
        self.hold(id, "its owner deletes it with what is not stored");
        self.abandoned.insert(id.to_owned());
    }

    /// The queue has closed. Nobody will say any more who keeps these sessions,
    /// and until somebody does it is whoever had them.
    pub fn end_handovers(&self) -> Vec<StoreWrite> {
        let ids = self.aside.keys();
        ids.map(|id| {
            tracing::error!(session = %id, "the store queue closed during a handover");
            StoreWrite::Moved {
                session_id: id.clone(),
                mark: MovedMark::Keep(Keeper::Same),
            }
        })
        .collect()
    }

    /// The session being handed over that the write has to wait for.
    fn aside_for(&self, write: &StoreWrite) -> Option<String> {
        if self.aside.is_empty() {
            return None;
        }
        let known = |id: &String| self.aside.contains_key(id).then(|| id.clone());
        match write {
            StoreWrite::Moved {
                mark: MovedMark::Keep(_),
                ..
            } => None,
            StoreWrite::Barrier {
                session_id: None,
                beside_ledger: false,
                ..
            } => self.aside.keys().next().cloned(),
            StoreWrite::DeleteSession(id) => known(id),
            StoreWrite::SetSessionsTrashed {
                session_ids,
                cascade,
                ..
            } => {
                let named = cascade.iter().flat_map(|(child, root)| [child, root]);
                session_ids.iter().chain(named).find_map(known)
            }
            write => write
                .persistence_ordering_lane()
                .and_then(|id| known(&id.to_owned())),
        }
    }

    fn keep(
        &mut self,
        id: &str,
        keeper: Keeper,
        reducer: &mut EventReducer,
        usage: &mut passive::Pending,
    ) {
        match keeper {
            Keeper::Same => {}
            Keeper::Ledger { held } => {
                if self.moved.insert(id.to_owned()) {
                    reducer.clear_session(id);
                    self.passive.take_from(usage, id);
                }
                if let Some(reason) = held {
                    self.hold(id, &reason);
                }
            }
            Keeper::Main { freeze_floor } => {
                if self.moved.remove(id) {
                    reducer.clear_session(id);
                    if let Some(blocks) = self.writer.give_up(id) {
                        reducer.adopt_blocks(id, blocks);
                    }
                    reducer.set_freeze_floor(id, freeze_floor);
                    self.open.remove(id);
                    usage.take_from(&mut self.passive, id);
                }
            }
        }
    }
}
