//! The texts that nobody had read when a purged session ended in an older ledger.
//!
//! They stay until a person removes them, and nothing else does it: a purge was a wish for
//! permanent deletion, so what is kept in spite of it is shown and can really go. The note
//! of the purge in the ledger has them, and that of the decision in the main Store.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::OptionalExtension as _;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::task::spawn_blocking;

use super::{
    PurgeTables, StorageBackend, Store, has_tables, older, overwriting, put_setting, read, sql,
};
#[cfg(any(test, feature = "test-support"))]
use crate::store::preferences::faults;
use crate::{
    actor_ledger::{Ledger, WriteClass},
    store::{ledger_place::copies, session_marks::DECISION},
};

/// Where the note of a decision has them.
const UNREAD: &str = "unread";

/// What is kept of one purged session.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Kept {
    /// How many there are. The removal asks for it.
    pub texts: usize,
    /// More than one only after a restore.
    pub notes: Vec<Value>,
    /// The notes that nobody can read, with the reason. They may have more texts, so the
    /// texts of this session cannot be removed until they are repaired.
    pub unreadable: Vec<String>,
}

/// Where a removed text may still be. The person has to read it with the answer.
pub const STILL_THERE: &str = "The kept text is removed. It may still be in other places: a sender has the message that came back to it. The history and the messages of the ended session in the ledger go with its normal clean-up, which does not write over them. The log files of both databases have the old pages until they are written over, and older backups have it until they expire.";

impl Kept {
    fn add(&mut self, unread: Value) {
        if older::texts(&unread) > 0 && !self.notes.contains(&unread) {
            self.texts += older::texts(&unread);
            self.notes.push(unread);
        }
    }

    fn read_note(&mut self, place: &str, note: Result<Value>) {
        match note {
            Ok(note) => self.add(note),
            Err(error) => self.unreadable.push(format!("{place}: {error:#}")),
        }
    }
}

/// The notes of all decisions: the key, the session and the note. One that cannot be read
/// says nothing about the others.
async fn decisions(
    db: &mut sqlx::SqliteConnection,
) -> Result<Vec<(String, String, Result<Value>)>> {
    let query =
        "SELECT key, value FROM settings WHERE substr(key, 1, length($1)) = $1 ORDER BY key";
    let rows: Vec<(String, String)> = sql::query_as(query).bind(DECISION).fetch_all(db).await?;
    let mut found = Vec::new();
    for (key, note) in rows {
        // The time follows the session.
        let session = key[DECISION.len()..].rsplit_once(':');
        if let Some((session, _)) = session {
            found.push((
                key.clone(),
                session.to_owned(),
                serde_json::from_str(&note).map_err(Into::into),
            ));
        }
    }
    Ok(found)
}

impl Store {
    /// What nobody had read, before and after [`Self::purge_again`]. Who may still have to
    /// decide is shown it too.
    pub(in crate::store) async fn unread_at_purge(
        &self,
        ledger: &Ledger,
        session: &str,
    ) -> Result<Value> {
        let (session, cas) = (session.to_owned(), ledger.cas().clone());
        read(ledger, move |db| {
            if has_tables(db)? {
                let query = "SELECT unread FROM core_purge_sessions WHERE session_id=?";
                let noted: Option<Option<String>> = db
                    .query_row(query, [&session], |row| row.get(0))
                    .optional()?;
                if let Some(unread) = noted {
                    return unread.map_or(Ok(Value::Null), |it| Ok(serde_json::from_str(&it)?));
                }
            }
            older::unread(db, &cas, &session)
        })
        .await
    }

