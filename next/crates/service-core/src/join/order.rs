//! What the page may compare. Every state of a session, and every notice of a
//! change, has a number of one count. A state holds all that was changed before
//! its number was taken, and a notice takes its own after the change: a state
//! with a higher number than a notice has seen what the notice is about.
//! Nothing of this is stored. The count begins at the time of the start, so it
//! goes on over a restart.
use aside::Mutex;
use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::{
        Arc, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::broadcast;

struct Shared {
    count: AtomicU64,
    /// Only the service that decides counts. A copy has its numbers.
    copied: bool,
    /// The number of the last change that was told.
    last: AtomicU64,
    /// When a copy last heard what the state is, in milliseconds.
    heard: AtomicU64,
    /// The last notice of each session, for copies. None while there is none.
    told: Mutex<Option<HashMap<String, u64>>>,
    wake: tokio::sync::Notify,
    /// A state is gathered in several reads of the ledger. Two of one session
    /// one after the other, or the later number could have the older half.
    rows: [Mutex<()>; 64],
}

/// The notices of all accounts of a service, and their count.
#[derive(Clone)]
pub(crate) struct Notices {
    tell: Arc<Mutex<broadcast::Sender<(String, u64)>>>,
    shared: Arc<Shared>,
}

/// What a stream can miss before it has to begin anew.
const KEPT: usize = 256;
/// A copy that heard nothing for so long says so. The page has the same limit.
pub(crate) const OLD_MS: u64 = 12_000;

fn now_ms() -> u64 {
    clock::wall()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Notices {
    pub(crate) fn new() -> Self {
        // Room for a thousand changes in each millisecond, and far
        // below the largest number a page can hold.
        Self::from(now_ms() * 1024, false)
    }
    /// For a copy whose state has this number.
    pub(crate) fn copied(at: u64) -> Self {
        Self::from(at, true)
    }
    fn from(count: u64, copied: bool) -> Self {
        Self {
            tell: Arc::new(Mutex::new(broadcast::channel(KEPT).0)),
            shared: Arc::new(Shared {
                count: AtomicU64::new(count),
                copied,
                last: AtomicU64::new(count),
                heard: AtomicU64::new(0),
                told: Mutex::default(),
                wake: tokio::sync::Notify::new(),
                rows: std::array::from_fn(|_| Mutex::new(())),
            }),
        }
    }
    pub(crate) fn next(&self) -> u64 {
        if self.shared.copied {
            return self.shared.count.load(Ordering::SeqCst);
        }
        self.shared.count.fetch_add(1, Ordering::SeqCst) + 1
    }
    /// After the change is in the ledger.
    pub(crate) fn send(&self, session: String) {
        let order = {
            // `changed` must not take a later number without this session.
            let mut told = held(&self.shared.told);
            let order = self.next();
            if let Some(told) = &mut *told {
                told.insert(session.clone(), order);
                self.shared.wake.notify_waiters();
            }
            // Before it is told: who begins to listen after that finds it here.
            self.shared.last.fetch_max(order, Ordering::SeqCst);
            order
        };
        let _ = held(&self.tell).send((session, order));
    }
    /// Ask after `subscribe`. No notice with a higher number is missed then. A
    /// state with at least this number has every change that was told here. It
    /// grows only with a change, so a copy that is up to date has it too.
    pub(crate) fn told(&self) -> u64 {
        self.shared.last.load(Ordering::SeqCst)
    }
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<(String, u64)> {
        held(&self.tell).subscribe()
    }
    /// Whether a page or a copy hears them.
    pub(crate) fn wanted(&self) -> bool {
        held(&self.shared.told).is_some() || held(&self.tell).receiver_count() > 0
    }
    /// From now on `changed` knows what was told.
    pub(crate) fn remember(&self) {
        held(&self.shared.told).get_or_insert_default();
    }
    /// A number, and everything told after `since` and before it.
    pub(crate) fn changed(&self, since: u64) -> (u64, Vec<(String, u64)>) {
        let told = held(&self.shared.told);
        let order = self.next();
        let changed = told.iter().flatten().filter(|(_, at)| **at > since);
        (order, changed.map(|(s, at)| (s.clone(), *at)).collect())
    }
    /// Until something is told after `since`.
    pub(crate) async fn told_after(&self, since: u64) {
        let any = || {
            held(&self.shared.told)
                .iter()
                .flatten()
                .any(|(_, at)| *at > since)
        };
        self.until(any).await;
    }
    /// Whether something was told after `since` that can concern every session.
    pub(crate) fn general(&self, since: u64) -> bool {
        let told = held(&self.shared.told);
        told.as_ref()
            .and_then(|told| told.get(""))
            .is_some_and(|at| *at > since)
    }
    pub(crate) async fn told_general(&self, since: u64) {
        self.until(|| self.general(since)).await;
    }
    async fn until(&self, done: impl Fn() -> bool) {
        loop {
            let wake = self.shared.wake.notified();
            tokio::pin!(wake);
            wake.as_mut().enable();
            if done() {
                return;
            }
            wake.await;
        }
    }
    pub(crate) fn heard(&self, at_ms: u64) {
        self.shared.heard.fetch_max(at_ms, Ordering::SeqCst);
    }
    /// How old the state is that is here. None where it is always the one of now.
    pub(crate) fn age_ms(&self) -> Option<u64> {
        let heard = self.shared.heard.load(Ordering::SeqCst);
        (self.shared.copied).then(|| now_ms().saturating_sub(heard))
    }
    /// Until the state here becomes old, or `old` is over. Never where it is
    /// always the one of now. The main says something every 5 s, so a copy whose
    /// line is only slow is not old.
    pub(crate) async fn turned(&self, old: bool) {
        while let Some(age) = self.age_ms() {
            if (age > OLD_MS) != old {
                return;
            }
            let wait = if old { 1000 } else { OLD_MS - age + 1 };
            clock::sleep(std::time::Duration::from_millis(wait)).await;
        }
        std::future::pending().await
    }
    /// The copy now has the state of this number. `None` when nobody knows
    /// what changed: then every stream ends, and the page reads anew.
    pub(crate) fn reached(&self, order: u64, changed: Option<Vec<(String, u64)>>) {
        self.shared.count.fetch_max(order, Ordering::SeqCst);
        let last = match &changed {
            Some(changed) => changed.iter().map(|(_, at)| *at).max().unwrap_or(0),
            None => order,
        };
        self.shared.last.fetch_max(last, Ordering::SeqCst);
        let mut tell = held(&self.tell);
        match changed {
            Some(changed) if changed.len() < KEPT / 2 => {
                for one in changed {
                    let _ = tell.send(one);
                }
            }
            _ => *tell = broadcast::channel(KEPT).0,
        }
        drop(tell);
        self.shared.wake.notify_waiters();
    }
    /// Something beside the sessions is not as a page was told.
    pub(crate) fn general_now(&self) {
        let _ = held(&self.tell).send((String::new(), self.next()));
    }
    /// Until the copy has at least this state.
    pub(crate) async fn at_least(&self, order: u64) {
        self.until(|| self.next() >= order).await;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Answers that come late are no reason to warn, silence is after 12 s.
    #[test]
    fn a_copy_says_when_its_state_is_old() {
        tasks::run(|sim| async move {
            let test = async {
                let notices = Notices::copied(1);
                notices.heard(now_ms());
                for late in [5, 7, 11, 9] {
                    let wait = Duration::from_secs(late);
                    assert!(clock::timeout(wait, notices.turned(false)).await.is_err());
                    notices.heard(now_ms());
                }
                let wait = Duration::from_secs(12);
                assert!(clock::timeout(wait, notices.turned(false)).await.is_err());
                let soon = Duration::from_secs(1);
                assert!(clock::timeout(soon, notices.turned(false)).await.is_ok());
                notices.heard(now_ms());
                assert!(
                    clock::timeout(Duration::from_secs(2), notices.turned(true))
                        .await
                        .is_ok()
                );
                // The main is never old.
                let day = Duration::from_secs(86_400);
                assert!(
                    clock::timeout(day, Notices::new().turned(false))
                        .await
                        .is_err()
                );
            };
            let time = async { while sim.next().await {} };
            tokio::join!(test, time);
        });
    }
}
