//! Which documents went to the translator, and what is still to be erased there.
//! It erases whole libraries, so each document is a library of its own. Deleting
//! a pin or a session never waits for the translator: the commit only turns the
//! rows here into open erases, which are repeated until they are done.
use super::{Reading, blocking};
use crate::join::Joined;
use anyhow::Result;
use clock::Instant;
use rusqlite::{OptionalExtension, Transaction};
use serde_json::json;
use std::{
    collections::HashMap,
    time::{Duration, UNIX_EPOCH},
};
use tokio::sync::watch;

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

/// Rows of one read, well below a millisecond.
const PAGE: i64 = 1000;

/// A row without a session is an erase, open until it has the time of the first
/// one that was done. It holds hashes only. The place
/// is the store beside this service. A copy of the ledger that was brought back
/// names another one, so it erases nothing by itself.
pub(super) const TABLE: &str = "CREATE TABLE IF NOT EXISTS reader_sent(
  id INTEGER PRIMARY KEY,person TEXT NOT NULL,library TEXT NOT NULL,place TEXT NOT NULL,
  session TEXT,pin TEXT,erased INTEGER,UNIQUE(person,library,place)) STRICT;";

/// A deletion looks for its rows inside the ledger's write. Older releases look
/// at tables only, so the way back stays open.
pub(super) const INDEXES: [&str; 2] = [
    "CREATE INDEX IF NOT EXISTS reader_sent_session ON reader_sent(session)",
    "CREATE INDEX IF NOT EXISTS reader_sent_pin ON reader_sent(pin)",
];

fn has(tx: &Transaction<'_>, table: &str) -> Result<bool> {
    let sql = "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?)";
    Ok(tx.query_row(sql, [table], |r| r.get(0))?)
}

/// A document of the page: its session, and its pin or the file's path there.
struct Document {
    session: String,
    pin: Option<String>,
    path: Option<String>,
}
/// None unless a session has it and this person can read that.
fn document(
    tx: &Transaction<'_>,
    subject: &str,
    library: &str,
    path: &str,
) -> Result<Option<Document>> {
    let (kind, name) = library.split_once(':').unwrap_or_default();
    let session: Option<String> = match (kind, name) {
        ("session", name) => Some(name.to_owned()),
        ("doc", pin) if has(tx, "message_pins")? => tx
            .query_row("SELECT session FROM message_pins WHERE id=?", [pin], |r| {
                r.get(0)
            })
            .optional()?,
        _ => None,
    };
    let Some(session) = session else {
        return Ok(None);
    };
    if !Joined::may_read(tx, subject, &session)? {
        return Ok(None);
    }
    // A pin is one document, whatever path the page gives it.
    let (pin, path) = match kind {
        "doc" => (Some(name.to_owned()), None),
        _ => (None, Some(path.to_owned())),
    };
    Ok(Some(Document { session, pin, path }))
}

/// The deleted session's name goes, from so many rows at once. What was sent
/// stays known until it is gone. False when nothing was left.
pub(crate) fn forget(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    Ok(has(tx, "reader_sent")?
        && tx.execute(
            "UPDATE reader_sent SET session=NULL,pin=NULL WHERE id IN
             (SELECT id FROM reader_sent WHERE session=? LIMIT 256)",
            [session],
        )? > 0)
}

/// The same for one pinned document. Its session and the others stay.
pub(crate) fn forget_pin(tx: &Transaction<'_>, pin: &str) -> Result<()> {
    if has(tx, "reader_sent")? {
        tx.execute(
            "UPDATE reader_sent SET session=NULL,pin=NULL WHERE pin=?",
            [pin],
        )?;
    }
    Ok(())
}

const PLACE: &str = "here";

impl Reading {
    /// The library of this document, noted before its first text leaves. None
    /// when no session has the document: nobody could ever erase it.
    pub(super) fn library(
        &self,
        subject: &str,
        library: &str,
        path: &str,
    ) -> Result<Option<String>> {
        let person = &self.hidden("person", subject);
        let find = |tx: &Transaction<'_>| -> Result<_> {
            let Some(document) = document(tx, subject, library, path)? else {
                return Ok(None);
            };
            let name = json!([document.session, document.pin, document.path]);
            let hidden = self.hidden("document", &name.to_string());
            let known: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM reader_sent WHERE person=? AND library=? AND place=?)",
                (person, &hidden, PLACE),
                |r| r.get(0),
            )?;
            Ok(Some((document, hidden, known)))
        };
        match self.db.read_with(find)? {
            Some((_, hidden, true)) => return Ok(Some(hidden)),
            None => return Ok(None),
            Some(_) => {}
        }
        self.db.write_with(|tx| {
            let Some((document, hidden, known)) = find(tx)? else {
                return Ok(None);
            };
            if !known {
                tx.execute(
                    "INSERT INTO reader_sent(person,library,place,session,pin) VALUES(?,?,?,?,?)",
                    (person, &hidden, PLACE, document.session, document.pin),
                )?;
            }
            Ok(Some(hidden))
        })
    }

    /// Reads at most `PAGE` rows at a time. Other work gets the ledger between.
    pub(super) fn erases(&self) -> Result<Vec<Erase>> {
        let (mut open, mut after) = (Vec::new(), 0);
        loop {
            let rows: Vec<(i64, Option<(String, String)>)> = self.db.read_with(|tx| {
                // Every row counts, or one page could look at the whole table.
                let sql = "SELECT id,session IS NULL AND place=?,person,library
                     FROM reader_sent WHERE id>? ORDER BY id LIMIT ?";
                let mut rows = tx.prepare(sql)?;
                let rows = rows.query_map((PLACE, after, PAGE), |r| {
                    let named = r.get(1)?;
                    let names = || Ok::<_, rusqlite::Error>((r.get(2)?, r.get(3)?));
                    Ok((r.get(0)?, if named { Some(names()?) } else { None }))
                })?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            })?;
            let Some((last, _)) = rows.last() else {
                return Ok(open);
            };
            after = *last;
            let erase = |(id, names): (i64, Option<(String, String)>)| {
                names.map(|(person, library)| (id, person, library))
            };
            open.extend(rows.into_iter().filter_map(erase));
        }
    }

    fn erased(&self, id: i64) -> Result<()> {
        let now = clock::wall().duration_since(UNIX_EPOCH)?.as_millis();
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
                () = clock::sleep(pause.max(LOOK)) => {}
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
                    eprintln!("translation: a deleted text is not erased there yet");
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
