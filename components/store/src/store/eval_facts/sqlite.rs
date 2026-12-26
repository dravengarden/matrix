use std::fs::{OpenOptions, symlink_metadata};
use std::io::ErrorKind;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

#[cfg(any(test, feature = "test-support"))]
use crate::store::fixtures::template::{self, Database};
use anyhow::{Context as _, Result, ensure};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{SqliteConnection, SqlitePool};

const EVALS_FILE: &str = "evals.sqlite";
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

pub(in crate::store) fn evals_path(durable_path: &Path) -> Result<PathBuf> {
    let path = durable_path.with_file_name(EVALS_FILE);
    ensure!(
        path != durable_path,
        "the durable database cannot be named {EVALS_FILE}"
    );
    Ok(path)
}

pub(in crate::store) fn durable_sqlite_path(
    url: &str,
    options: &SqliteConnectOptions,
) -> Result<Option<PathBuf>> {
    let (name, parameters) = url.split_once('?').unwrap_or((url, ""));
    let path = options.get_filename();
    if matches!(name, "sqlite::memory:" | "sqlite://:memory:")
        || path == Path::new(":memory:")
        || url::form_urlencoded::parse(parameters.as_bytes())
            .any(|(key, value)| key == "mode" && value == "memory")
    {
        return Ok(None);
    }
    evals_path(path)?;
    Ok(Some(path.to_owned()))
}

pub(in crate::store) struct SqliteLedger {
    writer: SqlitePool,
    readers: Option<SqlitePool>,
}

impl SqliteLedger {
    pub(super) async fn open(durable_path: Option<&Path>) -> Result<Self> {
        let options = SqliteConnectOptions::new()
            .synchronous(SqliteSynchronous::Normal)
            .busy_timeout(BUSY_TIMEOUT);
        let Some(durable_path) = durable_path else {
            // Store fixtures share a process. Give each ledger a separate SQLx
            // URI so SQLite never coalesces two shared in-memory databases.
            static NEXT_MEMORY: AtomicU64 = AtomicU64::new(0);
            let name = NEXT_MEMORY.fetch_add(1, Ordering::Relaxed);
            let writer = pool_options(1)
                .connect_with(
                    options
                        .filename(format!("cowboy-evals-{name}"))
                        .in_memory(true)
                        .shared_cache(true),
                )
                .await
                .context("opening in-memory evals ledger")?;
            #[cfg(any(test, feature = "test-support"))]
            template::seed_memory(&writer, Database::Evals).await?;
            return Ok(Self {
                writer,
                readers: None,
            });
        };

        let path = evals_path(durable_path)?;
        // The configured directory can be an alias for the operational Store.
        // Resolve the directory before checking the ledger and its sidecars.
        let directory = path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let path = directory
            .canonicalize()
            .context("resolving evals.sqlite directory")?
            .join(EVALS_FILE);
        #[cfg(any(test, feature = "test-support"))]
        template::seed_file(Some(&path), Database::Evals).await?;
        prepare_file(&path)?;
        ensure!(
            !same_file(durable_path, &path)?,
            "the evals ledger must be separate from the durable database"
        );
        let options = options.filename(&path);
        let writer = pool_options(1)
            .connect_with(options.clone().journal_mode(SqliteJournalMode::Wal))
            .await
            .context("opening evals.sqlite writer")?;
        // The writer establishes WAL before a reader opens. The read-only
        // options leave journal mode alone and prevent writes from this pool.
        let readers = pool_options(3)
            .connect_with(options.read_only(true))
            .await
            .context("opening evals.sqlite readers")?;
        Ok(Self {
            writer,
            readers: Some(readers),
        })
    }

    pub(in crate::store) fn writer(&self) -> &SqlitePool {
        &self.writer
    }

    pub(in crate::store) fn readers(&self) -> &SqlitePool {
        self.readers.as_ref().unwrap_or(&self.writer)
    }

    pub(super) async fn migrate(&self) -> Result<()> {
        migrate_evals_sqlite(&mut *self.writer.acquire().await?).await
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) async fn close(&self) {
        if let Some(readers) = &self.readers {
            readers.close().await;
        }
        self.writer.close().await;
    }
}

pub(in crate::store) async fn migrate_evals_sqlite(
    connection: &mut SqliteConnection,
) -> Result<()> {
    let mut migrator = sqlx::migrate!("../../migrations/evals_sqlite");
    migrator.set_ignore_missing(true);
    sqlite_observe::ErrorScope::for_store(std::panic::Location::caller())
        .run_chain(migrator.run_direct(None, connection, false))
        .await
        .context("running evals.sqlite migrations")
}

/// Read the facts of a Store that another process runs.
pub(super) async fn read_beside(durable_path: &Path) -> Result<SqlitePool> {
    let options = SqliteConnectOptions::new()
        .filename(evals_path(durable_path)?)
        .busy_timeout(BUSY_TIMEOUT)
        .read_only(true)
        .create_if_missing(false);
    pool_options(1)
        .connect_with(options)
        .await
        .context("opening evals.sqlite read-only")
}

fn pool_options(max_connections: u32) -> SqlitePoolOptions {
    SqlitePoolOptions::new()
        .max_connections(max_connections)
        .acquire_timeout(BUSY_TIMEOUT)
        .idle_timeout(None)
        .max_lifetime(None)
}

fn prepare_file(path: &Path) -> Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        ensure!(
            symlink_metadata(parent)?.is_dir(),
            "unsafe evals.sqlite directory"
        );
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        check_file(Path::new(&name))?;
    }
    if !check_file(path)? {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
        {
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                ensure!(
                    check_file(path)?,
                    "evals.sqlite disappeared while opening it"
                );
            }
            Err(error) => return Err(error).context("creating evals.sqlite"),
        }
    }
    Ok(())
}

fn check_file(path: &Path) -> Result<bool> {
    match symlink_metadata(path) {
        Ok(metadata) => {
            ensure!(
                metadata.is_file() && metadata.nlink() == 1,
                "unsafe evals SQLite file {}",
                path.display()
            );
            Ok(true)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("checking {}", path.display())),
    }
}

fn same_file(left: &Path, right: &Path) -> Result<bool> {
    let left = std::fs::metadata(left)?;
    let right = std::fs::metadata(right)?;
    Ok((left.dev(), left.ino()) == (right.dev(), right.ino()))
}
