//! Where the preferences are: in the main Store, or in the Home ledger.
//!
//! The ledger decides. The main Store carries a mark, and no read or write of
//! its tables ignores it, so the rows left behind can never answer again.
use super::rows::{Command, Owed, PreferenceTables, Reply};
use crate::{
    actor_ledger::Ledger,
    store::{StorageBackend, Store, observed_sql as sql},
};
use anyhow::{Context as _, Result, bail, ensure};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, OnceLock},
    time::Duration,
};

/// The reserved owner whose lock row is the mark. No user has such an ID.
pub(super) const MARK: &str = "matrix.preferences";
/// The rows are being copied. The ledger tells whether that succeeded.
pub(super) const MOVING: i64 = 1;
/// The ledger has the preferences.
pub(super) const MOVED: i64 = 2;

type Answer<T> = Pin<Box<dyn Future<Output = Result<T>> + Send>>;

/// The owners' actors in the open Home.
pub trait PreferenceCommands: Send + Sync {
    fn command(&self, owner: &str, command: Command) -> Answer<Reply>;
}

/// The ledger, read over connections of its own: they work before the Home
/// opens, and hold nothing of its writer.
pub(super) struct Home {
    pool: SqlitePool,
    commands: OnceLock<Arc<dyn PreferenceCommands>>,
}

#[derive(Clone, Default)]
pub(super) enum Source {
    #[default]
    Main,
    Home(Arc<Home>),
    /// The preferences left the main Store, and their ledger is not here.
    Lost(Arc<str>),
}

/// The one place of a process. Every view of its Store shares it.
#[derive(Default)]
pub(in crate::store) struct Place {
    source: tokio::sync::RwLock<Source>,
    files: OnceLock<HomeFiles>,
}

/// What the configuration names, whether or not it exists.
struct HomeFiles {
    /// The state directory of the Home.
    home: PathBuf,
    /// The host's record of the oldest release it still activates.
    floor: Option<PathBuf>,
}

/// One stored text of a document.
#[derive(Clone, Copy)]
pub(in crate::store) enum Part {
    Value,
    /// The project bindings, without loading the knowledge beside them.
    SuperagentProjects,
}

impl Part {
    const fn sqlite(self) -> &'static str {
        match self {
            Self::Value => "p.value",
            Self::SuperagentProjects => "json_extract(p.value, '$.values.configuration.projects')",
        }
    }
    const fn postgres(self) -> &'static str {
        match self {
            Self::Value => "p.value",
            Self::SuperagentProjects => {
                "(p.value::jsonb #> '{values,configuration,projects}')::text"
            }
        }
    }
}

pub(super) fn unmoved(mark: Option<i64>) -> Result<()> {
    ensure!(
        mark.is_none(),
        "the preferences have moved to the Home ledger"
    );
    Ok(())
}

impl Home {
    pub(super) fn new(home: &Path) -> Self {
        let options = SqliteConnectOptions::new()
            .filename(home.join("home.sqlite3"))
            .read_only(true)
            .create_if_missing(false)
            .busy_timeout(Duration::from_secs(5));
        Self {
            pool: SqlitePoolOptions::new()
                .max_connections(4)
                .acquire_timeout(Duration::from_secs(5))
                .connect_lazy_with(options),
            commands: OnceLock::new(),
        }
    }

    pub(super) fn connect(&self, commands: Arc<dyn PreferenceCommands>) -> Result<()> {
        ensure!(self.commands.set(commands).is_ok(), "already connected");
        Ok(())
    }

    pub(super) fn is_connected(&self) -> bool {
        self.commands.get().is_some()
    }

    pub(super) async fn command(&self, owner: &str, command: Command) -> Result<Reply> {
        let commands = self.commands.get().context("the Home is not open")?;
        commands.command(owner, command).await
    }

    pub(super) async fn document(
        &self,
        owner: &str,
        scope: &str,
        part: Part,
    ) -> Result<Option<Option<String>>> {
        let query = format!(
            "SELECT {} FROM core_preferences_documents p WHERE p.owner=$1 AND p.scope=$2",
            part.sqlite()
        );
        Ok(sql::query_scalar(&query)
            .bind(owner)
            .bind(scope)
            .fetch_optional(&self.pool)
            .await?)
    }

