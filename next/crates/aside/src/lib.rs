//! What can wait for a disk, for its turn or for another task leaves the
//! network thread first. A caller that serves the network says once how, in
//! `step_aside`. Everywhere else the work just runs.
use std::sync::{LockResult, MutexGuard, OnceLock, PoisonError, TryLockError, TryLockResult};

/// Runs the work exactly once, before it returns, on the calling thread.
pub type Aside = fn(&mut dyn FnMut());

static ASIDE: OnceLock<Aside> = OnceLock::new();

/// Once for the process.
pub fn step_aside(with: Aside) {
    let _ = ASIDE.set(with);
}

pub fn aside<T>(work: impl FnOnce() -> T) -> T {
    let Some(with) = ASIDE.get() else {
        return work();
    };
    let mut work = Some(work);
    let mut value = None;
    with(&mut || value = work.take().map(|work| work()));
    value.expect("the work ran")
}

/// The one of std, whose holder may be waiting for the ledger or a file. A free
/// one costs nothing more. Who has to wait for it does so off the network
/// thread, so one that is held for long stops only those who need it.
#[derive(Debug, Default)]
pub struct Mutex<T>(std::sync::Mutex<T>);

impl<T> Mutex<T> {
    pub const fn new(value: T) -> Self {
        Self(std::sync::Mutex::new(value))
    }

    pub fn lock(&self) -> LockResult<MutexGuard<'_, T>> {
        match self.0.try_lock() {
            Ok(free) => Ok(free),
            Err(TryLockError::Poisoned(held)) => Err(PoisonError::new(held.into_inner())),
            Err(TryLockError::WouldBlock) => aside(|| self.0.lock()),
        }
    }

    pub fn try_lock(&self) -> TryLockResult<MutexGuard<'_, T>> {
        self.0.try_lock()
    }

    pub fn is_poisoned(&self) -> bool {
        self.0.is_poisoned()
    }

    pub fn into_inner(self) -> LockResult<T> {
        self.0.into_inner()
    }
}

#[test]
fn a_poisoned_one_says_so_and_still_gives_its_value() {
    let of = Mutex::new(7);
    let broke = std::thread::scope(|all| {
        all.spawn(|| {
            let _held = of.lock().unwrap();
            panic!("scripted");
        })
        .join()
    });
    assert!(broke.is_err() && of.is_poisoned());
    assert_eq!(*of.lock().unwrap_or_else(PoisonError::into_inner), 7);
}