    /// Every purged session of which texts are kept, with the texts.
    ///
    /// # Errors
    /// When one of the databases cannot be read. A damaged note is shown with its session.
    pub async fn kept_texts(&self, ledger: &Ledger) -> Result<BTreeMap<String, Kept>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only a SQLite Store has a ledger")
        };
        let noted: Vec<(String, String)> = read(ledger, |db| {
            if !has_tables(db)? {
                return Ok(Vec::new());
            }
            let query = "SELECT session_id, unread FROM core_purge_sessions \
                         WHERE unread IS NOT NULL";
            let mut query = db.prepare(query)?;
            let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await?;
        let mut kept: BTreeMap<String, Kept> = BTreeMap::new();
        for (session, unread) in noted {
            let unread = serde_json::from_str(&unread).map_err(Into::into);
            let kept = kept.entry(session).or_default();
            kept.read_note("the note of the purge", unread);
        }
        let mut db = db.pool.acquire().await?;
        for (key, session, note) in decisions(&mut db).await? {
            let unread = note.map(|mut note| note[UNREAD].take());
            kept.entry(session).or_default().read_note(&key, unread);
        }
        kept.retain(|_, kept| kept.texts > 0 || !kept.unreadable.is_empty());
        Ok(kept)
    }

    /// A person removes them for good. `texts` is how many [`Self::kept_texts`] has shown,
    /// and `by` is who it was. The rest of both notes stays, or the session could come back.
    ///
    /// # Errors
    /// Nothing is removed when there are more or fewer, or when a note of this session cannot
    /// be read. After any other error the same call may be repeated, with the number that is
    /// shown then.
    pub async fn remove_kept_texts(
        &self,
        ledger: &Ledger,
        session: &str,
        texts: usize,
        by: &Value,
    ) -> Result<&'static str> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only a SQLite Store has a ledger")
        };
        // The copies are beside the ledger. Without them the text would only seem gone.
        let home = self.moved.directory.get().cloned();
        let home = home.context("the copies of earlier choices cannot be reached")?;
        let there = self.kept_texts(ledger).await?.remove(session);
        let there = there.unwrap_or_default();
        ensure!(
            there.unreadable.is_empty(),
            "a note of this session cannot be read, nothing was removed: {}",
            there.unreadable.join(", ")
        );
        let there = there.texts;
        ensure!(
            there == texts && there > 0,
            "{there} texts of this session are kept, not {texts}; nothing was removed"
        );
        // First here: a decision that is not finished takes them from here.
        let id = session.to_owned();
        let forget = ledger.core::<PurgeTables, _>(WriteClass::Control, move |tx| {
            let forget = "UPDATE core_purge_sessions SET unread=NULL WHERE session_id=?";
            overwriting(tx, || Ok(tx.execute(forget, [id])?))?;
            Ok(())
        });
        forget.await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the ledger forgot kept texts")?;
        forget_in_choices(home, session).await?;
        let mut tx = sql::immediate(&db.pool, "session_lineage::remove_kept_texts").await?;
        let before: i64 = sql::query_scalar("PRAGMA secure_delete")
            .fetch_one(&mut *tx)
            .await?;
        let on: i64 = sql::query_scalar("PRAGMA secure_delete=ON")
            .fetch_one(&mut *tx)
            .await?;
        ensure!(on == 1, "the main Store would keep the text");
        let at_ms = chrono::Utc::now().timestamp_millis();
        for (key, of, note) in decisions(&mut tx).await? {
            if of != session {
                continue;
            }
            let mut note = note?;
            if older::texts(&note[UNREAD]) > 0 {
                note[UNREAD] = json!({"removed_at_ms": at_ms, "by": by});
                put_setting(&mut tx, &key, &note.to_string()).await?;
            }
        }
        let _: i64 = sql::query_scalar(&format!("PRAGMA secure_delete={before}"))
            .fetch_one(&mut *tx)
            .await?;
        sql::commit(tx).await?;
        tracing::warn!(session, texts, %by, "a person removed the kept texts of a purged session");
        Ok(STILL_THERE)
    }
}

/// What earlier choices between two stores have kept of the session. The next sweep would
/// do it too.
async fn forget_in_choices(home: PathBuf, session: &str) -> Result<()> {
    let gone = BTreeSet::from([session.to_owned()]);
    spawn_blocking(move || {
        let now = chrono::Utc::now().timestamp_millis();
        let (files, failed) = copies::end_copies(&home, now)?;
        for (path, words) in files {
            if !words.is_disjoint(&gone) {
                copies::forget_in_copy(&path, &gone)?;
            }
        }
        failed.map_or(Ok(()), Err)
    })
    .await?
}