    pub(super) async fn operation(
        &self,
        owner: &str,
        operation: &str,
    ) -> Result<Option<(String, String)>> {
        Ok(sql::query_as(
            "SELECT request_hash,result FROM core_preferences_operations WHERE owner=$1 AND operation=$2",
        )
        .bind(owner)
        .bind(operation)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// Owner, operation and what the ledger still owes the main Store.
    pub(super) async fn owed(&self) -> Result<Vec<(String, String, Owed)>> {
        let rows: Vec<(String, String, String)> = sql::query_as(
            "SELECT owner,operation,rows FROM core_preferences_owed ORDER BY owner,operation",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|(owner, operation, rows)| Ok((owner, operation, serde_json::from_str(&rows)?)))
            .collect()
    }
}

/// Whether the ledger under `home` has the preferences. Creates nothing.
pub(super) fn ledger_has_them(home: &Path) -> Result<bool> {
    use rusqlite::{Connection, OpenFlags};
    let path = home.join("home.sqlite3");
    if !path.try_exists()? {
        return Ok(false);
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_secs(5))?;
    let installed: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='core_preferences_moved')",
        [],
        |row| row.get(0),
    )?;
    Ok(installed
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM core_preferences_moved)",
            [],
            |row| row.get(0),
        )?)
}

impl Place {
    /// The host's record of the oldest release it still activates.
    pub(in crate::store) fn floor(&self) -> Option<&Path> {
        self.files.get()?.floor.as_deref()
    }

    /// Where a writer that holds the configuration barrier writes. The place
    /// changes only under that barrier.
    pub(super) async fn current(&self) -> Source {
        self.source.read().await.clone()
    }

    /// While held, the preferences do not move.
    pub(super) async fn stay(&self) -> tokio::sync::RwLockReadGuard<'_, Source> {
        self.source.read().await
    }

    pub(super) async fn set(&self, source: Source) {
        *self.source.write().await = source;
    }

    pub(super) async fn hold(&self) -> tokio::sync::RwLockWriteGuard<'_, Source> {
        self.source.write().await
    }
}

/// Run one query on either kind of main Store.
macro_rules! main {
    ($store:expr, $db:ident, $body:expr) => {
        match &$store.backend {
            StorageBackend::Postgres($db) => $body,
            StorageBackend::Sqlite($db) => $body,
        }
    };
}
pub(super) use main;

/// All reads of the preference tables. A place that cannot be read is an
/// error, never an empty answer.
impl Store {
    pub(super) fn place(&self) -> &Place {
        &self.portolan.preferences
    }

    /// One document; the inner `None` is a missing `part` of it.
    pub(in crate::store) async fn preference_document(
        &self,
        owner: &str,
        scope: &str,
        part: Part,
    ) -> Result<Option<Option<String>>> {
        // Held while reading, so a move waits for this answer.
        match &*self.place().stay().await {
            Source::Main => {
                let column = match &self.backend {
                    StorageBackend::Postgres(_) => part.postgres(),
                    StorageBackend::Sqlite(_) => part.sqlite(),
                };
                let query = format!(
                    "SELECT p.scope, {column}, m.revision FROM (SELECT 1 AS one) o \
                     LEFT JOIN user_preferences p ON p.owner_user_id=$1 AND p.scope=$2 \
                     LEFT JOIN user_preference_owners m ON m.owner_user_id='{MARK}'"
                );
                let (found, value, mark): (Option<String>, Option<String>, Option<i64>) = main!(
                    self,
                    db,
                    sql::query_as(&query)
                        .bind(owner)
                        .bind(scope)
                        .fetch_one(&db.pool)
                        .await?
                );
                unmoved(mark)?;
                Ok(found.map(|_| value))
            }
            Source::Home(home) => home.document(owner, scope, part).await,
            Source::Lost(reason) => bail!("preferences unavailable: {reason}"),
        }
    }

