//! How long a thread waited for the database and held it, for measurements.
use clock::Instant;
use std::{
    cell::Cell,
    ops::{Deref, DerefMut},
    time::Duration,
};

thread_local! {
    static SPENT: Cell<(Duration, Duration)> = const { Cell::new((Duration::ZERO, Duration::ZERO)) };
}

/// Of this thread since it started: waiting, then holding.
pub fn spent() -> (Duration, Duration) {
    SPENT.get()
}

pub(crate) struct Timed<G> {
    guard: G,
    since: Instant,
}

impl<G> Timed<G> {
    pub(crate) fn wait<E>(lock: impl FnOnce() -> Result<G, E>) -> Result<Self, E> {
        let asked = Instant::now();
        let guard = lock()?;
        let since = Instant::now();
        let (waited, held) = SPENT.get();
        SPENT.set((waited + (since - asked), held));
        Ok(Self { guard, since })
    }
}

impl<G> Drop for Timed<G> {
    fn drop(&mut self) {
        let (waited, held) = SPENT.get();
        SPENT.set((waited, held + self.since.elapsed()));
    }
}

impl<G: Deref> Deref for Timed<G> {
    type Target = G::Target;
    fn deref(&self) -> &G::Target {
        &self.guard
    }
}

impl<G: DerefMut> DerefMut for Timed<G> {
    fn deref_mut(&mut self) -> &mut G::Target {
        &mut self.guard
    }
}
