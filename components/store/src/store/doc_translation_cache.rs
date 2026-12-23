//! Persistent, route-scoped cache of verified document translations.

use crate::store::observed_sql as sql;
use anyhow::{Context as _, Result, ensure};
use sqlx::QueryBuilder;

use super::{PostgresStorage, SqliteStorage, Store};

mod ledger;

/// The ledger that has the cache. Unset while the main Store has it.
pub(super) type Place = std::sync::OnceLock<crate::actor_ledger::Ledger>;

pub const DEFAULT_TOUCH_MIN_AGE_MS: i64 = 24 * 60 * 60 * 1_000;
pub const DEFAULT_MAX_BYTES: i64 = 256 * 1024 * 1024;
pub const DEFAULT_MAX_ROWS: i64 = 500_000;

/// One already-verified block. The caller derives the cache key from the
/// source block, target language, prompt version and translation route.
#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct DocTranslationCacheEntry {
    pub cache_key: String,
    pub route_hash: String,
    pub target_lang: String,
    pub provider_model: String,
    pub prompt_ver: String,
    pub translated_md: String,
    pub byte_len: i32,
    pub created_at_ms: i64,
    pub last_accessed_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, sqlx::FromRow)]
pub struct DocTranslationCacheStats {
    pub total_rows: i64,
    pub total_bytes: i64,
}

// At most 900 parameters per INSERT, also below SQLite's historical limit.
const BATCH_SIZE: usize = 100;

fn unique_keys(cache_keys: &[String]) -> Vec<&str> {
    let mut keys: Vec<_> = cache_keys.iter().map(String::as_str).collect();
    keys.sort_unstable();
    keys.dedup();
    keys
}

macro_rules! dispatch {
    ($store:expr, $method:ident($($arg:expr),*)) => {
        match &$store.backend {
            crate::store::StorageBackend::Postgres(db) => db.$method($($arg),*).await,
            crate::store::StorageBackend::Sqlite(db) => db.$method($($arg),*).await,
        }
    };
}

use dispatch;

impl Store {
    /// Return the hits (one per unique key, missing keys omitted).
    pub async fn get_doc_translations(
        &self,
        cache_keys: &[String],
    ) -> Result<Vec<DocTranslationCacheEntry>> {
        if let Some(home) = self.translations.get() {
            return ledger::get(home, cache_keys).await;
        }
        dispatch!(self, get_doc_translations(&unique_keys(cache_keys)))
    }

    /// Publish verified translations without replacing an existing entry.
    /// Callers should trim the cache after publishing a batch.
    pub async fn put_doc_translations(&self, entries: &[DocTranslationCacheEntry]) -> Result<()> {
        ensure!(
            entries.iter().all(|entry| entry.byte_len >= 0),
            "translation cache byte lengths must be nonnegative"
        );
        if let Some(home) = self.translations.get() {
            return ledger::put(home, entries).await;
        }
        // Overlapping writers acquire keys in the same order; a stable sort
        // also preserves the first writer within a batch of duplicate keys.
        let mut ordered: Vec<_> = entries.iter().collect();
        ordered.sort_by(|a, b| a.cache_key.cmp(&b.cache_key));
        dispatch!(self, put_doc_translations(&ordered))
    }

    /// Refresh only sufficiently old hits. Use `DEFAULT_TOUCH_MIN_AGE_MS`
    /// for the normal 24-hour debounce.
    pub async fn touch_doc_translations_debounced(
        &self,
        cache_keys: &[String],
        now_ms: i64,
        min_age_ms: i64,
    ) -> Result<()> {
        ensure!(min_age_ms >= 0, "translation touch age must be nonnegative");
        let older_than_ms = now_ms.saturating_sub(min_age_ms);
        if let Some(home) = self.translations.get() {
            return ledger::touch(home, cache_keys, now_ms, older_than_ms).await;
        }
        dispatch!(
            self,
            touch_doc_translations(&unique_keys(cache_keys), now_ms, older_than_ms)
        )
    }