    pub(super) async fn preference_operation(
        &self,
        owner: &str,
        operation: &str,
    ) -> Result<Option<(String, String)>> {
        match &*self.place().stay().await {
            Source::Main => {
                type Row = (Option<String>, Option<String>, Option<i64>);
                let query = format!(
                    "SELECT p.request_hash, p.result, m.revision FROM (SELECT 1 AS one) o \
                     LEFT JOIN user_preference_operations p ON p.owner_user_id=$1 AND p.operation_id=$2 \
                     LEFT JOIN user_preference_owners m ON m.owner_user_id='{MARK}'"
                );
                let (hash, result, mark): Row = main!(
                    self,
                    db,
                    sql::query_as(&query)
                        .bind(owner)
                        .bind(operation)
                        .fetch_one(&db.pool)
                        .await?
                );
                unmoved(mark)?;
                Ok(hash.zip(result))
            }
            Source::Home(home) => home.operation(owner, operation).await,
            Source::Lost(reason) => bail!("preferences unavailable: {reason}"),
        }
    }

    /// Every owner's document of `scope`, or of all scopes, by owner and
    /// scope. A row is the owner and the stored value.
    ///
    /// # Errors
    /// When the preferences cannot be read.
    pub async fn preference_documents(&self, scope: Option<&str>) -> Result<Vec<(String, String)>> {
        match &*self.place().stay().await {
            Source::Main => {
                let rows = main!(
                    self,
                    db,
                    sql::query_as(
                        "SELECT owner_user_id,value FROM user_preferences \
                         WHERE scope=COALESCE($1,scope) ORDER BY owner_user_id,scope"
                    )
                    .bind(scope)
                    .fetch_all(&db.pool)
                    .await?
                );
                // The mark comes before any change of place, so these rows
                // were current if it is not there afterwards.
                unmoved(self.preference_mark().await?)?;
                Ok(rows)
            }
            Source::Home(home) => Ok(sql::query_as(
                "SELECT owner,value FROM core_preferences_documents \
                 WHERE scope=COALESCE($1,scope) ORDER BY owner,scope",
            )
            .bind(scope)
            .fetch_all(&home.pool)
            .await?),
            Source::Lost(reason) => bail!("preferences unavailable: {reason}"),
        }
    }

    /// The owners that have a document of `scope`.
    pub(super) async fn preference_owners(&self, scope: &str) -> Result<Vec<String>> {
        match &*self.place().stay().await {
            Source::Main => {
                let owners = main!(
                    self,
                    db,
                    sql::query_scalar("SELECT owner_user_id FROM user_preferences WHERE scope=$1")
                        .bind(scope)
                        .fetch_all(&db.pool)
                        .await?
                );
                unmoved(self.preference_mark().await?)?;
                Ok(owners)
            }
            Source::Home(home) => Ok(sql::query_scalar(
                "SELECT owner FROM core_preferences_documents WHERE scope=$1",
            )
            .bind(scope)
            .fetch_all(&home.pool)
            .await?),
            Source::Lost(reason) => bail!("preferences unavailable: {reason}"),
        }
    }

    pub(super) async fn preference_mark(&self) -> Result<Option<i64>> {
        Ok(main!(
            self,
            db,
            sql::query_scalar("SELECT revision FROM user_preference_owners WHERE owner_user_id=$1")
                .bind(MARK)
                .fetch_optional(&db.pool)
                .await?
        ))
    }

    /// `None` removes the mark.
    pub(super) async fn set_preference_mark(&self, mark: Option<i64>) -> Result<()> {
        main!(self, db, {
            if let Some(mark) = mark {
                sql::query(
                    "INSERT INTO user_preference_owners(owner_user_id,revision) VALUES($1,$2) \
                     ON CONFLICT(owner_user_id) DO UPDATE SET revision=excluded.revision",
                )
                .bind(MARK)
                .bind(mark)
                .execute(&db.pool)
                .await?;
            } else {
                sql::query("DELETE FROM user_preference_owners WHERE owner_user_id=$1")
                    .bind(MARK)
                    .execute(&db.pool)
                    .await?;
            }
        });
        Ok(())
    }

