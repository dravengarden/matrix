//! Which sessions' text went to the translator, and what is still to be erased
//! there. A deleted session never waits for the translator: its commit only
//! turns its rows here into open erases, which are repeated until they are done.
use super::{Reading, blocking, digest};
use crate::join::Joined;
use anyhow::Result;
use rusqlite::{OptionalExtension, Transaction};
use std::{
    collections::HashMap,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::watch, time::Instant};

type Erase = (i64, String, String);

const LOOK: Duration = Duration::from_secs(15);
/// Longer than any submission can take that began before the deletion.
const HOLD: Duration = Duration::from_secs(60);
const PAUSE: Duration = Duration::from_secs(60);
const LONGEST: Duration = Duration::from_secs(3600);
/// A copy of the translator's disk still has what was erased since it was made.
/// So every erase is sent again each day, and at every start, for a week. The
/// last one must succeed too: a machine can come back late from an old copy.
const DAY: Duration = Duration::from_secs(86_400);
const WEEK_MS: u64 = 7 * 86_400_000;

/// A row without a session is an erase, open until it has the time of the first
/// one that was done. It holds hashes only. The place
/// is the translator's address: another one cannot erase what this one has.
pub(super) const TABLE: &str = "CREATE TABLE IF NOT EXISTS reader_sent(
  id INTEGER PRIMARY KEY,person TEXT NOT NULL,library TEXT NOT NULL,place TEXT NOT NULL,
  session TEXT,erased INTEGER,UNIQUE(person,library,place)) STRICT;";

fn has(tx: &Transaction<'_>, table: &str) -> Result<bool> {
    let sql = "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?)";
    Ok(tx.query_row(sql, [table], |r| r.get(0))?)
}

/// The session that a document of the page belongs to, if this person can read it.
fn session(tx: &Transaction<'_>, subject: &str, library: &str) -> Result<Option<String>> {
    let name: Option<String> = match library.split_once(':') {
        Some(("session", name)) => Some(name.to_owned()),
        Some(("doc", pin)) if has(tx, "message_pins")? => tx
            .query_row("SELECT session FROM message_pins WHERE id=?", [pin], |r| {
                r.get(0)
            })
            .optional()?,
        _ => None,
    };
    let Some(name) = name else { return Ok(None) };
    Ok(Joined::may_read(tx, subject, &name)?.then_some(name))
}

/// The deleted session's name goes. What was sent stays known until it is gone.
pub(crate) fn forget(tx: &Transaction<'_>, session: &str) -> Result<()> {
    if has(tx, "reader_sent")? {
        tx.execute(
            "UPDATE reader_sent SET session=NULL WHERE session=?",
            [session],
        )?;
    }
    Ok(())
}

impl Reading {
    fn place(&self) -> String {
        digest(&self.settings.address)
    }

    /// The library of this session, noted before its first text leaves. None
    /// when no session has the document: nobody could ever erase it.
    pub(super) fn library(&self, subject: &str, library: &str) -> Result<Option<String>> {
        let person = &self.hidden("person", subject);
        let place = self.place();
        let find = |tx: &Transaction<'_>| -> Result<_> {
            let Some(session) = session(tx, subject, library)? else {
                return Ok(None);
            };
            let hidden = self.hidden("session", &session);
            let known: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM reader_sent WHERE person=? AND library=? AND place=?)",
                (person, &hidden, &place),
                |r| r.get(0),
            )?;
            Ok(Some((session, hidden, known)))
        };
        match self.db.read_with(find)? {
            Some((_, hidden, true)) => return Ok(Some(hidden)),
            None => return Ok(None),
            Some(_) => {}
        }
        self.db.write_with(|tx| {
            let Some((session, hidden, known)) = find(tx)? else {
                return Ok(None);
            };
            if !known {
                tx.execute(
                    "INSERT INTO reader_sent(person,library,place,session) VALUES(?,?,?,?)",
                    (person, &hidden, &place, session),
                )?;
            }
            Ok(Some(hidden))
        })
    }

    fn erases(&self) -> Result<Vec<Erase>> {
        self.db.read_with(|tx| {
            Ok(tx
                .prepare(
                    "SELECT id,person,library FROM reader_sent
                     WHERE session IS NULL AND place=? ORDER BY id",
                )?
                .query_map([self.place()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?)
        })
    }

    fn erased(&self, id: i64) -> Result<()> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
        let now = u64::try_from(now)?;
        self.db.write_with(|tx| {
            tx.execute(
                "DELETE FROM reader_sent WHERE id=? AND erased<=?",
                (id, now.saturating_sub(WEEK_MS)),
            )?;
            tx.execute(
                "UPDATE reader_sent SET erased=? WHERE id=? AND erased IS NULL",
                (now, id),
            )?;
            Ok(())
        })
    }

    /// One erase at a time, for as long as the service runs. The waits are not
    /// stored: a restart sends them all again.
    pub(super) async fn erase_all(self, mut stop: watch::Receiver<bool>) {
        // When each is due, and how often it failed since it was last done.
        let mut known: HashMap<i64, (Instant, u32)> = HashMap::new();
        let mut hold = Duration::ZERO;
        let mut pause = Duration::ZERO;
        while !*stop.borrow() {
            let r = self.clone();
            if let Ok(mut open) = blocking(move || r.erases()).await {
                let now = Instant::now();
                known.retain(|id, _| open.iter().any(|(open, ..)| open == id));
                open.retain(|(id, ..)| known.entry(*id).or_insert((now + hold, 0)).0 <= now);
                // One that always fails must not keep the others waiting.
                open.sort_by_key(|(id, ..)| known[id].1);
                pause = self.erase_these(open, &mut known, pause, &stop).await;
                hold = HOLD;
            }
            tokio::select! {
                _ = stop.wait_for(|stopping| *stopping) => return,
                () = tokio::time::sleep(pause.max(LOOK)) => {}
            }
        }
    }

    /// Ends at the first one that fails, with the pause before the next try.
    async fn erase_these(
        &self,
        due: Vec<Erase>,
        known: &mut HashMap<i64, (Instant, u32)>,
        pause: Duration,
        stop: &watch::Receiver<bool>,
    ) -> Duration {
        let mut pause = pause;
        for (id, person, library) in due {
            let r = self.clone();
            let done = self.client.erase(&person, &library).await
                && blocking(move || r.erased(id)).await.is_ok();
            if *stop.borrow() {
                return pause;
            }
            if !done {
                if pause.is_zero() {
                    eprintln!("translation: a deleted session is not erased there yet");
                }
                known.entry(id).and_modify(|(_, failed)| *failed += 1);
                return (pause * 2).clamp(PAUSE, LONGEST);
            }
            known.insert(id, (Instant::now() + DAY, 0));
            pause = Duration::ZERO;
        }
        pause
    }
}
