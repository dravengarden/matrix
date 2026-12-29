//! One witness for the last explicit hold. A second Pause may leave the
//! queue byte-for-byte unchanged. Its distinct operation still replaces this
//! witness in the same transaction. Replayed receipts never reach here.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

pub(super) const STALE: &str =
    "not accepted: The queue was paused again. Check the queue before pressing Resume.";

pub(super) fn read(tx: &Transaction<'_>, session: &str) -> Result<String> {
    let last = tx
        .query_row(
            "SELECT kind,operation FROM service_pause_marks WHERE session=?",
            [session],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    // Also name a hold inherited from a service without marks.
    delivery::digest(&(session, last))
}

pub(super) fn set(tx: &Transaction<'_>, session: &str, kind: &str, op: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO service_pause_marks VALUES(?,?,?)
         ON CONFLICT(session) DO UPDATE SET kind=excluded.kind,operation=excluded.operation",
        (session, kind, op),
    )?;
    Ok(())
}

pub(super) fn check(tx: &Transaction<'_>, session: &str, expected: Option<&str>) -> Result<()> {
    if let Some(expected) = expected {
        ensure!(read(tx, session)? == expected, STALE);
    }
    Ok(())
}