    /// Evict the least recently accessed rows until both caps are met.
    pub async fn trim_doc_translation_cache_lru(
        &self,
        max_bytes: i64,
        max_rows: i64,
    ) -> Result<u64> {
        ensure!(
            max_bytes >= 0 && max_rows >= 0,
            "translation cache caps must be nonnegative"
        );
        if let Some(home) = self.translations.get() {
            return ledger::trim(home, max_bytes, max_rows).await;
        }
        dispatch!(self, trim_doc_translation_cache_lru(max_bytes, max_rows))
    }

    /// Clear one translation route, or the entire cache when no route is given.
    pub async fn clear_doc_translation_cache(&self, route_hash: Option<&str>) -> Result<u64> {
        // Also the rows that a move left behind: a start without the Home would
        // use them again.
        let removed = dispatch!(self, clear_doc_translation_cache(route_hash))?;
        match self.translations.get() {
            Some(home) => ledger::clear(home, route_hash).await,
            None => Ok(removed),
        }
    }

    pub async fn doc_translation_cache_stats(&self) -> Result<DocTranslationCacheStats> {
        if let Some(home) = self.translations.get() {
            return ledger::stats(home).await;
        }
        dispatch!(self, doc_translation_cache_stats())
    }
}

// Keep the queries and their bounds identical on the two backends. QueryBuilder
// generates the appropriate parameter syntax; both support the window functions
// and conflict handling used here.
macro_rules! implementation {
    ($backend:ty, $db:ty) => {
        impl $backend {
            async fn get_doc_translations(
                &self,
                cache_keys: &[&str],
            ) -> Result<Vec<DocTranslationCacheEntry>> {
                let mut entries = Vec::new();
                for chunk in cache_keys.chunks(BATCH_SIZE) {
                    let mut query = QueryBuilder::<$db>::new(
                        "SELECT cache_key, route_hash, target_lang, provider_model, prompt_ver, \
                         translated_md, byte_len, created_at_ms, last_accessed_ms \
                         FROM doc_translation_cache WHERE cache_key IN (",
                    );
                    let mut keys = query.separated(", ");
                    for key in chunk {
                        keys.push_bind(*key);
                    }
                    keys.push_unseparated(")");
                    entries.extend(
                        sql::wrap(query.build_query_as::<DocTranslationCacheEntry>())
                            .fetch_all(&self.pool)
                            .await
                            .context("read document translations")?,
                    );
                }
                Ok(entries)
            }

            /// The next entries by key, to copy them all.
            async fn doc_translations_after(
                &self,
                key: &str,
                limit: i64,
            ) -> Result<Vec<DocTranslationCacheEntry>> {
                sql::query_as(
                    "SELECT cache_key, route_hash, target_lang, provider_model, prompt_ver, \
                     translated_md, byte_len, created_at_ms, last_accessed_ms \
                     FROM doc_translation_cache WHERE cache_key > $1 ORDER BY cache_key LIMIT $2",
                )
                .bind(key)
                .bind(limit)
                .fetch_all(&self.pool)
                .await
                .context("copy document translations")
            }

            async fn put_doc_translations(
                &self,
                entries: &[&DocTranslationCacheEntry],
            ) -> Result<()> {
                if entries.is_empty() {
                    return Ok(());
                }
                let mut tx = sql::begin(&self.pool).await?;
                for chunk in entries.chunks(BATCH_SIZE) {
                    let mut query = QueryBuilder::<$db>::new(
                        "INSERT INTO doc_translation_cache \
                         (cache_key, route_hash, target_lang, provider_model, prompt_ver, \
                          translated_md, byte_len, created_at_ms, last_accessed_ms) ",
                    );
                    query.push_values(chunk, |mut row, entry| {
                        row.push_bind(&entry.cache_key)
                            .push_bind(&entry.route_hash)
                            .push_bind(&entry.target_lang)
                            .push_bind(&entry.provider_model)
                            .push_bind(&entry.prompt_ver)
                            .push_bind(&entry.translated_md)
                            .push_bind(entry.byte_len)
                            .push_bind(entry.created_at_ms)
                            .push_bind(entry.last_accessed_ms);
                    });
                    query.push(" ON CONFLICT (cache_key) DO NOTHING");
                    sql::wrap(query.build())
                        .execute(&mut *tx)
                        .await
                        .context("insert document translations")?;
                }
                sql::commit(tx)
                    .await
                    .context("commit document translations")
            }

            async fn touch_doc_translations(
                &self,
                cache_keys: &[&str],
                now_ms: i64,
                older_than_ms: i64,
            ) -> Result<()> {
                if cache_keys.is_empty() {
                    return Ok(());
                }
                let mut tx = sql::begin(&self.pool).await?;
                for chunk in cache_keys.chunks(BATCH_SIZE) {
                    let mut query = QueryBuilder::<$db>::new(
                        "UPDATE doc_translation_cache SET last_accessed_ms = ",
                    );
                    query
                        .push_bind(now_ms)
                        .push(" WHERE last_accessed_ms < ")
                        .push_bind(older_than_ms)
                        .push(" AND cache_key IN (");
                    let mut keys = query.separated(", ");
                    for key in chunk {
                        keys.push_bind(*key);
                    }
                    keys.push_unseparated(")");
                    sql::wrap(query.build())
                        .execute(&mut *tx)
                        .await
                        .context("touch document translations")?;
                }
                sql::commit(tx)
                    .await
                    .context("commit document translation touch")
            }

            async fn trim_doc_translation_cache_lru(
                &self,
                max_bytes: i64,
                max_rows: i64,
            ) -> Result<u64> {
                // Removing the oldest rows until both caps are met keeps the
                // longest newest-first prefix that fits them; the key breaks
                // timestamp ties. Measuring takes no write lock, and each
                // delete is a short transaction of its own, so a trim of a
                // full cache never holds up other writers.
                let stats = self.doc_translation_cache_stats().await?;
                let mut excess_rows = stats.total_rows.saturating_sub(max_rows);
                let mut excess_bytes = stats.total_bytes.saturating_sub(max_bytes);
                let mut deleted = 0;
                while excess_rows > 0 || excess_bytes > 0 {
                    let oldest: Vec<(String, i64, i32)> = sql::query_as(
                        "SELECT cache_key, last_accessed_ms, byte_len \
                         FROM doc_translation_cache \
                         ORDER BY last_accessed_ms, cache_key LIMIT $1",
                    )
                    .bind(i64::try_from(BATCH_SIZE)?)
                    .fetch_all(&self.pool)
                    .await
                    .context("read the oldest document translations")?;
                    let mut victims = Vec::new();
                    let mut newest_ms = 0;
                    for (key, accessed_ms, byte_len) in oldest {
                        if excess_rows <= 0 && excess_bytes <= 0 {
                            break;
                        }
                        excess_rows -= 1;
                        excess_bytes -= i64::from(byte_len);
                        newest_ms = accessed_ms;
                        victims.push(key);
                    }
                    if victims.is_empty() {
                        break;
                    }
                    // A row used since then is no longer one of the oldest.
                    let mut query = QueryBuilder::<$db>::new(
                        "DELETE FROM doc_translation_cache WHERE last_accessed_ms <= ",
                    );
                    query.push_bind(newest_ms).push(" AND cache_key IN (");
                    let mut keys = query.separated(", ");
                    for key in &victims {
                        keys.push_bind(key.as_str());
                    }
                    keys.push_unseparated(")");
                    let result = sql::wrap(query.build())
                        .execute(&self.pool)
                        .await
                        .context("trim document translation cache")?;
                    // Another trim is at work: the next one sees what is left.
                    if result.rows_affected() == 0 {
                        break;
                    }
                    deleted += result.rows_affected();
                }
                Ok(deleted)
            }

            async fn clear_doc_translation_cache(&self, route_hash: Option<&str>) -> Result<u64> {
                let result = match route_hash {
                    Some(hash) => {
                        sql::query("DELETE FROM doc_translation_cache WHERE route_hash = $1")
                            .bind(hash)
                            .execute(&self.pool)
                            .await
                    }
                    None => {
                        sql::query("DELETE FROM doc_translation_cache")
                            .execute(&self.pool)
                            .await
                    }
                }
                .context("clear document translation cache")?;
                Ok(result.rows_affected())
            }

            async fn doc_translation_cache_stats(&self) -> Result<DocTranslationCacheStats> {
                sql::query_as(
                    "SELECT COUNT(*) AS total_rows, COALESCE(SUM(byte_len), 0) AS total_bytes \
                     FROM doc_translation_cache",
                )
                .fetch_one(&self.pool)
                .await
                .context("read document translation cache stats")
            }
        }
    };
}

