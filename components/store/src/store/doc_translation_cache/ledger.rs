//! The translation cache in the Home ledger.
//!
//! A key names its content, so neither place can give a wrong answer, only a
//! miss. That is why the move needs no ledger format: an older release goes on
//! with the rows in the main Store and at worst translates a block again.
use anyhow::{Result, ensure};
use rusqlite::params;

use super::{BATCH_SIZE, DocTranslationCacheEntry as Entry, DocTranslationCacheStats, Store};
use crate::actor_ledger::{Connection, CoreTables, CoreTx, Ledger, WriteClass};

/// Whether this release moves the cache. A release without it still uses a
/// cache that has moved.
const MOVES: bool = false;

pub(super) struct TranslationTables;

impl CoreTables for TranslationTables {
    const NAME: &'static str = "translations";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_translations_entries(
            cache_key TEXT PRIMARY KEY,
            route_hash TEXT NOT NULL,
            target_lang TEXT NOT NULL,
            provider_model TEXT NOT NULL,
            prompt_ver TEXT NOT NULL,
            translated_md TEXT NOT NULL,
            byte_len INTEGER NOT NULL,
            created_at_ms INTEGER NOT NULL,
            last_accessed_ms INTEGER NOT NULL
        ) STRICT;
        -- Answers the caps without reading a text.
        CREATE INDEX core_translations_recent
            ON core_translations_entries(last_accessed_ms, cache_key, byte_len);
        -- Present once this ledger, and not the main Store, has the cache.
        CREATE TABLE core_translations_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            entries INTEGER NOT NULL,
            at_ms INTEGER NOT NULL
        ) STRICT;
    "];
}

type Tx<'a> = CoreTx<'a, TranslationTables>;

async fn read<T: Send + 'static>(
    ledger: &Ledger,
    read: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
) -> Result<T> {
    let ledger = ledger.clone();
    tokio::task::spawn_blocking(move || ledger.read(read)).await?
}