    /// Find out where the preferences are, before anything reads them. `home`
    /// is the state directory of the configured Home, and `floor` the host's
    /// record of its ledger reader floor.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn locate_preferences(
        &self,
        home: Option<PathBuf>,
        floor: Option<PathBuf>,
    ) -> Result<()> {
        if let Some(home) = home {
            let _ = self.place().files.set(HomeFiles { home, floor });
        }
        self.find_preferences().await
    }

    /// A place that cannot be read leaves the preferences unavailable, and
    /// every reader takes its closed path.
    async fn find_preferences(&self) -> Result<()> {
        let home = self.place().files.get().map(|files| files.home.clone());
        let barrier = self.portolan.admit().await?;
        let mark = self.preference_mark().await?;
        let found = match home {
            Some(ref home) => {
                let home = home.clone();
                Some(tokio::task::spawn_blocking(move || ledger_has_them(&home)).await?)
            }
            None => None,
        };
        let source = match (found, mark) {
            (Some(Ok(true)), mark) => {
                if mark != Some(MOVED) {
                    self.set_preference_mark(Some(MOVED)).await?;
                }
                Source::Home(Arc::new(Home::new(&home.context("missing Home")?)))
            }
            (Some(Ok(false)), Some(MOVING)) => {
                // The move ended before its commit.
                self.set_preference_mark(None).await?;
                Source::Main
            }
            (Some(Ok(false)) | None, None) => Source::Main,
            (Some(Ok(false)), Some(_)) => Source::Lost("the Home ledger does not have them".into()),
            (None, Some(_)) => Source::Lost("no Home is configured".into()),
            (Some(Err(error)), _) => Source::Lost(format!("{error:#}").into()),
        };
        if let Source::Lost(reason) = &source {
            tracing::error!(%reason, "preferences are unavailable");
        }
        self.place().set(source).await;
        self.settle_preferences(&barrier).await?;
        Ok(())
    }

    /// Give the Store the owners' actors of the open Home, and move the
    /// preferences there once this release and this host allow it. Until
    /// then a moved domain can be read and not written.
    ///
    /// # Errors
    /// When the main Store cannot take what the ledger owes it, or the move
    /// fails. A failed move leaves the preferences where they were.
    pub async fn connect_preferences(
        &self,
        ledger: &Ledger,
        commands: Arc<dyn PreferenceCommands>,
    ) -> Result<()> {
        let Some(files) = self.place().files.get() else {
            return Ok(());
        };
        // Only now does no other process hold the ledger.
        self.find_preferences().await?;
        if let Source::Home(home) = self.place().current().await {
            let ledger = ledger.clone();
            tokio::task::spawn_blocking(move || ledger.install_core::<PreferenceTables>())
                .await??;
            home.connect(commands)?;
            let barrier = self.portolan.admit().await?;
            return self.settle_preferences(&barrier).await;
        }
        match &files.floor {
            Some(floor) if Self::preferences_can_move(floor) => {
                self.move_preferences(&files.home, ledger, floor, commands)
                    .await
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// A statement elsewhere would use the rows a move leaves behind.
    #[test]
    fn only_these_files_name_the_preference_tables() {
        fn scan(dir: &Path, root: &Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    scan(&path, root, found);
                } else if path.extension().is_some_and(|kind| kind == "rs")
                    && std::fs::read_to_string(&path)
                        .unwrap()
                        .contains("user_preference")
                {
                    let name = path.strip_prefix(root).unwrap().to_string_lossy();
                    found.push(name.into_owned());
                }
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/store");
        let mut found = Vec::new();
        scan(&root, &root, &mut found);
        found.sort();
        assert_eq!(
            found,
            [
                "copy.rs",
                // Its test damages a document.
                "p10_management/tests.rs",
                "preferences.rs",
                "preferences/home_write.rs",
                "preferences/sequence.rs",
                "preferences/session_supervisor.rs",
                "preferences/skills.rs",
                "preferences/source.rs",
                "preferences/superagent_tests.rs",
            ]
        );
    }
}
