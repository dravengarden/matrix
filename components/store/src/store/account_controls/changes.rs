//! Whether what an admission decides by changed while its yes was on its way.
use super::Store;
use parking_lot::Mutex;
use std::sync::Arc;

/// Counts the changes of all Stores of one database in this process.
#[derive(Default)]
pub(in crate::store) struct Changes(Mutex<Count>);

#[derive(Default)]
struct Count {
    running: usize,
    /// Grows as a change begins, and again as it ends.
    revision: u64,
}

/// The holds and pauses as they were. Only another one says whether they are the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdmissionSeen(u64);

/// A change is on its way, until this is dropped.
#[must_use]
pub struct Changing(Arc<Changes>);

impl Drop for Changing {
    fn drop(&mut self) {
        let mut count = self.0.0.lock();
        count.running -= 1;
        count.revision += 1;
    }
}

impl Store {
    /// Neither waits nor reads the Store. `None` while a hold or a pause of any account is
    /// being changed, so a change shows from before its commit on. Take it before the
    /// admission reads anything, and again before acting on its yes: only the same value
    /// means that nothing changed.
    #[must_use]
    pub fn admission_seen(&self) -> Option<AdmissionSeen> {
        let count = self.moved.account_writes.admission.0.lock();
        (count.running == 0).then_some(AdmissionSeen(count.revision))
    }

    /// Do `work` if nothing changed since `seen`. No change begins until it is done, so it
    /// waits for nothing. `None` if it was not done.
    pub fn while_admission_is<T>(
        &self,
        seen: AdmissionSeen,
        work: impl FnOnce() -> T,
    ) -> Option<T> {
        let count = self.moved.account_writes.admission.0.lock();
        (count.running == 0 && count.revision == seen.0).then(work)
    }

    /// Whoever changes something that an admission decides by takes it first, and keeps it
    /// until every admission sees the change: until the commit is over, also if the
    /// caller is gone by then, or until a copy in memory is new as well. It never waits,
    /// and several may live at once. The changes of the holds in the Store take it
    /// themselves.
    pub fn changing_admission(&self) -> Changing {
        let changes = Arc::clone(&self.moved.account_writes.admission);
        {
            let mut count = changes.0.lock();
            count.running += 1;
            count.revision += 1;
        }
        Changing(changes)
    }
}