implementation!(PostgresStorage, sqlx::Postgres);
implementation!(SqliteStorage, sqlx::Sqlite);

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn entry(
        key: &str,
        route: &str,
        translated_md: &str,
        at_ms: i64,
    ) -> DocTranslationCacheEntry {
        DocTranslationCacheEntry {
            cache_key: key.to_owned(),
            route_hash: route.to_owned(),
            target_lang: "zh".to_owned(),
            provider_model: "codex/gpt-6-luna:low".to_owned(),
            prompt_ver: "v1".to_owned(),
            translated_md: translated_md.to_owned(),
            byte_len: translated_md.len().try_into().unwrap(),
            created_at_ms: at_ms,
            last_accessed_ms: at_ms,
        }
    }

    pub(super) async fn assert_stats(store: &Store, rows: i64, bytes: i64) {
        assert_eq!(
            store.doc_translation_cache_stats().await.unwrap(),
            DocTranslationCacheStats {
                total_rows: rows,
                total_bytes: bytes,
            }
        );
    }

    pub(super) async fn read_entries(
        store: &Store,
        keys: &[String],
    ) -> Vec<DocTranslationCacheEntry> {
        let mut entries = store.get_doc_translations(keys).await.unwrap();
        entries.sort_by(|a, b| a.cache_key.cmp(&b.cache_key));
        entries
    }

    async fn write_touch_and_trim(store: &Store) {
        let now = 1_797_000_000_000;
        let cutoff = now - DEFAULT_TOUCH_MIN_AGE_MS;
        let mut old = entry("old", "route-a", "旧", cutoff - 1);
        let boundary = entry("boundary", "route-a", "1234", cutoff);
        let fresh = entry("fresh", "route-b", "abcde", now - 2);
        let replacement = entry("old", "route-b", "incorrect replacement", now);
        assert_stats(store, 0, 0).await;
        assert!(store.get_doc_translations(&[]).await.unwrap().is_empty());
        store.put_doc_translations(&[]).await.unwrap();
        store
            .touch_doc_translations_debounced(&[], now, 0)
            .await
            .unwrap();
        store
            .put_doc_translations(&[
                old.clone(),
                boundary.clone(),
                fresh.clone(),
                replacement.clone(),
            ])
            .await
            .unwrap();
        // The first insert wins within a batch and across retries.
        store.put_doc_translations(&[replacement]).await.unwrap();
        let keys = ["old", "fresh", "boundary", "missing", "old"].map(str::to_owned);
        assert_eq!(
            read_entries(store, &keys).await,
            vec![boundary.clone(), fresh.clone(), old.clone()]
        );
        assert_stats(store, 3, 12).await;

        store
            .touch_doc_translations_debounced(&keys, now, DEFAULT_TOUCH_MIN_AGE_MS)
            .await
            .unwrap();
        old.last_accessed_ms = now;
        // The exact cutoff is not old enough; a recent touch is not rewritten.
        store
            .touch_doc_translations_debounced(&["old".into()], now + 1, DEFAULT_TOUCH_MIN_AGE_MS)
            .await
            .unwrap();
        assert_eq!(
            read_entries(store, &keys).await,
            vec![boundary.clone(), fresh.clone(), old.clone()]
        );

        assert_eq!(
            store.trim_doc_translation_cache_lru(12, 3).await.unwrap(),
            0
        );
        assert_eq!(
            store.trim_doc_translation_cache_lru(20, 2).await.unwrap(),
            1
        );
        assert_eq!(read_entries(store, &keys).await, vec![fresh, old.clone()]);
        assert_stats(store, 2, 8).await;
        assert_eq!(
            store.trim_doc_translation_cache_lru(3, 10).await.unwrap(),
            1
        );
        assert_eq!(read_entries(store, &keys).await, vec![old]);
        assert_stats(store, 1, 3).await;

        assert_eq!(
            store
                .clear_doc_translation_cache(Some("missing"))
                .await
                .unwrap(),
            0
        );
        store
            .put_doc_translations(&[boundary, entry("other", "route-b", "new", now)])
            .await
            .unwrap();
        assert_eq!(
            store
                .clear_doc_translation_cache(Some("route-a"))
                .await
                .unwrap(),
            2
        );
        assert_stats(store, 1, 3).await;
        assert_eq!(store.clear_doc_translation_cache(None).await.unwrap(), 1);
        assert_stats(store, 0, 0).await;
    }

    async fn batches_and_lru_ties(store: &Store) {
        let entries: Vec<_> = (0..=2 * BATCH_SIZE)
            .map(|i| entry(&format!("key-{i:03}"), "route", "z", 1))
            .collect();
        let rows = i64::try_from(entries.len()).unwrap();
        store.put_doc_translations(&entries).await.unwrap();
        let mut keys: Vec<_> = entries
            .iter()
            .map(|entry| entry.cache_key.clone())
            .collect();
        keys.push(keys[0].clone());
        keys.push("missing".into());
        assert_stats(store, rows, rows).await;
        assert_eq!(read_entries(store, &keys).await, entries);
        store
            .touch_doc_translations_debounced(&keys, 3, 1)
            .await
            .unwrap();
        assert!(
            read_entries(store, &keys)
                .await
                .iter()
                .all(|entry| entry.last_accessed_ms == 3)
        );
        // Every timestamp ties. Both backends retain the same newest prefix,
        // respecting the byte cap even though the row cap permits more.
        assert_eq!(
            store.trim_doc_translation_cache_lru(2, 3).await.unwrap(),
            u64::try_from(rows - 2).unwrap()
        );
        let retained = read_entries(store, &keys).await;
        assert_eq!(retained[0].cache_key, entries[entries.len() - 2].cache_key);
        assert_eq!(retained[1].cache_key, entries[entries.len() - 1].cache_key);
        assert_stats(store, 2, 2).await;
        assert_eq!(store.trim_doc_translation_cache_lru(1, 0).await.unwrap(), 2);
        assert_stats(store, 0, 0).await;
    }

    pub(super) async fn contract(store: &Store) {
        write_touch_and_trim(store).await;
        batches_and_lru_ties(store).await;
    }

    async fn cache_contract(url: &str) {
        let root = tempfile::tempdir().unwrap();
        let store = Store::connect(url, root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        contract(&store).await;
    }

    #[tokio::test]
    async fn sqlite_doc_translation_cache_contract() {
        cache_contract("sqlite::memory:").await;
    }

    /// Trims run every few batches, so one with nothing to evict must not
    /// queue behind, or hold up, the Controller's other writers.
    #[tokio::test]
    async fn a_trim_within_the_caps_and_a_lookup_take_no_write_lock() {
        let root = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}", root.path().join("cache.sqlite3").display());
        let store = Store::connect(&url, root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        store
            .put_doc_translations(&[entry("a", "route", "译", 1), entry("b", "route", "文", 2)])
            .await
            .unwrap();
        let crate::store::StorageBackend::Sqlite(db) = &store.backend else {
            panic!("a SQLite store expected");
        };
        // Opening a connection may itself wait for the writer.
        let mut warmed = Vec::new();
        for _ in 0..db.pool.options().get_max_connections() {
            warmed.push(sql::acquire(&db.pool).await.unwrap());
        }
        drop(warmed);
        let writer = sql::begin_with(&db.pool, "BEGIN IMMEDIATE").await.unwrap();
        let unlocked = async {
            assert_eq!(store.trim_doc_translation_cache_lru(6, 2).await.unwrap(), 0);
            read_entries(&store, &["a".into(), "b".into()]).await.len()
        };
        let found = tokio::time::timeout(std::time::Duration::from_secs(5), unlocked)
            .await
            .expect("neither waits for the writer");
        assert_eq!(found, 2);
        drop(writer);
        assert_eq!(store.trim_doc_translation_cache_lru(6, 1).await.unwrap(), 1);
        assert_eq!(read_entries(&store, &["b".into()]).await.len(), 1);
    }

    #[tokio::test]
    #[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
    async fn postgres_doc_translation_cache_contract() {
        let url = std::env::var("COWBOY_TEST_POSTGRES_URL")
            .expect("COWBOY_TEST_POSTGRES_URL must name an isolated empty database");
        cache_contract(&url).await;
    }
}
