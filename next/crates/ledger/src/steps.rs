//! What another thread does between two calls of this one is a matter of luck.
//! A test sets it here, and it happens before each call of its own thread.
use std::{cell::RefCell, panic::Location};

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
