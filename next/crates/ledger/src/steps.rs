//! What another thread does between two calls of this one is a matter of luck.
//! A test sets it here, and it happens before each call of its own thread.
use crate::Journal;
use std::{
    cell::RefCell,
    panic::Location,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};

type Step = Box<dyn FnMut(&'static Location<'static>)>;

thread_local! { static STEP: RefCell<Option<Step>> = const { RefCell::new(None) } }

pub fn each(step: Option<Step>) {
    // What is dropped here may call the ledger itself.
    drop(STEP.try_with(|s| s.replace(step)));
}

pub(crate) fn before(place: &'static Location<'static>) {
    // Not inside itself.
    if let Ok(Some(mut step)) = STEP.try_with(RefCell::take) {
        step(place);
        each(Some(step));
    }
}

/// How many steps SQLite took for all changes since this call. Unlike time, it
/// is the same on every machine and in every run: a commit takes a few less if
/// another thread was quick enough to prepare it, so none does from here on.
#[track_caller]
pub fn count(db: &Journal) -> anyhow::Result<Arc<AtomicU64>> {
    db.turn(Location::caller(), |db| {
        db.ahead.end();
        let all = Arc::new(AtomicU64::new(0));
        let seen = all.clone();
        db.db.progress_handler(
            1,
            Some(move || {
                seen.fetch_add(1, Relaxed);
                false
            }),
        )?;
        Ok(all)
    })
}
