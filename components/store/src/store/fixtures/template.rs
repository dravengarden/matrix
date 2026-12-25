//! Only the two SQL migration histories are cached. Store startup, origin
//! observation and all per-store initialization still run on each copy.
use crate::store::{StorageBackend, Store};
use crate::store::{sql, sqlite::SQLITE_MIGRATIONS};
use anyhow::{Context as _, Result, ensure};
use sha2::{Digest as _, Sha256};
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use tokio::sync::OnceCell;

tokio::task_local! { static FRESH: (); }

pub(in crate::store) async fn without_template<T>(work: impl Future<Output = T>) -> T {
    FRESH.scope((), work).await
}

impl Store {
    /// Exercise first creation, including the schema before migration.
    pub async fn connect_without_template(url: &str, artifacts: PathBuf) -> Result<Self> {
        without_template(Self::connect(url, artifacts)).await
    }
}

fn enabled() -> bool {
    FRESH.try_with(|()| ()).is_err() && std::env::var_os("MATRIX_TEST_NO_SQLITE_TEMPLATE").is_none()
}

#[derive(Clone, Copy)]
pub(in crate::store) enum Database {
    Main,
    Evals,
}

impl Database {
    fn filename(self) -> &'static str {
        match self {
            Self::Main => "main.sqlite",
            Self::Evals => "evals.sqlite",
        }
    }

    async fn path(self) -> Result<PathBuf> {
        static DIRECTORY: OnceCell<PathBuf> = OnceCell::const_new();
        Ok(DIRECTORY
            .get_or_try_init(prepare)
            .await?
            .join(self.filename()))
    }
}

fn cache_dir() -> PathBuf {
    let mut hash = Sha256::new();
    hash.update(rusqlite::version());
    for migrator in [
        SQLITE_MIGRATIONS,
        sqlx::migrate!("../../migrations/evals_sqlite"),
    ] {
        hash.update(migrator.iter().count().to_be_bytes());
        for migration in migrator.iter() {
            hash.update(migration.version.to_be_bytes());
            hash.update(migration.checksum.as_ref());
        }
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/sqlite-templates")
        .join(format!("v1-{:x}", hash.finalize()))
}

// Box the cold path: it opens a real Store with seeding scoped off.
fn prepare() -> futures::future::BoxFuture<'static, Result<PathBuf>> {
    Box::pin(async {
        let dir = cache_dir();
        if dir.is_dir() {
            return Ok(dir);
        }
        let parent = dir.parent().unwrap();
        fs::create_dir_all(parent)?;
        // Nextest starts many independent processes. Never block a runtime
        // thread on the builder, which may be running on that same runtime.
        let lock_path = dir.with_extension("lock");
        let _lock = tokio::task::spawn_blocking(move || -> Result<File> {
            let lock = File::create(lock_path)?;
            lock.lock()?;
            Ok(lock)
        })
        .await??;
        if !dir.is_dir() {
            let temp = tempfile::tempdir_in(parent)?;
            let pair = temp.path().join("pair");
            fs::create_dir(&pair)?;
            let main = pair.join(Database::Main.filename());
            let url = url::Url::from_file_path(main)
                .map_err(|()| anyhow::anyhow!("invalid SQLite template path"))?;
            let store = Store::connect_without_template(
                &format!("sqlite://{}", url.path()),
                temp.path().join("artifacts"),
            )
            .await?;
            let StorageBackend::Sqlite(db) = &store.backend else {
                unreachable!()
            };
            db.migrate().await?;
            store.migrate_eval_ledger().await?;
            store.close_for_test().await;
            for database in [Database::Main, Database::Evals] {
                let conn = rusqlite::Connection::open(pair.join(database.filename()))?;
                // Deserialization needs a rollback-journal header. File
                // connections restore WAL through their ordinary options.
                let mode: String =
                    conn.query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))?;
                ensure!(mode == "delete", "template still needs its WAL");
            }
            fs::rename(pair, &dir)?;
        }
        Ok(dir)
    })
}

