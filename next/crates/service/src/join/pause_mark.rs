//! A hold is identified by the last Pause AND the last full Stop. Never
//! compare row numbers from different tables. A Stop's existing request
//! binding and a Pause's receipt are written in the same review stream.
//! A replay uses that receipt as its upper bound, never a later hold.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

pub(super) const STALE: &str =
    "not accepted: The queue was paused again. Check the queue before pressing Resume.";

const PAUSE: &str = "input_id='pause' AND json_extract(CAST(principal AS TEXT),'$[2].paused')=1";
const STOP: &str = "input_id GLOB 'command:*' AND CASE WHEN json_extract(CAST(payload AS TEXT),'$.tag')='message'
    THEN json_extract(json_extract(CAST(payload AS TEXT),'$.payload'),'$.tag')='stop'
    AND json_extract(json_extract(CAST(payload AS TEXT),'$.payload'),'$.turn_only') IS NOT TRUE END";

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    // Keep history reads independent of the number of prompts and worker events.
    tx.execute_batch(&format!(
        "CREATE INDEX IF NOT EXISTS service_pause_history ON service_reviews(session) WHERE {PAUSE};
         CREATE INDEX IF NOT EXISTS service_stop_history ON deliveries(recipient,consumed) WHERE {STOP};"
    ))?;
    Ok(())
}

pub(super) fn read(tx: &Transaction<'_>, session: &str) -> Result<String> {
    through(tx, session, None)
}

pub(super) fn through(tx: &Transaction<'_>, s: &str, operation: Option<&str>) -> Result<String> {
    let end = match operation {
        Some(op) => tx.query_row(
            "SELECT rowid FROM service_reviews WHERE session=? AND operation=?",
            (s, op),
            |r| r.get(0),
        )?,
        None => i64::MAX,
    };
    let pause = tx.query_row(
        &format!("SELECT operation FROM service_reviews WHERE session=? AND rowid<=? AND {PAUSE} ORDER BY rowid DESC LIMIT 1"),
        (s,end), |r| r.get::<_,String>(0)).optional()?;
    // Pre-delivery Stops have no request binding. They precede marked requests.
    let stop = tx.query_row(
        &format!("SELECT input_id FROM deliveries d WHERE recipient=?1 AND consumed IS NOT NULL AND {STOP}
            AND EXISTS(SELECT 1 FROM service_ops WHERE session=?2 AND id=d.input_id)
            AND NOT EXISTS(SELECT 1 FROM service_reviews WHERE session=?2
                AND operation='request/'||substr(d.input_id,9) AND rowid>?3)
            ORDER BY consumed DESC LIMIT 1"),
        (key(s),s,end), |r| r.get::<_,String>(0)).optional()?;
    delivery::digest(&(s, pause, stop))
}

pub(super) fn check(tx: &Transaction<'_>, session: &str, expected: Option<&str>) -> Result<()> {
    if let Some(expected) = expected {
        ensure!(read(tx, session)? == expected, STALE);
    }
    Ok(())
}