fn entries(db: &Connection, keys: &[String]) -> Result<Vec<Entry>> {
    let mut query = db.prepare_cached(
        "SELECT cache_key,route_hash,target_lang,provider_model,prompt_ver,translated_md,
            byte_len,created_at_ms,last_accessed_ms
         FROM core_translations_entries WHERE cache_key IN (SELECT value FROM json_each(?))",
    )?;
    let rows = query.query_map([serde_json::to_string(keys)?], |row| {
        Ok(Entry {
            cache_key: row.get(0)?,
            route_hash: row.get(1)?,
            target_lang: row.get(2)?,
            provider_model: row.get(3)?,
            prompt_ver: row.get(4)?,
            translated_md: row.get(5)?,
            byte_len: row.get(6)?,
            created_at_ms: row.get(7)?,
            last_accessed_ms: row.get(8)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The first entry of a key stays.
fn insert(tx: &Tx<'_>, entries: &[Entry]) -> Result<()> {
    let mut query = tx.prepare_cached(
        "INSERT INTO core_translations_entries VALUES(?,?,?,?,?,?,?,?,?)
         ON CONFLICT(cache_key) DO NOTHING",
    )?;
    for entry in entries {
        query.execute(params![
            entry.cache_key,
            entry.route_hash,
            entry.target_lang,
            entry.provider_model,
            entry.prompt_ver,
            entry.translated_md,
            entry.byte_len,
            entry.created_at_ms,
            entry.last_accessed_ms
        ])?;
    }
    Ok(())
}

fn count(db: &Connection) -> Result<DocTranslationCacheStats> {
    Ok(db.query_row(
        "SELECT count(*),coalesce(sum(byte_len),0) FROM core_translations_entries",
        [],
        |row| {
            Ok(DocTranslationCacheStats {
                total_rows: row.get(0)?,
                total_bytes: row.get(1)?,
            })
        },
    )?)
}

fn moved(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_translations_moved)",
        [],
        |row| row.get(0),
    )?)
}

pub(super) async fn get(ledger: &Ledger, keys: &[String]) -> Result<Vec<Entry>> {
    let keys = keys.to_vec();
    read(ledger, move |db| entries(db, &keys)).await
}

pub(super) async fn put(ledger: &Ledger, new: &[Entry]) -> Result<()> {
    if new.is_empty() {
        return Ok(());
    }
    // A model was paid for these, so a backup must not refuse them.
    let bytes = new.iter().map(|entry| entry.translated_md.len()).sum();
    let new = new.to_vec();
    ledger
        .core::<TranslationTables, _>(WriteClass::Stream { bytes }, move |tx| insert(tx, &new))
        .await
}

pub(super) async fn touch(
    ledger: &Ledger,
    keys: &[String],
    now_ms: i64,
    older_than_ms: i64,
) -> Result<()> {
    const OLD: &str = "last_accessed_ms<? AND cache_key IN (SELECT value FROM json_each(?))";
    let keys = serde_json::to_string(keys)?;
    let asked = keys.clone();
    // Most hits are recent, and then nothing has to be written.
    let old: bool = read(ledger, move |db| {
        let query = format!("SELECT EXISTS(SELECT 1 FROM core_translations_entries WHERE {OLD})");
        Ok(db.query_row(&query, params![older_than_ms, asked], |row| row.get(0))?)
    })
    .await?;
    if !old {
        return Ok(());
    }
    let class = WriteClass::Background { bytes: keys.len() };
    ledger
        .core::<TranslationTables, _>(class, move |tx| {
            tx.execute(
                &format!("UPDATE core_translations_entries SET last_accessed_ms=? WHERE {OLD}"),
                params![now_ms, older_than_ms, keys],
            )?;
            Ok(())
        })
        .await
}

pub(super) async fn trim(ledger: &Ledger, max_bytes: i64, max_rows: i64) -> Result<u64> {
    let now = stats(ledger).await?;
    if now.total_bytes <= max_bytes && now.total_rows <= max_rows {
        return Ok(0);
    }
    ledger
        .core::<TranslationTables, _>(WriteClass::Background { bytes: 4096 }, move |tx| {
            // The same rule as in the main Store.
            let removed = tx.execute(
                "DELETE FROM core_translations_entries WHERE cache_key IN (
                    SELECT cache_key FROM (
                        SELECT cache_key,
                            row_number() OVER recent AS retained_rows,
                            sum(byte_len) OVER recent AS retained_bytes
                        FROM core_translations_entries
                        WINDOW recent AS (ORDER BY last_accessed_ms DESC,cache_key DESC
                            ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW)
                    ) WHERE retained_bytes>? OR retained_rows>?)",
                [max_bytes, max_rows],
            )?;
            Ok(u64::try_from(removed)?)
        })
        .await
}

pub(super) async fn clear(ledger: &Ledger, route_hash: Option<&str>) -> Result<u64> {
    let route = route_hash.map(str::to_owned);
    ledger
        .core::<TranslationTables, _>(WriteClass::Command, move |tx| {
            let removed = tx.execute(
                "DELETE FROM core_translations_entries WHERE route_hash=coalesce(?,route_hash)",
                [route],
            )?;
            Ok(u64::try_from(removed)?)
        })
        .await
}

pub(super) async fn stats(ledger: &Ledger) -> Result<DocTranslationCacheStats> {
    read(ledger, count).await
}

impl Store {
    /// Use the cache in the ledger if it is there, and move it there if this
    /// release does that. Call it before anything translates. After a failure
    /// the cache stays in the main Store.
    ///
    /// # Errors
    /// When either place cannot be read, or the ledger cannot be written.
    pub async fn connect_doc_translations(&self, ledger: &Ledger) -> Result<()> {
        self.connect_doc_translations_as(ledger, MOVES).await
    }

    async fn connect_doc_translations_as(&self, ledger: &Ledger, moves: bool) -> Result<()> {
        let tables = ledger.clone();
        tokio::task::spawn_blocking(move || tables.install_core::<TranslationTables>()).await??;
        if !read(ledger, moved).await? {
            if !moves {
                return Ok(());
            }
            self.move_doc_translations(ledger).await?;
        }
        ensure!(
            self.translations.set(ledger.clone()).is_ok(),
            "the translation cache is already connected"
        );
        Ok(())
    }

    /// Copy in batches; the last commit decides. An interrupted copy starts
    /// again from nothing.
    async fn move_doc_translations(&self, ledger: &Ledger) -> Result<()> {
        clear(ledger, None).await?;
        let mut copied = DocTranslationCacheStats {
            total_rows: 0,
            total_bytes: 0,
        };
        let mut after = String::new();
        loop {
            let batch = self.doc_translations_after(&after).await?;
            let Some(last) = batch.last() else { break };
            after.clone_from(&last.cache_key);
            copied.total_rows += i64::try_from(batch.len())?;
            copied.total_bytes += batch
                .iter()
                .map(|entry| i64::from(entry.byte_len))
                .sum::<i64>();
            ledger
                .core::<TranslationTables, _>(WriteClass::Control, move |tx| {
                    insert(tx, &batch)?;
                    let keys: Vec<_> = batch.iter().map(|entry| entry.cache_key.clone()).collect();
                    let (mut read, mut stored) = (batch, entries(tx, &keys)?);
                    read.sort_by(|a, b| a.cache_key.cmp(&b.cache_key));
                    stored.sort_by(|a, b| a.cache_key.cmp(&b.cache_key));
                    ensure!(read == stored, "the ledger has other translations");
                    Ok(())
                })
                .await?;
        }
        let now = chrono::Utc::now().timestamp_millis();
        ledger
            .core::<TranslationTables, _>(WriteClass::Control, move |tx| {
                ensure!(count(tx)? == copied, "the ledger misses translations");
                tx.execute(
                    "INSERT INTO core_translations_moved VALUES(1,?,?)",
                    [copied.total_rows, now],
                )?;
                Ok(())
            })
            .await
    }

    async fn doc_translations_after(&self, key: &str) -> Result<Vec<Entry>> {
        let limit = i64::try_from(BATCH_SIZE)?;
        super::dispatch!(self, doc_translations_after(key, limit))
    }
}

#[cfg(test)]
impl Store {
    pub(in crate::store) async fn drill_translations(
        &self,
        ledger: &Ledger,
        forward: bool,
    ) -> Result<()> {
        self.connect_doc_translations_as(ledger, forward).await
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_stats, contract, entry, read_entries};
    use super::*;
    use crate::actor_ledger::{HomeWriter, RecoveryEvidence, Startup};
    use std::path::Path;

    fn open(home: &Path) -> Ledger {
        let evidence = RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        std::fs::create_dir_all(home).unwrap();
        Ledger::start(HomeWriter::open(home, 10, 1 << 20, Startup::Live, evidence).unwrap())
    }

    async fn main_store(dir: &Path) -> Store {
        let url = format!("sqlite://{}?mode=rwc", dir.join("main.sqlite3").display());
        let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
        store.migrate().await.unwrap();
        store
    }

    #[tokio::test]
    async fn the_ledger_answers_like_the_main_store() {
        let dir = tempfile::tempdir().unwrap();
        let store = main_store(dir.path()).await;
        let ledger = open(&dir.path().join("home"));
        store
            .connect_doc_translations_as(&ledger, true)
            .await
            .unwrap();
        contract(&store).await;
    }

    #[tokio::test]
    async fn the_move_keeps_every_translation_and_happens_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = main_store(dir.path()).await;
        let ledger = open(&dir.path().join("home"));
        let old: Vec<_> = (0..=2 * BATCH_SIZE)
            .map(|i| entry(&format!("key-{i:03}"), "route", "译文", 1))
            .collect();
        let keys: Vec<_> = old.iter().map(|entry| entry.cache_key.clone()).collect();
        store.put_doc_translations(&old).await.unwrap();

        // This release only looks.
        store.connect_doc_translations(&ledger).await.unwrap();
        assert!(!ledger.read(moved).unwrap());
        assert!(store.translations.get().is_none());

        // An earlier try stopped half way, and its rows are out of date.
        ledger
            .core::<TranslationTables, _>(WriteClass::Control, |tx| {
                insert(tx, &[entry("key-000", "route", "stale", 9)])?;
                insert(tx, &[entry("gone", "route", "cleared since", 9)])
            })
            .await
            .unwrap();
        store
            .connect_doc_translations_as(&ledger, true)
            .await
            .unwrap();
        assert_eq!(read_entries(&store, &keys).await, old);
        let bytes = i64::try_from(6 * old.len()).unwrap();
        assert_stats(&store, i64::try_from(old.len()).unwrap(), bytes).await;

        // Later starts, also of a release that moves nothing, find it there.
        store
            .put_doc_translations(&[entry("new", "route", "新", 2)])
            .await
            .unwrap();
        for moves in [false, true] {
            let next = main_store(dir.path()).await;
            next.connect_doc_translations_as(&ledger, moves)
                .await
                .unwrap();
            assert_eq!(read_entries(&next, &["new".into()]).await.len(), 1);
        }

        // Without the Home the old rows still answer, until a user clears them.
        let without = main_store(dir.path()).await;
        assert_eq!(read_entries(&without, &keys).await, old);
        let removed = store.clear_doc_translation_cache(None).await.unwrap();
        assert_eq!(removed, u64::try_from(old.len() + 1).unwrap());
        assert_stats(&store, 0, 0).await;
        assert_stats(&without, 0, 0).await;
    }
}