pub(in crate::store) async fn seed_file(path: Option<&Path>, database: Database) -> Result<bool> {
    let Some(path) = path else { return Ok(false) };
    if !enabled() || path.as_os_str().is_empty() || path.symlink_metadata().is_ok() {
        return Ok(false);
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = path.as_os_str().to_owned();
        sidecar.push(suffix);
        if Path::new(&sidecar).symlink_metadata().is_ok() {
            return Ok(false);
        }
    }
    let mut source = File::open(database.path().await?)?;
    let mode = match database {
        Database::Main => 0o644,
        Database::Evals => 0o600,
    };
    let mut copy = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(mode))
        .tempfile_in(path.parent().context("missing SQLite directory")?)?;
    std::io::copy(&mut source, &mut copy)?;
    match copy.persist_noclobber(path) {
        Ok(_) => Ok(true),
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub(in crate::store) async fn seed_memory(
    pool: &sqlx::SqlitePool,
    database: Database,
) -> Result<bool> {
    if enabled() {
        let mut conn = pool.acquire().await?;
        let empty: bool = sql::query_scalar("SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema)")
            .fetch_one(&mut *conn)
            .await?;
        if empty {
            let bytes = fs::read(database.path().await?)?;
            conn.deserialize(None, bytes.as_slice().try_into()?, false)
                .await?;
            // SQLite reopens the schema with FULL during deserialize.
            if matches!(database, Database::Evals) {
                sql::query("PRAGMA synchronous = NORMAL")
                    .execute(&mut *conn)
                    .await?;
            }
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::eval_facts::EvalLedger;
    use sqlx::SqlitePool;

    async fn rows(pool: &SqlitePool, table: &str) -> Result<Vec<String>> {
        // Compare all migration records, ignoring only when and how long the
        // migration ran. Use quote() so BLOB checksums and NULLs survive.
        let columns: Vec<String> =
            sql::query_scalar("SELECT name FROM pragma_table_info(?) ORDER BY cid")
                .bind(table)
                .fetch_all(pool)
                .await?;
        if table == "machines" {
            let stamps: Vec<(i64, i64)> =
                sql::query_as("SELECT created_at_ms, updated_at_ms FROM machines")
                    .fetch_all(pool)
                    .await?;
            for (created, updated) in stamps {
                assert_eq!(created, updated);
                assert!((crate::store::sqlite::now_ms() - created).abs() < 60_000);
            }
        }
        let projection = columns
            .iter()
            .filter(|name| {
                table != "machines" || !matches!(name.as_str(), "created_at_ms" | "updated_at_ms")
            })
            .filter(|name| {
                table != "_sqlx_migrations"
                    || !matches!(name.as_str(), "installed_on" | "execution_time")
            })
            .map(|name| format!("quote(\"{}\")", name.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" || ',' || ");
        let query = format!(
            "SELECT {projection} FROM \"{}\" ORDER BY 1",
            table.replace('"', "\"\"")
        );
        Ok(sql::query_scalar(&query).fetch_all(pool).await?)
    }

    async fn compare(a: &SqlitePool, b: &SqlitePool) -> Result<()> {
        for pragma in [
            "journal_mode",
            "synchronous",
            "foreign_keys",
            "auto_vacuum",
            "page_size",
            "busy_timeout",
            "application_id",
            "user_version",
            "locking_mode",
        ] {
            let column = if pragma == "busy_timeout" {
                "timeout"
            } else {
                pragma
            };
            let query = format!("SELECT CAST({column} AS TEXT) FROM pragma_{pragma}");
            let value: String = sql::query_scalar(&query).fetch_one(a).await?;
            assert_eq!(
                value,
                sql::query_scalar::<_, String>(&query).fetch_one(b).await?,
                "{pragma}"
            );
        }
        for table in ["sqlite_schema", "_sqlx_migrations"] {
            assert_eq!(rows(a, table).await?, rows(b, table).await?, "{table}");
        }
        let tables: Vec<String> = sql::query_scalar(
            "SELECT name FROM sqlite_schema WHERE type='table' AND name != '_sqlx_migrations'",
        )
        .fetch_all(a)
        .await?;
        for table in tables {
            assert_eq!(rows(a, &table).await?, rows(b, &table).await?, "{table}");
        }
        Ok(())
    }

    fn pools(store: &Store) -> Result<[&SqlitePool; 2]> {
        let StorageBackend::Sqlite(db) = &store.backend else {
            unreachable!()
        };
        let EvalLedger::Sqlite(ledger) = store.eval_ledger()? else {
            unreachable!()
        };
        Ok([&db.pool, ledger.writer()])
    }

    #[tokio::test]
    async fn template_matches_fresh_migrations() -> Result<()> {
        for memory in [false, true] {
            let a = tempfile::tempdir()?;
            let b = tempfile::tempdir()?;
            let url = |dir: &Path| {
                if memory {
                    "sqlite::memory:".to_owned()
                } else {
                    format!("sqlite://{}/main.sqlite", dir.display())
                }
            };
            let seeded = Store::connect(&url(a.path()), a.path().join("artifacts")).await?;
            let fresh =
                Store::connect_without_template(&url(b.path()), b.path().join("artifacts")).await?;
            for (left, right) in pools(&seeded)?.into_iter().zip(pools(&fresh)?) {
                let has_schema =
                    "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='_sqlx_migrations')";
                assert_eq!(
                    sql::query_scalar::<_, bool>(has_schema)
                        .fetch_one(left)
                        .await?,
                    enabled()
                );
                assert!(
                    !sql::query_scalar::<_, bool>(has_schema)
                        .fetch_one(right)
                        .await?
                );
            }
            if !memory {
                for name in ["main.sqlite", "evals.sqlite"] {
                    assert_eq!(
                        a.path().join(name).metadata()?.permissions().mode(),
                        b.path().join(name).metadata()?.permissions().mode()
                    );
                }
            }
            seeded.migrate().await?;
            fresh.migrate().await?;
            for (left, right) in pools(&seeded)?.into_iter().zip(pools(&fresh)?) {
                compare(left, right).await?;
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn template_preserves_first_origin_observation() -> Result<()> {
        let root = tempfile::tempdir()?;
        let home = root.path().join("home");
        fs::create_dir(&home)?;
        // Existing Home without a witness: only an empty main file counts as new.
        File::create(home.join("home.sqlite3"))?;
        let url = format!("sqlite://{}/main.sqlite", root.path().display());
        let store = Store::connect(&url, root.path().join("artifacts")).await?;
        store.observe_origin(home.clone()).await?;
        assert_eq!(store.origins().report()["main"]["status"], "introduced");
        store.migrate().await?;
        store.close_for_test().await;
        let reopened = Store::connect(&url, root.path().join("artifacts")).await?;
        reopened.observe_origin(home).await?;
        assert_eq!(reopened.origins().report()["main"]["status"], "continued");
        Ok(())
    }
}
