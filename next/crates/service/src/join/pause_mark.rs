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
    let (pause, stop) = last(tx, s, end)?;
    delivery::digest(&(s, pause, stop.map(|(id, _)| id)))
}

type Last = (Option<String>, Option<(String, Option<i64>)>);

/// The last Pause and the last full Stop with its place, up to one row.
fn last(tx: &Transaction<'_>, s: &str, end: i64) -> Result<Last> {
    let pause = tx.query_row(
        &format!("SELECT operation FROM service_reviews WHERE session=? AND rowid<=? AND {PAUSE} ORDER BY rowid DESC LIMIT 1"),
        (s,end), |r| r.get::<_,String>(0)).optional()?;
    // Pre-delivery Stops have no request binding. They precede marked requests.
    let stop = tx.query_row(
        &format!("SELECT input_id,(SELECT rowid FROM service_reviews WHERE session=?2 AND operation='request/'||substr(d.input_id,9))
            FROM deliveries d WHERE recipient=?1 AND consumed IS NOT NULL AND {STOP}
            AND EXISTS(SELECT 1 FROM service_ops WHERE session=?2 AND id=d.input_id)
            AND NOT EXISTS(SELECT 1 FROM service_reviews WHERE session=?2
                AND operation='request/'||substr(d.input_id,9) AND rowid>?3)
            ORDER BY consumed DESC LIMIT 1"),
        (key(s),s,end), |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    Ok((pause, stop))
}

/// Whether `seen` names this Stop, with any Pause that came before or after.
fn saw(
    tx: &Transaction<'_>,
    s: &str,
    seen: &str,
    stop: &str,
    place: Option<i64>,
    end: i64,
) -> Result<bool> {
    let place = place.unwrap_or(0);
    let mut stmt = tx.prepare(&format!(
        "SELECT operation FROM service_reviews WHERE session=? AND rowid>? AND rowid<=? AND {PAUSE} ORDER BY rowid DESC LIMIT 64"
    ))?;
    let later = stmt.query_map((s, place, end), |r| r.get::<_, String>(0))?;
    for pause in later
        .map(|p| p.map(Some))
        .chain([Ok(last(tx, s, place)?.0)])
    {
        if delivery::digest(&(s, pause?, Some(stop)))? == seen {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the author of a text knew the last Stop: they had seen a hold not
/// before it, or pressed it and every one after the last they had seen.
/// A Pause between them changes the mark but says nothing about the Stop.
pub(super) fn known(tx: &Transaction<'_>, s: &str, seen: &str, own: &[String]) -> Result<bool> {
    let mut end = i64::MAX;
    for _ in 0..=own.len() {
        let (_, stop) = last(tx, s, end)?;
        let Some((id, place)) = stop else {
            return Ok(true);
        };
        if saw(tx, s, seen, &id, place, end)? {
            return Ok(true);
        }
        let Some(place) = place.filter(|_| own.iter().any(|op| id == format!("command:{op}")))
        else {
            return Ok(false);
        };
        end = place - 1;
    }
    Ok(false)
}

pub(super) fn check(tx: &Transaction<'_>, session: &str, expected: Option<&str>) -> Result<()> {
    if let Some(expected) = expected {
        ensure!(read(tx, session)? == expected, STALE);
    }
    Ok(())
}
