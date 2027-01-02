//! Writers one after the other, in the order they came. A plain mutex lets a
//! busy thread take it again and again while others starve.
use std::sync::{Arc, Condvar, Mutex, PoisonError};

#[derive(Default)]
pub(crate) struct Line {
    /// The next number to give out, and the one whose turn it is.
    numbers: Mutex<(u64, u64)>,
    turn: Condvar,
}

pub(crate) struct Turn<'a>(&'a Line);

/// Nothing is committed while it lives. For a last look and the first byte that
/// follows it: whoever has one may wait for no ledger, lock or network.
pub struct Still(Arc<Line>);

impl Still {
    pub(crate) fn enter(line: Arc<Line>) -> Self {
        line.come();
        Self(line)
    }
}

impl Drop for Still {
    fn drop(&mut self) {
        self.0.leave();
    }
}

impl Line {
    pub(crate) fn enter(&self) -> Turn<'_> {
        self.come();
        Turn(self)
    }

    fn come(&self) {
        let mut numbers = self.numbers.lock().unwrap_or_else(PoisonError::into_inner);
        let mine = numbers.0;
        numbers.0 += 1;
        while numbers.1 != mine {
            numbers = self
                .turn
                .wait(numbers)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn leave(&self) {
        let mut numbers = self.numbers.lock().unwrap_or_else(PoisonError::into_inner);
        numbers.1 += 1;
        self.turn.notify_all();
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.leave();
    }
}

impl Line {
    /// How many wait for the one inside.
    pub(crate) fn waiting(&self) -> u64 {
        let numbers = self.numbers.lock().unwrap_or_else(PoisonError::into_inner);
        (numbers.0 - numbers.1).saturating_sub(1)
    }
}
