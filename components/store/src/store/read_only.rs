//! A read-only [`Store`] for preflight checks that run beside the serving
//! Controller: no database, schema or row is created, migrated or written.
//! A `SQLite` reader still shares the live WAL index (`-shm`) as any reader
//! does, and holds a read lock that can delay a checkpoint while it reads.

use crate::store::observed_sql as sql;
use std::str::FromStr as _;
use std::time::Duration;

use anyhow::{Context as _, Result};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions, SqliteSynchronous};

use super::sqlite::{SQLITE_MIGRATIONS, durability};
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
    /// here that would take away the work of the one that runs now. No file is created, and
    /// the evals and the other parts of a serving Store stay closed.
    ///
    /// Each schema step of this release has to be there, complete and unchanged, as a start
    /// demands. A newer release can have added steps: they are additive, so this one can
    /// still write. The check and the write need no common transaction: steps are only added,
    /// so what is checked here stays true afterwards.
    ///
    /// # Errors
    /// When there is no database, or its schema is not the one of this release or a newer one.
    pub async fn connect_beside_server(
        url: &str,
        artifact_dir: std::path::PathBuf,
    ) -> Result<Self> {
        let options = SqliteConnectOptions::from_str(url)
            .with_context(|| format!("parsing SQLite URL {url}"))?
            .create_if_missing(false)
            .foreign_keys(true)
            .synchronous(SqliteSynchronous::Full)
            .busy_timeout(Duration::from_secs(15));
        let store = Self::of_one_connection(options, artifact_dir).await;
        let store = store.with_context(|| format!("opening the existing database {url}"))?;
        let mut db = sql::acquire(&store.sqlite().pool).await?;
        durability::verify(&mut db).await?;
        check_schema(&mut db).await.context("nothing was changed")?;
        drop(db);
        Ok(store)
    }

    /// Open an existing database read-only. `SQLite` opens the file with
    /// `SQLITE_OPEN_READONLY` (a missing file is an error, never created).
    /// No migration runs, so queries see the schema the serving Controller left.
    pub async fn connect_read_only(url: &str, artifact_dir: std::path::PathBuf) -> Result<Self> {
        anyhow::ensure!(
            url.starts_with("sqlite:"),
            "unsupported database URL scheme"
        );
        let options = SqliteConnectOptions::from_str(url)
            .with_context(|| format!("parsing SQLite URL {url}"))?
            .read_only(true)
            .create_if_missing(false)
            .busy_timeout(Duration::from_secs(5));
        Self::of_one_connection(options, artifact_dir)
            .await
            .with_context(|| format!("connecting to SQLite {url} read-only"))
    }

    /// A Store on the main database alone, without what a serving one starts beside it.
    async fn of_one_connection(
        options: SqliteConnectOptions,
        artifact_dir: std::path::PathBuf,
    ) -> Result<Self> {
        let artifacts = crate::artifacts::ArtifactStore::unopened(artifact_dir);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(5))
            .connect_with(options)
            .await?;
        let backend = StorageBackend::Sqlite(SqliteStorage {
            runtime_policy: crate::store::automations::RuntimePolicy::default(),
            _observe_lifeline: None,
            reservations: None,
            pool,
            artifacts,
            #[cfg(any(test, feature = "test-support"))]
            seeded: false,
            database_path: None,
            usage: std::sync::Arc::default(),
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

/// What a migration checks before it runs, without running one.
async fn check_schema(db: &mut sqlx::SqliteConnection) -> Result<()> {
    let steps = "SELECT version, success, checksum FROM _sqlx_migrations";
    let applied: Vec<(i64, bool, Vec<u8>)> = sql::query_as(steps)
        .fetch_all(db)
        .await
        .context("the database has no schema of Matrix yet: start the server first")?;
    if let Some((version, ..)) = applied.iter().find(|(_, success, _)| !success) {
        anyhow::bail!(
            "step {version} of the database schema has failed: a person has to look at it"
        );
    }
    for step in SQLITE_MIGRATIONS.iter() {
        let version = step.version;
        let Some((.., checksum)) = applied.iter().find(|(known, ..)| *known == version) else {
            anyhow::bail!(
                "the database is older than this release of Matrix (step {version} is missing), \
                 and only its server updates it: start the server of this release first, or use \
                 the command of the one that runs"
            );
        };
        anyhow::ensure!(
            checksum.as_slice() == step.checksum.as_ref(),
            "step {version} of the database schema is not the one of this release"
        );
    }
    Ok(())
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

    /// A start would refuse the first three as well, and take the last one.
    #[tokio::test]
    async fn a_command_beside_the_server_wants_the_schema_of_its_release() {
        let dir = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}", dir.path().join("matrix.sqlite3").display());
        let artifacts = dir.path().join("artifacts");
        let server = Store::connect(&url, artifacts.clone()).await.unwrap();
        server.migrate().await.unwrap();
        let last = "WHERE version=(SELECT MAX(version) FROM _sqlx_migrations)";
        let set = |change: &str| format!("UPDATE _sqlx_migrations SET {change} {last}");
        let added = "INSERT INTO _sqlx_migrations(version,description,success,checksum,\
             execution_time) SELECT MAX(version)+1,'newer',1,x'00',0 FROM _sqlx_migrations";
        let sum = "SELECT hex(checksum) FROM _sqlx_migrations ORDER BY version DESC LIMIT 1";
        let sum: String = sql::query_scalar(sum)
            .fetch_one(&server.sqlite().pool)
            .await
            .unwrap();
        let mended = set(&format!("checksum=x'{sum}'"));
        for (change, refusal) in [
            (set("success=0"), Some("has failed")),
            (set("success=1"), None),
            (
                set("checksum=x'00'"),
                Some("is not the one of this release"),
            ),
            (mended, None),
            (added.to_owned(), None),
            (format!("DELETE FROM _sqlx_migrations {last}"), None),
            (
                format!("DELETE FROM _sqlx_migrations {last}"),
                Some("is older than"),
            ),
        ] {
            server.execute_for_test(&change).await.unwrap();
            let opened = Store::connect_beside_server(&url, artifacts.clone()).await;
            let refused = opened.err().map(|error| format!("{error:#}"));
            match refusal {
                Some(why) => assert!(refused.unwrap().contains(why), "{change}"),
                None => assert_eq!(refused, None, "{change}"),
            }
        }
    }
}
