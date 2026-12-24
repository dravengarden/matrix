//! New forks of a session whose rows are here, and its purge.

use anyhow::{Context as _, Result, ensure};
use rusqlite::{OptionalExtension, params};

use super::sqlite::{TranscriptTables, release_fork, sql_int};
use crate::actor_ledger::{CoreTx, Ledger, WriteClass};
use crate::store::transcripts::{Changed, ForkRows, Hold};

impl ForkRows for Ledger {
    fn hold(&self, fork_id: String, holds: Vec<Hold>) -> Changed {
        let ledger = self.clone();
        Box::pin(async move {
            let hold = move |tx: &CoreTx<'_, TranscriptTables>| hold_for_fork(tx, &fork_id, &holds);
            ledger.core(WriteClass::Command, hold).await
        })
    }

    fn release(&self, session_id: String, fork_id: String) -> Changed {
        let ledger = self.clone();
        Box::pin(async move {
            let release =
                move |tx: &CoreTx<'_, TranscriptTables>| release_fork(tx, &session_id, &fork_id);
            ledger.core(WriteClass::Control, release).await
        })
    }

    fn forget(&self, session_id: String) -> Changed {
        Box::pin(super::purge::forget(self.clone(), session_id))
    }
}

/// Hold all of these rows for the fork `fork_id`, or none. A hold that is there
/// already stays. Rows that can still change must be frozen first.
fn hold_for_fork(tx: &CoreTx<'_, TranscriptTables>, fork_id: &str, holds: &[Hold]) -> Result<()> {
    for hold in holds {
        let (id, before) = (&hold.session_id, sql_int(hold.before)?);
        ensure!(id != fork_id, "{id} cannot be a fork of itself");
        let held = |fork: &str| -> Result<Option<i64>> {
            let from = tx.query_row(
                "SELECT from_seq FROM core_transcript_forks
                 WHERE session_id=? AND fork_id=? AND before_seq>=?",
                params![id, fork, before],
                |row| row.get(0),
            );
            Ok(from.optional()?)
        };
        if held(fork_id)?.is_some() {
            continue;
        }
        let from: Option<i64> = match &hold.through {
            Some(fork) => held(fork)?,
            None => tx
                .query_row(
                    "SELECT cleared_before FROM core_transcript_sessions
                     WHERE session_id=?1 AND NOT importing AND deleted_at_ms IS NULL
                     AND cleared_before<=?2 AND next_seq>=?2 AND freeze_floor>=?2",
                    params![id, before],
                    |row| row.get(0),
                )
                .optional()?,
        };
        let from = from.with_context(|| {
            format!("the ledger does not have the rows of {id} before {before} for a fork")
        })?;
        tx.execute(
            "INSERT INTO core_transcript_forks VALUES(?,?,?,?)
             ON CONFLICT DO UPDATE SET from_seq=min(from_seq,excluded.from_seq),
             before_seq=max(before_seq,excluded.before_seq)",
            params![id, fork_id, from, before],
        )?;
    }
    Ok(())
}
