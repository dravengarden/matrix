//! Run under the Controller lock with the pre-start writer. The caller
//! supplies validated journals from outside the backup, never substitutes
//! an empty journal for missing evidence, and starts no jobs on error.
use super::{closure::boundary, *};
use crate::actor_ledger::RecoveryEvidence;
use std::collections::BTreeSet;

pub struct Journal<'a> {
    /// Full actor IDs from the Controller.
    pub controller: &'a [&'a str],
    /// Plain session IDs from Machines.
    pub deleted: &'a [&'a str],
    pub revoked: &'a [(&'a str, i64)],
}

impl Journal<'_> {
    fn replay(&self, writer: &mut HomeWriter) -> Result<()> {
        let mut ids = BTreeSet::new();
        for &id in self.deleted {
            ensure!(
                !id.trim().is_empty() && !id.contains(':'),
                "invalid Machine session"
            );
            ids.insert(format!("session:{id}"));
        }
        let mut deleted: BTreeSet<_> = self.controller.iter().copied().collect();
        deleted.extend(ids.iter().map(String::as_str));
        ensure!(
            deleted.iter().all(|id| id
                .split_once(':')
                .is_some_and(|(kind, key)| !kind.is_empty() && !key.trim().is_empty())),
            "expected full actor IDs"
        );
        writer.replay_journal(RecoveryEvidence {
            deleted: &deleted.into_iter().collect::<Vec<_>>(),
            revoked: self.revoked,
        })
    }
}

impl Recovery {
    /// The writer handles journal replay. The remaining barriers must be
    /// completed by their owners before the callback returns success.
    ///
    /// # Errors
    /// Refuses changed evidence, incomplete journal replay or a failed barrier.
    pub fn before_jobs(
        &self,
        home: &Home<'_>,
        writer: &mut HomeWriter,
        journal: &Journal<'_>,
        mut owner: impl FnMut(Step) -> Result<()>,
    ) -> Result<()> {
        ensure!(
            matches!(home.inspect_as(Some(self.epoch),false,self.reader),Decision::Open(ref current) if current==self),
            "Home changed during admission"
        );
        let handled: Epochs = writer.core::<Proof, _>(|tx| {
            home.check_writer(tx)?;
            let value: String = tx.query_row(
                "SELECT handled FROM core_start_proof WHERE singleton=1",
                [],
                |row| row.get(0),
            )?;
            Ok(serde_json::from_str(&value)?)
        })?;
        for step in self.steps(handled) {
            match step {
                Step::ReplayJournals => journal.replay(writer)?,
                other => owner(other)?,
            }
            boundary(match step {
                Step::HoldRemoteSessions => "sessions held",
                Step::ReplayJournals => "journals replayed",
                Step::EndAdminAccess(_) => "admin access ended",
                Step::ReconcileRestores(_) => "restores reconciled",
            })?;
        }
        if handled != self.epochs {
            writer.core::<Proof, _>(|tx| {
                ensure!(
                    tx.execute(
                        "UPDATE core_start_proof SET handled=? WHERE singleton=1 AND withdrawn=0",
                        [serde_json::to_string(&self.epochs)?]
                    )? == 1,
                    "lost closure"
                );
                boundary("before recovery commit")
            })?;
            boundary("after recovery commit")?;
        }
        Ok(())
    }
}
