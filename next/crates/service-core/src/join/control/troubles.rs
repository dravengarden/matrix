//! How the last turns of a session ended, for the log of what went wrong.
use super::*;

/// The newest turns of one session that are looked at.
const TURNS: usize = 200;

pub struct End {
    pub position: u64,
    pub at: u64,
    pub frame: String,
}

impl Joined {
    /// The provider of a session of this person and how its last turns ended,
    /// newest first. One ledger read of at most `TURNS` turns, each by its key.
    pub fn endings(&self, caller: &str, session: &str) -> Result<Option<(String, Vec<End>)>> {
        let person = Principal::Person(self.person(caller)?);
        self.db.read_with(|tx| {
            Self::registration_in(tx, session)?
                .filter(|reg| reg.owner.managed_by(&person))
                .map(|reg| Ok((reg.provider, ends(tx, session)?)))
                .transpose()
        })
    }
}

/// How the last turns ended, newest first.
fn ends(tx: &Transaction<'_>, session: &str) -> Result<Vec<End>> {
    let mut stmt = tx.prepare_cached(
        "SELECT f.position,f.changed,e.frame
         FROM (SELECT attempt FROM service_ops WHERE session=?1 AND attempt IS NOT NULL
           ORDER BY rowid DESC LIMIT ?2) o
         CROSS JOIN service_end n ON n.attempt=o.attempt AND n.session=?1
         CROSS JOIN service_frames f ON f.session=?1 AND f.epoch=n.worker AND f.seq=n.position
         CROSS JOIN transcript_events e ON e.session=?1 AND e.epoch=f.epoch AND e.seq=f.seq
         ORDER BY f.position DESC",
    )?;
    Ok(stmt
        .query_map((session, TURNS), |r| {
            Ok(End {
                position: r.get(0)?,
                at: r.get(1)?,
                frame: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}
