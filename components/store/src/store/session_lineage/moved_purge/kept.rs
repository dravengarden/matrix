//! The texts that nobody had read when a purged session ended in an older ledger.
//!
//! They stay until a person removes them, and nothing else does it: a purge was a wish for
//! permanent deletion, so what is kept in spite of it is shown and can really go. The note
//! of the purge in the ledger has them, and that of the decision in the main Store.
use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, bail, ensure};
use rusqlite::OptionalExtension as _;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::task::spawn_blocking;

use super::{PurgeTables, StorageBackend, Store, has_tables, older, put_setting, read, sql};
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
}

impl Kept {
    fn add(&mut self, unread: Value) {
        if older::texts(&unread) > 0 && !self.notes.contains(&unread) {
            self.texts += older::texts(&unread);
            self.notes.push(unread);
        }
    }
}

/// The notes of all decisions: the key, the session and the note.
async fn decisions(db: &mut sqlx::SqliteConnection) -> Result<Vec<(String, String, Value)>> {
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
                serde_json::from_str(&note)?,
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
    /// When one of the notes cannot be read.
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
            let unread = serde_json::from_str(&unread)?;
            kept.entry(session).or_default().add(unread);
        }
        let mut db = db.pool.acquire().await?;
        for (_, session, mut note) in decisions(&mut db).await? {
            kept.entry(session).or_default().add(note[UNREAD].take());
        }
        kept.retain(|_, kept| kept.texts > 0);
        Ok(kept)
    }

    /// A person removes them for good. `texts` is how many [`Self::kept_texts`] has shown,
    /// and `by` is who it was. The rest of both notes stays, or the session could come back.
    ///
    /// # Errors
    /// Nothing is removed when there are more or fewer. After any other error the same call
    /// may be repeated, with the number that is shown then.
    pub async fn remove_kept_texts(
        &self,
        ledger: &Ledger,
        session: &str,
        texts: usize,
        by: &Value,
    ) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only a SQLite Store has a ledger")
        };
        let there = self.kept_texts(ledger).await?.remove(session);
        let there = there.map_or(0, |kept| kept.texts);
        ensure!(
            there == texts && there > 0,
            "{there} texts of this session are kept, not {texts}; nothing was removed"
        );
        // First here: a decision that is not finished takes them from here.
        let id = session.to_owned();
        let forget = ledger.core::<PurgeTables, _>(WriteClass::Control, move |tx| {
            // Without it the text stays in the file until its pages are used again.
            let set = |on: i64| {
                tx.query_row(&format!("PRAGMA secure_delete={on}"), [], |row| {
                    row.get::<_, i64>(0)
                })
            };
            let before: i64 = tx.query_row("PRAGMA secure_delete", [], |row| row.get(0))?;
            ensure!(set(1)? == 1, "the ledger would keep the text");
            let forget = "UPDATE core_purge_sessions SET unread=NULL WHERE session_id=?";
            let done = tx.execute(forget, [id]);
            set(before)?;
            done?;
            Ok(())
        });
        forget.await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the ledger forgot kept texts")?;
        self.forget_in_choices(session).await?;
        let mut tx = sql::immediate(&db.pool, "session_lineage::remove_kept_texts").await?;
        let before: i64 = sql::query_scalar("PRAGMA secure_delete")
            .fetch_one(&mut *tx)
            .await?;
        let on: i64 = sql::query_scalar("PRAGMA secure_delete=ON")
            .fetch_one(&mut *tx)
            .await?;
        ensure!(on == 1, "the main Store would keep the text");
        let at_ms = chrono::Utc::now().timestamp_millis();
        for (key, of, mut note) in decisions(&mut tx).await? {
            if of == session && older::texts(&note[UNREAD]) > 0 {
                note[UNREAD] = json!({"removed_at_ms": at_ms, "by": by});
                put_setting(&mut tx, &key, &note.to_string()).await?;
            }
        }
        let _: i64 = sql::query_scalar(&format!("PRAGMA secure_delete={before}"))
            .fetch_one(&mut *tx)
            .await?;
        sql::commit(tx).await?;
        tracing::warn!(session, texts, %by, "a person removed the kept texts of a purged session");
        Ok(())
    }

    /// What earlier choices between two stores have kept of the session. The next sweep
    /// would do it too.
    async fn forget_in_choices(&self, session: &str) -> Result<()> {
        let Some(home) = self.moved.directory.get().cloned() else {
            return Ok(());
        };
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
}
