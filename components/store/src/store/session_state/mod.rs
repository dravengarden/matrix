//! One transfer decision for details, binding and settled receipts.
//! No storage format or startup caller is enabled here.
use crate::session_rows::Tx;
use anyhow::Result;

#[cfg(test)]
pub(in crate::store) mod test_support;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Origins {
    pub main: Option<i64>,
    pub home: Option<i64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Subject {
    pub session: String,
    pub incarnation: i64,
    pub owner_generation: u64,
    pub origins: Origins,
}

/// The receipt of the transfer that installed this generation. Both files
/// must name the same transfer even if a restored file reused the counter.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Witness {
    pub subject: Subject,
    pub generation: u64,
    pub transfer: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Intent {
    pub previous: Option<Witness>,
    pub next: Witness,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Mark {
    Moving(Intent),
    Moved(Witness),
    Returning(Intent),
    Held,
}

/// A returned witness survives removal of the active Main mark. During a
/// subsequent move, it stays until the Main finalization commit.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct Main {
    pub mark: Option<Mark>,
    pub returned: Option<Witness>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum LedgerState {
    Unreadable,
    /// Positive evidence of no prior use, never inferred from empty rows.
    Unused,
    Prepared(Intent),
    Actor(Witness),
    Leaving(Intent),
    Returned(Witness),
    Purged,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Recovery {
    Main,
    Home,
    UndoMove,
    FinishMove,
    UndoReturn,
    FinishReturn,
    FinishPurge,
    /// Load unmarked Main rows for display. Only the existing hold decides
    /// whether the session can send. Do not run repairs on this answer.
    DisplayOnly,
    Hold,
}

impl Witness {
    fn fits(&self, expected: &Subject) -> bool {
        self.subject == *expected && self.generation != 0 && !self.transfer.is_empty()
    }
}

impl Intent {
    fn fits(&self, expected: &Subject) -> bool {
        self.next.fits(expected)
            && self
                .previous
                .as_ref()
                .map_or(self.next.generation == 1, |prior| {
                    prior.fits(expected)
                        && prior.transfer != self.next.transfer
                        && prior.generation.checked_add(1) == Some(self.next.generation)
                })
    }
}

/// A transient answer requires finalization under exclusion and a fresh
/// comparison before opening either lane. A tombstone is supplied only after
/// validating the purge receipt for this incarnation.
pub(super) fn recover(expected: &Subject, main: &Main, ledger: &LedgerState) -> Recovery {
    use LedgerState::{Actor, Leaving, Prepared, Returned};
    use Mark::{Moved, Moving, Returning};
    use Recovery::{FinishMove, FinishReturn, UndoMove, UndoReturn};
    match (&main.mark, &main.returned, ledger) {
        (_, _, LedgerState::Purged) => Recovery::FinishPurge,
        (None, _, LedgerState::Unreadable) => Recovery::DisplayOnly,
        (None, None, LedgerState::Unused) => Recovery::Main,
        (None, Some(a), Returned(b)) if a == b && a.fits(expected) => Recovery::Main,
        (None, prior, Prepared(b)) if prior == &b.previous && b.fits(expected) => UndoMove,
        (Some(Moving(a)), prior, Prepared(b))
            if a == b && prior == &a.previous && a.fits(expected) =>
        {
            UndoMove
        }
        (Some(Moving(a)), prior, Actor(b))
            if prior == &a.previous && a.next == *b && a.fits(expected) =>
        {
            FinishMove
        }
        (Some(Moved(a)), None, Actor(b)) if a == b && a.fits(expected) => Recovery::Home,
        (Some(Moved(a)), None, Leaving(b))
            if b.previous.as_ref() == Some(a) && b.fits(expected) =>
        {
            UndoReturn
        }
        (Some(Returning(a)), None, Leaving(b))
            if a == b && a.previous.is_some() && a.fits(expected) =>
        {
            UndoReturn
        }
        (Some(Returning(a)), None, Returned(b))
            if a.next == *b && a.previous.is_some() && a.fits(expected) =>
        {
            FinishReturn
        }
        _ => Recovery::Hold,
    }
}

/// The caller gets only a checked capability. Implementations must recheck
/// the subject and file witnesses inside each transaction, including joins.
/// No implementation is provided until the part has its restore column.
pub(super) trait StateAccess {
    type Main<'a>
    where
        Self: 'a;
    type Home<'a>: HomeAccess
    where
        Self: 'a;
    fn locate(&self, subject: &Subject) -> Result<Location<Self::Main<'_>, Self::Home<'_>>>;
}

pub(super) enum Location<M, H> {
    Main(M),
    Home(H),
    Held(String),
}

pub(super) trait HomeAccess {
    fn rows<T>(
        &self,
        read: impl FnOnce(&rusqlite::Connection, &str) -> Result<T> + Send + 'static,
    ) -> impl Future<Output = Result<T>> + Send
    where
        T: Send + 'static;
    fn change<T>(
        &self,
        write: impl FnOnce(&Tx<'_>, &str) -> Result<T> + Send + 'static,
    ) -> impl Future<Output = Result<T>> + Send
    where
        T: Send + 'static;
    fn within<'a>(&self, tx: &Tx<'a>) -> Result<Tx<'a>>;
}
