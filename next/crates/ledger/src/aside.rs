//! A ledger call can wait for a disk or for its turn. A caller that also
//! serves the network hands that to another thread before it goes in here.
use std::sync::OnceLock;

/// Runs the work exactly once, before it returns, on the calling thread.
pub type Aside = fn(&mut dyn FnMut());

static ASIDE: OnceLock<Aside> = OnceLock::new();

/// Once for the process. Every call of every journal goes through it.
pub fn step_aside(with: Aside) {
    let _ = ASIDE.set(with);
}

pub(crate) fn aside<T>(work: impl FnOnce() -> T) -> T {
    let Some(with) = ASIDE.get() else {
        return work();
    };
    let mut work = Some(work);
    let mut value = None;
    with(&mut || value = work.take().map(|work| work()));
    value.expect("the ledger call ran")
}
