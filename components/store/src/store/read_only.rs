//! A read-only [`Store`] for preflight checks that run beside the serving
//! Controller: no database, schema or row is created, migrated or written.
//! A `SQLite` reader still shares the live WAL index (`-shm`) as any reader
//! does, and holds a read lock that can delay a checkpoint while it reads.

use crate::store::observed_sql as sql;
use std::str::FromStr as _;
use std::time::Duration;

use anyhow::{Context as _, Result};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use super::{SqliteStorage, StorageBackend, Store};

impl Store {
    /// Serving persistence isolation applies only to the writable file Store.
    pub fn has_writable_sqlite_file(&self) -> bool {
        self.sqlite().reservations.is_some()
    }

    /// The main database. Whatever builds a Store refuses any other kind.
    pub(in crate::store) fn sqlite(&self) -> &SqliteStorage {
        match &self.backend {
            StorageBackend::Sqlite(db) => db,
            StorageBackend::Postgres(_) => unreachable!("a Store is built on SQLite only"),
        }
    }
}

impl Store {
    /// Open the existing database for a command that can run beside the serving Controller.
    /// Only a start of the Controller migrates and settles what an earlier one left open:
    /// here that would take away the work of the one that runs now.
    ///
    /// # Errors
    /// When there is no database, or its schema is older than this release.
    pub async fn connect_beside_server(
        url: &str,
        artifact_dir: std::path::PathBuf,
    ) -> Result<Self> {
        let seen = Self::connect_read_only(url, artifact_dir.clone()).await?;
        let applied = sql::query_scalar::<_, i64>("SELECT version FROM _sqlx_migrations")
            .fetch_all(&seen.sqlite().pool)
            .await;
        seen.sqlite().pool.close().await;
        let applied = applied.context("the database has no schema of Matrix yet")?;
        let missing = super::sqlite::SQLITE_MIGRATIONS
            .iter()
            .any(|migration| !applied.contains(&migration.version));
        anyhow::ensure!(
            !missing,
            "the database is older than this release of Matrix, and only its server updates it: \
             start the server of this release first, or use the command of the one that runs. \
             Nothing was changed"
        );
        Self::connect(url, artifact_dir).await
    }

    /// Open an existing database read-only. `SQLite` opens the file with
    /// `SQLITE_OPEN_READONLY` (a missing file is an error, never created).
    /// No migration runs, so queries see the schema the serving Controller left.
    pub async fn connect_read_only(url: &str, artifact_dir: std::path::PathBuf) -> Result<Self> {
        let artifacts = crate::artifacts::ArtifactStore::unopened(artifact_dir);
        anyhow::ensure!(
            url.starts_with("sqlite:"),
            "unsupported database URL scheme"
        );
        let options = SqliteConnectOptions::from_str(url)
            .with_context(|| format!("parsing SQLite URL {url}"))?
            .read_only(true)
            .create_if_missing(false)
            .busy_timeout(Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(5))
            .connect_with(options)
            .await
            .with_context(|| format!("connecting to SQLite {url} read-only"))?;
        let backend = StorageBackend::Sqlite(SqliteStorage {
            runtime_policy: crate::store::automations::RuntimePolicy::default(),
            _observe_lifeline: None,
            reservations: None,
            pool,
            artifacts,
            #[cfg(any(test, feature = "test-support"))]
            seeded: false,
            database_path: None,
            auth: std::sync::Arc::default(),
        });
        Ok(Self {
            backend,
            passkey_storage: std::sync::Arc::default(),
            cardea_v4_subject: None,
            project_environment_floor: std::sync::Arc::default(),
            origins: std::sync::Arc::default(),
            reset_timers: std::sync::Arc::default(),
            ledger_images: std::sync::Arc::default(),
            library: std::sync::Arc::default(),
            transcripts: std::sync::Arc::default(),
            translations: std::sync::Arc::default(),
            acknowledgements: std::sync::Arc::default(),
            incidents: std::sync::Arc::default(),
            moved: std::sync::Arc::default(),
            #[cfg(any(test, feature = "test-support"))]
            advance_policy: std::sync::Arc::default(),
            portolan: std::sync::Arc::default(),
            agent_use: std::sync::Arc::default(),
            observed_storage_metrics: std::sync::Arc::default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn read_only_sqlite_store_never_creates_or_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cowboy.sqlite3");
        let url = format!("sqlite://{}", path.display());
        assert!(
            Store::connect_read_only(&url, dir.path().join("artifacts"))
                .await
                .is_err(),
            "a missing database must not be created"
        );
        assert!(!path.exists());
        let writer = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        writer.migrate().await.unwrap();
        let reader = Store::connect_read_only(&url, dir.path().join("unused-artifacts"))
            .await
            .unwrap();
        assert!(
            reader
                .live_retired_default_sessions()
                .await
                .unwrap()
                .is_empty()
        );
        let db = reader.sqlite();
        assert!(
            sql::query("DELETE FROM sessions")
                .execute(&db.pool)
                .await
                .is_err(),
            "the read-only store must refuse writes"
        );
        assert!(!dir.path().join("unused-artifacts").exists());
    }
}
