//! A Machine with another credential from the vault replaces its idle workers.
//! For their sessions it is the planned end of an idle worker.
use super::*;
use machine_link::View;
use rusqlite::Transaction;
use transcript::Stream;

/// The exit at `position` is planned, unless somebody ends the session.
pub(super) fn planned(tx: &Transaction<'_>, v: &View, position: u64) -> Result<()> {
    // One that ended before Ready has no worker in its row yet.
    let marked = tx.execute(
        "UPDATE service_runs SET idle_position=?1,worker=?3
         WHERE session=?2 AND (worker IS NULL OR worker=?3) AND epoch=?4 AND exited=0
         AND NOT EXISTS(SELECT 1 FROM service_ends e WHERE e.session=?2 AND e.epoch=?4)",
        (
            position,
            &v.binding.launch.session_id,
            &v.binding.worker,
            v.binding.epoch,
        ),
    )?;
    if marked == 1 {
        // A prompt that waited for this worker goes on with the next one.
        tx.execute(
            "INSERT OR REPLACE INTO service_idle_queue VALUES(?,?)",
            (&v.binding.launch.session_id, v.binding.epoch),
        )?;
    }
    Ok(())
}

/// The line was down when the worker ended. Its replacement proves that it
/// did. What it was doing or did not deliver is a person's decision, as for
/// every worker that is gone.
pub(super) fn missed(tx: &Transaction<'_>, v: &View) -> Result<()> {
    let s = &v.binding.launch.session_id;
    let (Some(w), false) = (&v.binding.worker, v.exited) else {
        return Ok(());
    };
    if machine::view(tx, s)?.as_ref() != Some(v) {
        return Ok(());
    }
    let seen = Stream::new(s, w)?.position(tx)?;
    if v.turn().is_none()
        && v.permissions.is_empty()
        && !v.crashed
        && !v.worker_fault
        && seen.observed == v.position
        && seen.received == v.position
        && anyway::latest(tx, s, v)?.is_none_or(|id| !undecided(tx, &id).unwrap_or(true))
    {
        planned(tx, v, v.position + 1)?;
        return anyway::close(tx, s, &format!("roll:{w}"), v, true);
    }
    if !v.unreachable {
        let mut next = v.clone();
        next.unreachable = true;
        machine::save(tx, Some(v), &next)?;
    }
    Ok(())
}

fn undecided(tx: &Transaction<'_>, id: &str) -> Result<bool> {
    let raw: Option<Vec<u8>> = tx.query_row(
        "SELECT outcome FROM attempts WHERE attempt_id=?",
        [id],
        |r| r.get(0),
    )?;
    Ok(match raw {
        Some(raw) => matches!(a::decode::<a::Outcome>(&raw)?, a::Outcome::Unknown(_)),
        None => true,
    })
}
