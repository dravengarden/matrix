//! Writers one after the other, in the order they came. A plain mutex lets a
//! busy thread take it again and again while others starve.
use std::sync::{Condvar, Mutex, PoisonError};

#[derive(Default)]
pub(crate) struct Line {
    /// The next number to give out, and the one whose turn it is.
    numbers: Mutex<(u64, u64)>,
    turn: Condvar,
}

pub(crate) struct Turn<'a>(&'a Line);

impl Line {
    pub(crate) fn enter(&self) -> Turn<'_> {
        let mut numbers = self.numbers.lock().unwrap_or_else(PoisonError::into_inner);
        let mine = numbers.0;
        numbers.0 += 1;
        while numbers.1 != mine {
            numbers = self
                .turn
                .wait(numbers)
                .unwrap_or_else(PoisonError::into_inner);
        }
        Turn(self)
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut numbers = self
            .0
            .numbers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        numbers.1 += 1;
        self.0.turn.notify_all();
    }
}

#[cfg(test)]
impl Line {
    /// Numbers given out and not done, the one inside included.
    pub(crate) fn waiting(&self) -> usize {
        let numbers = self.numbers.lock().unwrap();
        usize::try_from(numbers.0 - numbers.1 - 1).unwrap()
    }
}
