//! What the page may compare. Every state of a session, and every notice of a
//! change, has a number of one count. A state holds all that was changed before
//! its number was taken, and a notice takes its own after the change: a state
//! with a higher number than a notice has seen what the notice is about.
//! Nothing of this is stored. The count begins at the time of the start, so it
//! goes on over a restart.
use aside::Mutex;
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    sync::{
        Arc, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::broadcast;

struct Shared {
    count: AtomicU64,
    /// The number of the last notice.
    told: AtomicU64,
    /// A state is gathered in several reads of the ledger. Two of one session
    /// one after the other, or the later number could have the older half.
    rows: [Mutex<()>; 64],
}

/// The notices of all accounts of a service, and their count.
#[derive(Clone)]
pub(crate) struct Notices {
    tell: broadcast::Sender<(String, u64)>,
    shared: Arc<Shared>,
}

impl Notices {
    pub(crate) fn new() -> Self {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
            // Room for a thousand changes in each millisecond, and far
            // below the largest number a page can hold.
            * 1024;
        Self {
            tell: broadcast::channel(256).0,
            shared: Arc::new(Shared {
                count: AtomicU64::new(now),
                told: AtomicU64::new(now),
                rows: std::array::from_fn(|_| Mutex::new(())),
            }),
        }
    }
    pub(crate) fn next(&self) -> u64 {
        self.shared.count.fetch_add(1, Ordering::SeqCst) + 1
    }
    /// After the change is in the ledger.
    pub(crate) fn send(&self, session: String) {
        let order = self.next();
        // Before it is told: who begins to listen after that finds it here.
        self.shared.told.fetch_max(order, Ordering::SeqCst);
        let _ = self.tell.send((session, order));
    }
    /// Ask after `subscribe`. No notice with a higher number is missed then.
    pub(crate) fn told(&self) -> u64 {
        self.shared.told.load(Ordering::SeqCst)
    }
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<(String, u64)> {
        self.tell.subscribe()
    }
    pub(crate) fn receiver_count(&self) -> usize {
        self.tell.receiver_count()
    }
    /// The number of a state that is gathered while the guard lives.
    pub(crate) fn state(&self, session: &str) -> (MutexGuard<'_, ()>, u64) {
        let mut hash = DefaultHasher::new();
        session.hash(&mut hash);
        let guard = self.shared.rows[hash.finish() as usize % 64]
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let order = self.next();
        (guard, order)
    }
}
