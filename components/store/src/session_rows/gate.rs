//! Whether sessions may go to their actors at all.
use std::path::PathBuf;

use anyhow::{Result, ensure};

use super::Tx;
use crate::ledger_format::{self, GUARD, SESSIONS};

/// This release has to put sessions and the storm guard in use, and the host has to
/// refuse every release that cannot read both.
#[derive(Debug, Clone)]
pub struct Gate {
    pub(crate) floor: PathBuf,
    writes: &'static [u32],
}

impl Gate {
    /// `floor` is the file named by `MATRIX_LEDGER_READER_FLOOR`.
    #[must_use]
    pub const fn new(floor: PathBuf) -> Self {
        Self {
            floor,
            writes: ledger_format::WRITES,
        }
    }

    /// # Errors
    /// Says why this release, or this host, moves no session.
    pub fn check(&self) -> Result<()> {
        ensure!(
            self.writes.contains(&SESSIONS) && self.writes.contains(&GUARD),
            "this release does not move sessions"
        );
        ensure!(
            ledger_format::reader_floor(&self.floor) >= GUARD,
            "rollback_release_unverified"
        );
        Ok(())
    }

    /// Put both formats in use. Commit this before the first session.
    ///
    /// # Errors
    /// As [`Self::check`], or when the ledger does not take it.
    pub fn open(&self, tx: &Tx<'_>) -> Result<()> {
        ledger_format::mark_as(tx, &self.floor, SESSIONS, self.writes)?;
        ledger_format::mark_as(tx, &self.floor, GUARD, self.writes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor_ledger::{HomeWriter, RecoveryEvidence, Startup};
    use crate::ledger_format::LedgerState;
    use crate::session_rows::SessionTables;

    /// Not while a rollback may still select a release that cannot read them.
    #[test]
    fn sessions_move_only_when_the_host_refuses_older_releases() {
        let floor = tempfile::NamedTempFile::new().unwrap();
        let gate = Gate::new(floor.path().to_owned());
        let refused = || format!("{:#}", gate.check().unwrap_err());
        assert_eq!(refused(), "rollback_release_unverified");
        let reads = |reader: u32| {
            let floor_text = format!(r#"{{"schema":1,"readerSchema":{reader}}}"#);
            std::fs::write(floor.path(), floor_text).unwrap();
        };
        reads(SESSIONS);
        assert_eq!(refused(), "rollback_release_unverified");
        reads(GUARD);
        gate.check().unwrap();
        let without = Gate {
            writes: &[SESSIONS],
            ..gate
        };
        let refused = without.check().unwrap_err().to_string();
        assert_eq!(refused, "this release does not move sessions");
    }

    /// A release without the guard would let go what waits.
    #[test]
    fn a_release_without_the_guard_refuses_a_ledger_with_a_moved_session() {
        let dir = tempfile::tempdir().unwrap();
        let floor = dir.path().join("floor.json");
        std::fs::write(&floor, format!(r#"{{"schema":1,"readerSchema":{GUARD}}}"#)).unwrap();
        let evidence = RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        let mut home = HomeWriter::open(dir.path(), 10, 1_000, Startup::Live, evidence).unwrap();
        home.install_core::<SessionTables>().unwrap();
        let is = |reader| ledger_format::inspect_as(dir.path(), reader);
        assert_eq!(is(SESSIONS), LedgerState::Unused);
        let gate = Gate::new(floor);
        home.core::<SessionTables, _>(|tx| gate.open(tx)).unwrap();
        assert!(matches!(is(SESSIONS), LedgerState::TooNew(_)));
        assert_eq!(is(GUARD), LedgerState::InUse(GUARD));
    }
}
