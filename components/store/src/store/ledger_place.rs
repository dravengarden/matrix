//! Where a part of the main Store is: still there, or in the Home ledger.
//!
//! The ledger decides. A mark in the main Store keeps the rows left behind
//! from answering again. A person starts a move, and nothing else does.
use std::{
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, OnceLock, PoisonError},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{Connection, OpenFlags};
use tokio::{
    sync::{Mutex, RwLock, RwLockWriteGuard},
    task::spawn_blocking,
};

#[cfg(any(test, feature = "test-support"))]
use super::preferences::faults;
use super::{
    StorageBackend, Store, agent_api_operations::ReceiptTables, experiments::ExperimentTables,
    observed_sql as sql,
};
use crate::{
    actor_ledger::{CoreTables, CoreTx, Ledger, LocalCas, ObjectRef, WriteClass},
    ledger_format,
};

/// The reserved owner of the marks in `agent_api_operations`, one row for each
/// domain. No user has such an ID.
pub(in crate::store) const MARKS: &str = "matrix.moved";
/// The ledger tells whether the move, or the way back, has happened.
pub(in crate::store) const MOVING: &str = "moving";
/// Nobody knows of a move, but the ledger could not be read either. Only a domain
/// that has to stay closed meanwhile leaves this mark, and any ledger that can be
/// read takes it back. A ledger that is gone does not.
pub(in crate::store) const UNREADABLE: &str = "unreadable";
const MOVED: &str = "moved";

/// Checked in the ledger. An error refuses the move.
pub(in crate::store) type Condition = Box<dyn FnOnce(&Connection) -> Result<()> + Send>;

/// A part of the main Store that moves as a whole. `core_<NAME>_moved` has a
/// row exactly while the ledger has it.
pub(in crate::store) trait Domain: CoreTables + Sized {
    const FORMAT: u32;
    /// All rows that move.
    type Rows: Clone + PartialEq + Send + 'static;

    fn place(store: &Store) -> &Place<Self>;
    /// Every row of the main Store, sorted. The move holds the places of all the
    /// domains that go with it, so this asks for none of them.
    fn read_main(store: &Store) -> impl Future<Output = Result<Self::Rows>> + Send;
    /// What else has to hold in the commit of the move, with what the main Store
    /// says about it. Also called while the move holds the places.
    fn condition(_store: &Store) -> impl Future<Output = Result<Condition>> + Send {
        async { Ok(Box::new(|_: &Connection| Ok(())) as Condition) }
    }
    /// Every row of the ledger, sorted.
    fn read(db: &Connection) -> Result<Self::Rows>;
    /// Store the rows and the row in `core_<NAME>_moved`.
    fn write(tx: &CoreTx<'_, Self>, rows: &Self::Rows, at_ms: i64) -> Result<()>;
}

/// A domain that can also move back.
pub(in crate::store) trait Return: Domain {
    /// Make the main Store have exactly these rows again, and compare them,
    /// in one commit.
    fn write_main(store: &Store, rows: Self::Rows) -> impl Future<Output = Result<()>> + Send;
    /// Remove every row, and the one in `core_<NAME>_moved`.
    fn clear(tx: &CoreTx<'_, Self>) -> Result<()>;
}

/// The ledger cannot be read now. Nothing is known about its rows, so nothing
/// may be taken for new; the same request can succeed later.
#[derive(Debug)]
pub struct LedgerUnavailable {
    domain: &'static str,
    reason: Arc<str>,
}

impl LedgerUnavailable {
    pub(in crate::store) fn new<D: Domain>(reason: &str) -> Self {
        Self {
            domain: D::NAME,
            reason: reason.into(),
        }
    }
}

impl std::fmt::Display for LedgerUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} unavailable, try again: {}", self.domain, self.reason)
    }
}

impl std::error::Error for LedgerUnavailable {}

/// Where a domain is, as a person sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DomainPlace {
    /// Where it always was: the main Store, or a file of the Controller.
    Main,
    Home,
    /// It left the first place, and its ledger is not here.
    Lost,
    /// There is a ledger, and it cannot be read now.
    Unreadable,
}

/// Name the failures of SQLite itself as such. All others keep their text.
fn unavailable<D: Domain>(error: anyhow::Error) -> anyhow::Error {
    let of_sqlite = error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<rusqlite::Error>(),
            Some(rusqlite::Error::SqliteFailure(..))
        )
    });
    if !of_sqlite {
        return error;
    }
    LedgerUnavailable {
        domain: D::NAME,
        reason: format!("{error:#}").into(),
    }
    .into()
}

/// The open Home, once there is one.
type Opened = Arc<OnceLock<Ledger>>;

/// The ledger that has the domain.
pub(in crate::store) struct Home {
    path: PathBuf,
    /// Until it is set, the rows can only be read.
    ledger: Opened,
}

/// A ledger that could not be read is tried again at most this often.
const LOOK_AGAIN: Duration = Duration::from_secs(1);

pub(in crate::store) enum Source {
    Main,
    Home(Arc<Home>),
    /// It left the main Store, and its ledger is not here. A person has to find
    /// it, so this stays until the next start.
    Lost(Arc<str>),
    /// There is a ledger, and it cannot be read. Requests look again.
    Unreadable {
        home: PathBuf,
        reason: Arc<str>,
    },
}

/// The commit that several domains share. It has no tables of its own.
struct Together;

impl CoreTables for Together {
    const NAME: &'static str = "together";
    const STEPS: &'static [&'static str] = &[];
}

/// Write the rows of one domain in the commit of all, and compare them.
type Write = Box<
    dyn FnOnce(&CoreTx<'_, Together>, i64, &Path, &'static [u32]) -> Result<()> + Send + 'static,
>;
type Read<'a> = Pin<Box<dyn Future<Output = Result<Write>> + Send + 'a>>;

/// A domain on its way into the ledger. Nobody else reads or writes it.
pub(in crate::store) struct Leaving<'a> {
    name: &'static str,
    place: RwLockWriteGuard<'a, Source>,
    opened: Opened,
    has: fn(&Connection) -> Result<bool>,
    rows: fn(&Store) -> Read<'_>,
}

fn rows_of<D: Domain>(store: &Store) -> Read<'_> {
    Box::pin(async move {
        let rows = D::read_main(store).await?;
        let condition = D::condition(store).await?;
        let write = move |tx: &CoreTx<'_, Together>, now, floor: &Path, writes| {
            let tx = tx.of::<D>();
            ensure!(!has::<D>(&tx)?, "the ledger already has {}", D::NAME);
            condition(&tx)?;
            D::write(&tx, &rows, now)?;
            ensure!(D::read(&tx)? == rows, "the imported {} differ", D::NAME);
            ledger_format::mark_as(&tx, floor, D::FORMAT, writes)
        };
        Ok(Box::new(write) as Write)
    })
}

/// The actors of one domain in the open Home. Set at each opening of one.
pub(in crate::store) struct Commands<T: ?Sized>(std::sync::RwLock<Option<Arc<T>>>);

impl<T: ?Sized> Default for Commands<T> {
    fn default() -> Self {
        Self(std::sync::RwLock::new(None))
    }
}

impl<T: ?Sized> Commands<T> {
    pub(in crate::store) fn set(&self, commands: Arc<T>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = Some(commands);
    }

    /// # Errors
    /// When the Home is not open.
    pub(in crate::store) fn get(&self) -> Result<Arc<T>> {
        let commands = self.0.read().unwrap_or_else(PoisonError::into_inner);
        commands.clone().context("the Home is not open")
    }
}

/// Whether anything asked where a domain is before that was known. It would have
/// got the old rows of the main Store.
#[cfg(any(test, feature = "test-support"))]
#[derive(Default)]
pub(in crate::store) struct Order {
    located: std::sync::atomic::AtomicBool,
    asked_early: std::sync::atomic::AtomicBool,
}

#[cfg(any(test, feature = "test-support"))]
impl Order {
    fn asked(&self) {
        use std::sync::atomic::Ordering::SeqCst;
        if !self.located.load(SeqCst) {
            self.asked_early.store(true, SeqCst);
        }
    }

    pub(in crate::store) fn forget(&self) {
        self.asked_early
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The one place of a process. Every view of its Store shares it.
pub(in crate::store) struct Place<D> {
    source: RwLock<Source>,
    ledger: Opened,
    /// Held while one request looks again, with the time of the next look.
    next_look: Mutex<Option<Instant>>,
    #[cfg(any(test, feature = "test-support"))]
    pub(in crate::store) order: Order,
    domain: std::marker::PhantomData<fn() -> D>,
}

impl<D> Default for Place<D> {
    fn default() -> Self {
        Self {
            source: RwLock::new(Source::Main),
            ledger: Opened::default(),
            next_look: Mutex::new(None),
            #[cfg(any(test, feature = "test-support"))]
            order: Order::default(),
            domain: std::marker::PhantomData,
        }
    }
}

impl<D: Domain> Place<D> {
    /// Where it is, unless it moves just now.
    pub(in crate::store) fn source(&self) -> Option<tokio::sync::RwLockReadGuard<'_, Source>> {
        self.source.try_read().ok()
    }

    /// Store an Object in the open Home. It stays as long as its reference
    /// lives, also before a row holds it.
    pub(in crate::store) async fn stage(&self, bytes: Vec<u8>) -> Result<ObjectRef> {
        let ledger = self.ledger.get().cloned();
        let ledger = ledger.ok_or_else(|| LedgerUnavailable::new::<D>("the Home is not open"))?;
        spawn_blocking(move || ledger.cas().stage(&bytes)).await?
    }

    /// The bytes of an Object that a row of the open Home holds.
    pub(in crate::store) async fn object(&self, digest: &str) -> Result<Vec<u8>> {
        let ledger = self.ledger.get().cloned();
        let ledger = ledger.ok_or_else(|| LedgerUnavailable::new::<D>("the Home is not open"))?;
        let digest = digest.to_owned();
        spawn_blocking(move || ledger.cas().read(&digest)).await?
    }
}

#[derive(Default)]
pub(in crate::store) struct Places {
    pub(super) receipts: Place<ReceiptTables>,
    pub(super) experiments: Place<ExperimentTables>,
    pub(super) holds: Place<super::account_controls::ledger::HoldTables>,
    /// Held by whoever changes a hold in the ledger, and shared by whoever decides by
    /// one, see `account_controls::Deciding`.
    pub(super) hold_changes: tokio::sync::RwLock<()>,
    pub(super) catalog: super::agents::home::place::Catalog,
    pub(super) pins: super::session_pinned_docs::home::PinPlace,
    pub(super) notices: super::notices::start::Notices,
    pub(super) watches: Place<super::notices::watches::WatchTables>,
    pub(super) tasks: Place<super::tasks::TaskTables>,
    pub(super) new_work: Commands<dyn super::notices::new_work::NewWork>,
    pub(super) task_commands: Commands<dyn super::tasks::TaskCommands>,
    pub(super) workflows: Place<super::workflows::ledger::WorkflowTables>,
    pub(super) workflow_commands: Commands<dyn super::workflows::ledger::WorkflowCommands>,
    /// Held during each admission of a child, see `child_capacity`.
    pub(super) admissions: Mutex<()>,
    /// Held while the actors are told of Clears.
    pub(super) clears: Mutex<()>,
    pub(super) calls: super::managed_calls::place::Calls,
    pub(super) sessions: super::session_marks::AtStart,
    pub(super) machines: Place<super::machines::ledger::MachineTables>,
    /// Held during the deletion of a user, and while finishing an earlier one.
    pub(super) deletions: Mutex<()>,
}

pub(in crate::store) struct Stay<'a>(tokio::sync::RwLockReadGuard<'a, Source>);

impl Stay<'_> {
    pub(in crate::store) fn home(&self) -> Option<&Arc<Home>> {
        match &*self.0 {
            Source::Home(home) => Some(home),
            Source::Main | Source::Lost(_) | Source::Unreadable { .. } => None,
        }
    }
}

/// `None` if there is no file. Creates nothing.
pub(in crate::store) fn open_read_only(home: &Path) -> Result<Option<Connection>> {
    let path = home.join("home.sqlite3");
    if !path.try_exists()? {
        return Ok(None);
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_secs(5))?;
    Ok(Some(db))
}

/// What the ledger under `home` says of the domain, through the open one if there is
/// one: whether there is a ledger at all, and then like `says`.
fn look<D: Domain>(home: &Path, ledger: Option<&Ledger>) -> Result<(bool, Option<bool>)> {
    let table = moved_table::<D>();
    if let Some(ledger) = ledger {
        return Ok((true, ledger.read(|db| says(db, &table))?));
    }
    match open_read_only(home)? {
        Some(db) => Ok((true, says(&db, &table)?)),
        None => Ok((false, None)),
    }
}

/// Whether `table`, in which a move leaves its row, has one. `None` if this ledger
/// never had the table. A move installs it before it writes its mark, so a ledger
/// without it is not the one of that move, and says nothing about how it ended.
pub(in crate::store) fn says(db: &Connection, table: &str) -> Result<Option<bool>> {
    let installed: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?)",
        [table],
        |row| row.get(0),
    )?;
    if !installed {
        return Ok(None);
    }
    let query = format!("SELECT EXISTS(SELECT 1 FROM {table})");
    Ok(Some(db.query_row(&query, [], |row| row.get(0))?))
}

/// Why rows are lost whose move began or ended, while `says` answers `None`.
pub(in crate::store) const NO_WITNESS: &str =
    "the Home ledger is gone, or another one is in its place";

/// Before anything of a move happens, also before a guard of the old rows.
///
/// # Errors
/// `rollback_release_unverified` until this release writes the format and the host
/// refuses every release that cannot read it.
pub(in crate::store) fn may_move<D: Domain>(floor: &Path, writes: &[u32]) -> Result<()> {
    ensure!(
        writes.contains(&D::FORMAT) && ledger_format::reader_floor(floor) >= D::FORMAT,
        "rollback_release_unverified"
    );
    Ok(())
}

fn moved_table<D: Domain>() -> String {
    format!("core_{}_moved", D::NAME)
}

/// Whether this ledger has the domain. False too if the tables are missing.
pub(in crate::store) fn has<D: Domain>(db: &Connection) -> Result<bool> {
    Ok(says(db, &moved_table::<D>())? == Some(true))
}

impl Home {
    /// Read committed rows.
    pub(in crate::store) async fn read<D: Domain, T: Send + 'static>(
        self: &Arc<Self>,
        read: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let home = Arc::clone(self);
        spawn_blocking(move || {
            // One transaction, so that several queries see the same commit.
            let checked = |db: &Connection| {
                let tx = db.unchecked_transaction()?;
                ensure!(has::<D>(&tx)?, "{} are not in this ledger", D::NAME);
                read(&tx)
            };
            match home.ledger.get() {
                Some(ledger) => ledger.read(checked),
                None => checked(&open_read_only(&home.path)?.context("the ledger is gone")?),
            }
        })
        .await?
        .map_err(unavailable::<D>)
    }

    /// The bytes of an Object that one of the rows holds.
    pub(in crate::store) async fn object(self: &Arc<Self>, digest: String) -> Result<Vec<u8>> {
        let home = Arc::clone(self);
        spawn_blocking(move || match home.ledger.get() {
            Some(ledger) => ledger.cas().read(&digest),
            None => LocalCas::reader(&home.path).read(&digest),
        })
        .await?
    }

    /// Change rows in one commit.
    pub(in crate::store) async fn write<D: Domain, T: Send + 'static>(
        &self,
        write: impl FnOnce(&CoreTx<'_, D>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let ledger = self
            .ledger
            .get()
            .ok_or_else(|| LedgerUnavailable::new::<D>("the Home is not open"))?;
        ledger
            .core::<D, T>(WriteClass::Control, move |tx| {
                ensure!(has::<D>(tx)?, "{} are not in this ledger", D::NAME);
                write(tx)
            })
            .await
    }
}

/// Ask the ledger if it has the domain, and otherwise the main Store. The place is
/// held meanwhile, so a move waits.
macro_rules! from_place {
    ($store:expr, $tables:ty, $main:expr, $read:expr $(,)?) => {{
        let stay = $store.stay::<$tables>().await?;
        match stay.home() {
            Some(home) => home.read::<$tables, _>($read).await,
            None => $main,
        }
    }};
}
pub(in crate::store) use from_place;

/// Run one query on either kind of main Store.
macro_rules! main {
    ($store:expr, $db:ident, $body:expr) => {
        match &$store.backend {
            StorageBackend::Postgres($db) => $body,
            StorageBackend::Sqlite($db) => $body,
        }
    };
}
pub(in crate::store) use main;

/// True in SQL for the main Store while the receipts are there. The one
/// domain whose statements can carry it, because the marks are in its table.
macro_rules! receipts_here {
    () => {
        "NOT EXISTS(SELECT 1 FROM agent_api_operations WHERE owner_user_id='matrix.moved' \
         AND parent_session_id='' AND operation_id='receipts')"
    };
}
pub(in crate::store) use receipts_here;

impl Store {
    pub(in crate::store) async fn moved_mark<D: Domain>(&self) -> Result<Option<String>> {
        self.mark(D::NAME).await
    }

    pub(in crate::store) async fn mark(&self, name: &str) -> Result<Option<String>> {
        Ok(main!(
            self,
            db,
            sql::query_scalar(
                "SELECT request_hash FROM agent_api_operations \
                 WHERE owner_user_id=$1 AND parent_session_id='' AND operation_id=$2"
            )
            .bind(MARKS)
            .bind(name)
            .fetch_optional(&db.pool)
            .await?
        ))
    }

    pub(in crate::store) async fn set_moved_mark<D: Domain>(
        &self,
        mark: Option<&str>,
    ) -> Result<()> {
        self.set_mark(D::NAME, mark).await
    }

    pub(in crate::store) async fn set_mark(&self, name: &str, mark: Option<&str>) -> Result<()> {
        main!(self, db, {
            if let Some(mark) = mark {
                sql::query(
                    "INSERT INTO agent_api_operations \
                     (owner_user_id,parent_session_id,operation_id,request_hash,created_at_ms) \
                     VALUES ($1,'',$2,$3,0) ON CONFLICT \
                     (owner_user_id,parent_session_id,operation_id) \
                     DO UPDATE SET request_hash=excluded.request_hash",
                )
                .bind(MARKS)
                .bind(name)
                .bind(mark)
                .execute(&db.pool)
                .await?;
            } else {
                sql::query(
                    "DELETE FROM agent_api_operations \
                     WHERE owner_user_id=$1 AND parent_session_id='' AND operation_id=$2",
                )
                .bind(MARKS)
                .bind(name)
                .execute(&db.pool)
                .await?;
            }
        });
        Ok(())
    }

    /// Make the main Store refuse these changes (`INSERT`, `UPDATE`) of `tables`
    /// for as long as the mark of the domain is there. Without a mark this changes nothing.
    /// A deleted session still takes its old rows with it.
    pub(in crate::store) async fn fence_moved<D: Domain>(
        &self,
        tables: &[&str],
        changes: &[&str],
    ) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only a SQLite Store has a ledger")
        };
        for table in tables {
            for change in changes {
                sql::query(&format!(
                    "CREATE TRIGGER IF NOT EXISTS {table}_moved_{} BEFORE {change} ON {table} \
                     WHEN EXISTS(SELECT 1 FROM agent_api_operations \
                         WHERE owner_user_id='{MARKS}' AND parent_session_id='' \
                         AND operation_id='{name}') \
                     BEGIN SELECT RAISE(ABORT,'{name} have moved to the Home ledger'); END",
                    change.to_lowercase(),
                    name = D::NAME
                ))
                .execute(&db.pool)
                .await?;
            }
        }
        Ok(())
    }

    /// The rows of the main Store are the current ones. Asked after a read, it
    /// also covers a move by another process, whose mark comes first.
    pub(in crate::store) async fn still_in_main<D: Domain>(&self) -> Result<()> {
        ensure!(
            self.moved_mark::<D>().await?.is_none(),
            "{} have moved to the Home ledger",
            D::NAME
        );
        Ok(())
    }

    /// The same once a domain was located anywhere but here: the main Store can be a
    /// copy from before the move, without the guard and its mark. The transactions of
    /// other domains see only these. If nobody can tell now, the next look at a ledger
    /// that can be read corrects the mark. `PostgreSQL` never had a move.
    #[cfg(any(test, feature = "test-support"))]
    pub(in crate::store) async fn guard_unless_main<D: Domain>(
        &self,
        tables: &[&str],
    ) -> Result<()> {
        let place = self.place_of::<D>().await;
        if place == DomainPlace::Main {
            return Ok(());
        }
        if matches!(&self.backend, StorageBackend::Sqlite(_)) {
            self.fence_moved::<D>(tables, &["INSERT", "UPDATE", "DELETE"])
                .await?;
        }
        if place == DomainPlace::Unreadable && self.moved_mark::<D>().await?.is_none() {
            self.set_moved_mark::<D>(Some(UNREADABLE)).await?;
        }
        Ok(())
    }

    /// Find out where the domain is, before anything reads it. `home` is the
    /// state directory of the configured Home. What the ledger has can be
    /// read, and written once `connect_domain` has been called.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub(in crate::store) async fn locate_domain<D: Domain>(
        &self,
        home: Option<PathBuf>,
    ) -> Result<()> {
        let mut place = D::place(self).source.write().await;
        *place = self.find_domain::<D>(home).await?;
        #[cfg(any(test, feature = "test-support"))]
        let located = &D::place(self).order.located;
        #[cfg(any(test, feature = "test-support"))]
        located.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Source::Lost(reason) | Source::Unreadable { reason, .. } = &*place {
            tracing::error!(%reason, domain = D::NAME, "a moved domain is unavailable");
        }
        Ok(())
    }

    /// Like `locate_domain`, for a domain that nothing could have moved yet on most
    /// hosts. A ledger that cannot be read says nothing about it then: without a mark,
    /// and while the host still activates releases that cannot read the format, the
    /// rows of the main Store are the only ones.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub(in crate::store) async fn locate_new_domain<D: Domain>(
        &self,
        home: Option<PathBuf>,
        floor: Option<&Path>,
    ) -> Result<()> {
        self.locate_domain::<D>(home).await?;
        let never = floor.is_none_or(|floor| {
            // A damaged record says nothing.
            !ledger_format::floor_recorded(floor)
                || (1..D::FORMAT).contains(&ledger_format::reader_floor(floor))
        });
        let mut place = D::place(self).source.write().await;
        if matches!(&*place, Source::Unreadable { .. })
            && never
            && self.moved_mark::<D>().await?.is_none()
        {
            *place = Source::Main;
        }
        Ok(())
    }

    async fn find_domain<D: Domain>(&self, home: Option<PathBuf>) -> Result<Source> {
        let mark = self.moved_mark::<D>().await?;
        let ledger = &D::place(self).ledger;
        let found = match home.clone() {
            Some(home) => {
                let ledger = ledger.get().cloned();
                spawn_blocking(move || look::<D>(&home, ledger.as_ref())).await?
            }
            None => Ok((false, None)),
        };
        let any_ledger = matches!(&found, Ok((true, _)));
        Ok(match (found.map(|(_, said)| said), mark.as_deref(), home) {
            (Ok(Some(true)), mark, Some(path)) => {
                if mark != Some(MOVED) {
                    self.set_moved_mark::<D>(Some(MOVED)).await?;
                }
                let ledger = Arc::clone(ledger);
                Source::Home(Arc::new(Home { path, ledger }))
            }
            // Also a new installation, which has no ledger yet.
            (Ok(_), None, _) => Source::Main,
            // The move ended before its commit, or the way back after it, and only the
            // ledger of that move can say so. Without a move any ledger is enough.
            (Ok(Some(false)), Some(MOVING), Some(_)) | (Ok(_), Some(UNREADABLE), Some(_))
                if any_ledger =>
            {
                self.set_moved_mark::<D>(None).await?;
                Source::Main
            }
            // Also without a mark: the main Store can be an older copy.
            (Err(error), _, Some(home)) => Source::Unreadable {
                home,
                reason: format!("{error:#}").into(),
            },
            (Ok(None), Some(_), Some(_)) => Source::Lost(NO_WITNESS.into()),
            _ => Source::Lost("no configured Home ledger has them".into()),
        })
    }

    /// Where the domain is, without looking again. Waits for a move.
    pub(in crate::store) async fn place_of<D: Domain>(&self) -> DomainPlace {
        match &*D::place(self).source.read().await {
            Source::Main => DomainPlace::Main,
            Source::Home(_) => DomainPlace::Home,
            Source::Lost(_) => DomainPlace::Lost,
            Source::Unreadable { .. } => DomainPlace::Unreadable,
        }
    }

    /// Where the domain is. Hold it while reading or writing, so that a move
    /// waits for it.
    ///
    /// # Errors
    /// When the domain is lost, and `LedgerUnavailable` while its ledger cannot
    /// be read.
    pub(in crate::store) async fn stay<D: Domain>(&self) -> Result<Stay<'_>> {
        #[cfg(any(test, feature = "test-support"))]
        D::place(self).order.asked();
        let place = &D::place(self).source;
        let mut source = place.read().await;
        if matches!(&*source, Source::Unreadable { .. }) {
            drop(source);
            self.look_again::<D>().await?;
            source = place.read().await;
        }
        match &*source {
            Source::Main | Source::Home(_) => Ok(Stay(source)),
            Source::Lost(reason) => bail!("{} lost: {reason}", D::NAME),
            Source::Unreadable { reason, .. } => Err(LedgerUnavailable {
                domain: D::NAME,
                reason: Arc::clone(reason),
            }
            .into()),
        }
    }

    /// The main Store, for a change of its rows. Those of the ledger are changed by
    /// their actors only, so the change is refused, and does not look like one that
    /// found nothing to do.
    ///
    /// # Errors
    /// When the ledger has the domain, and like `stay`.
    pub(in crate::store) async fn change_in_main<D: Domain>(&self) -> Result<Stay<'_>> {
        let stay = self.stay::<D>().await?;
        ensure!(
            stay.home().is_none(),
            "{} have moved to the Home ledger",
            D::NAME
        );
        Ok(stay)
    }

    /// The main Store, if the domain is there. Unlike `stay` it never asks a
    /// ledger, so only a move can hold it up.
    pub(in crate::store) async fn stay_in_main<D: Domain>(&self) -> Option<Stay<'_>> {
        #[cfg(any(test, feature = "test-support"))]
        D::place(self).order.asked();
        let source = D::place(self).source.read().await;
        matches!(&*source, Source::Main).then(|| Stay(source))
    }

    /// The Hub is restored from now on, so every domain has to be located. This
    /// does not depend on what the restore happens to ask for.
    #[cfg(any(test, feature = "test-support"))]
    pub fn hub_restore_begins(&self) {
        for (_, order) in self.orders() {
            order.asked();
        }
    }

    /// The domains that something asked for, or that the Hub was restored
    /// without, before a start had located them.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn asked_too_early(&self) -> Vec<&'static str> {
        let early = |order: &Order| order.asked_early.load(std::sync::atomic::Ordering::SeqCst);
        let orders = self.orders().into_iter();
        orders
            .filter(|(_, order)| early(order))
            .map(|(name, _)| name)
            .collect()
    }

    #[cfg(any(test, feature = "test-support"))]
    fn orders(&self) -> [(&'static str, &Order); 6] {
        fn of<D: Domain>(store: &Store) -> (&'static str, &Order) {
            (D::NAME, &D::place(store).order)
        }
        [
            of::<ReceiptTables>(self),
            of::<ExperimentTables>(self),
            of::<super::agents::home::rows::CatalogTables>(self),
            of::<super::session_pinned_docs::home::PinTables>(self),
            of::<super::runtime_incidents::SignalTables>(self),
            of::<super::task_notifications::acknowledgements::AcknowledgementTables>(self),
        ]
    }

    /// Whether the ledger has the domain and the Home is open.
    pub(in crate::store) async fn is_open<D: Domain>(&self) -> bool {
        let place = D::place(self);
        matches!(&*place.source.read().await, Source::Home(_)) && place.ledger.get().is_some()
    }

    /// One request at a time looks, and nobody waits for it.
    async fn look_again<D: Domain>(&self) -> Result<()> {
        let place = D::place(self);
        let Ok(mut next) = place.next_look.try_lock() else {
            return Ok(());
        };
        if next.is_some_and(|next| Instant::now() < next) {
            return Ok(());
        }
        let home = match &*place.source.read().await {
            Source::Unreadable { home, .. } => home.clone(),
            _ => return Ok(()),
        };
        let found = self.find_domain::<D>(Some(home)).await;
        *next = Some(Instant::now() + LOOK_AGAIN);
        let found = found?;
        let mut source = place.source.write().await;
        // A file that is missing for a moment is not lost.
        if matches!(&*source, Source::Unreadable { .. }) && !matches!(found, Source::Lost(_)) {
            if matches!(found, Source::Main | Source::Home(_)) {
                tracing::info!(domain = D::NAME, "the ledger can be read again");
            }
            *source = found;
        }
        Ok(())
    }

    /// Give a domain that is in the ledger the open Home.
    ///
    /// # Errors
    /// When its tables cannot be extended, or the ledger cannot be read.
    pub(in crate::store) async fn connect_domain<D: Domain>(&self, ledger: &Ledger) -> Result<()> {
        // First, so that a ledger that can be read again later is complete.
        let _ = D::place(self).ledger.set(ledger.clone());
        if self.stay::<D>().await?.home().is_some() {
            let install = ledger.clone();
            spawn_blocking(move || install.install_core::<D>()).await??;
        }
        Ok(())
    }

    /// Move the domain into the ledger of the open Home. A failure leaves it
    /// in the main Store, and it can be repeated.
    ///
    /// # Errors
    /// `rollback_release_unverified` until this release writes the format and
    /// the host refuses every release that cannot read it.
    pub(in crate::store) async fn move_domain<D: Domain>(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<()> {
        may_move::<D>(floor, writes)?;
        match self.leave::<D>(ledger).await? {
            Some(leaving) => {
                self.move_together(vec![leaving], home, ledger, floor, writes)
                    .await
            }
            None => Ok(()),
        }
    }

    /// Hold the domain for its move. Nothing reads or writes it until its place
    /// is known. `None` if the ledger has it.
    pub(in crate::store) async fn leave<D: Domain>(
        &self,
        ledger: &Ledger,
    ) -> Result<Option<Leaving<'_>>> {
        let place = D::place(self).source.write().await;
        match &*place {
            Source::Main => self.still_in_main::<D>().await?,
            Source::Home(_) => return Ok(None),
            Source::Lost(reason) | Source::Unreadable { reason, .. } => {
                bail!("{} unavailable: {reason}", D::NAME)
            }
        }
        let opened = Arc::clone(&D::place(self).ledger);
        let _ = opened.set(ledger.clone());
        let install = ledger.clone();
        spawn_blocking(move || install.install_core::<D>()).await??;
        Ok(Some(Leaving {
            name: D::NAME,
            place,
            opened,
            has: has::<D>,
            rows: rows_of::<D>,
        }))
    }

    /// Move all of them in one ledger commit. A failure leaves every one in the
    /// main Store.
    pub(in crate::store) async fn move_together(
        &self,
        mut all: Vec<Leaving<'_>>,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<()> {
        let failure = self.import(&all, ledger, floor, writes).await.err();
        let looks: Vec<_> = all.iter().map(|one| one.has).collect();
        let look = ledger.clone();
        let there = spawn_blocking(move || {
            look.read(|db| {
                let there = looks.iter().map(|has| has(db));
                let there = there.collect::<Result<Vec<_>>>()?;
                ensure!(there.iter().all(|one| *one == there[0]), "half a move");
                Ok(there[0])
            })
        });
        match (there.await?, failure) {
            (Ok(true), failure) => {
                if let Some(error) = failure {
                    tracing::warn!(%error, "the domains moved, but the answer was lost");
                }
                for one in &mut all {
                    *one.place = Source::Home(Arc::new(Home {
                        path: home.to_owned(),
                        ledger: Arc::clone(&one.opened),
                    }));
                }
                for one in &all {
                    self.set_mark(one.name, Some(MOVED)).await?;
                }
                Ok(())
            }
            (Ok(false), failure) => {
                for one in &all {
                    self.set_mark(one.name, None).await?;
                }
                Err(failure.context("the move left no trace")?)
            }
            (Err(error), _) => {
                for one in &mut all {
                    *one.place = Source::Unreadable {
                        home: home.to_owned(),
                        reason: format!("{error:#}").into(),
                    };
                }
                Err(error)
            }
        }
    }

    async fn import(
        &self,
        all: &[Leaving<'_>],
        ledger: &Ledger,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<()> {
        // All of them before the first row is read, so that no change of one
        // that is read later says something about one that was read before.
        for one in all {
            self.set_mark(one.name, Some(MOVING)).await?;
        }
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the mark")?;
        let mut rows = Vec::new();
        for one in all {
            rows.push((one.rows)(self).await?);
        }
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("before the ledger commit")?;
        let (floor, now) = (floor.to_owned(), chrono::Utc::now().timestamp_millis());
        ledger
            .core::<Together, _>(WriteClass::Control, move |tx| {
                rows.into_iter()
                    .try_for_each(|write| write(tx, now, &floor, writes))
            })
            .await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the ledger commit")?;
        Ok(())
    }

    /// Move the domain back into the main Store, with everything that was
    /// written meanwhile.
    ///
    /// # Errors
    /// A failure leaves it where the next start finds it.
    pub(in crate::store) async fn return_domain<D: Return>(&self, ledger: &Ledger) -> Result<()> {
        let mut place = D::place(self).source.write().await;
        let home = match &*place {
            Source::Home(home) => home.path.clone(),
            _ => bail!("{} are not in the ledger", D::NAME),
        };
        let look = ledger.clone();
        let rows = spawn_blocking(move || look.read(D::read)).await??;
        // The ledger still has them, so a start before its commit stays there.
        self.set_moved_mark::<D>(Some(MOVING)).await?;
        let failure = self.export_domain::<D>(ledger, rows).await.err();
        let look = ledger.clone();
        match (spawn_blocking(move || look.read(has::<D>)).await?, failure) {
            (Ok(false), _) => {
                self.set_moved_mark::<D>(None).await?;
                *place = Source::Main;
                Ok(())
            }
            (Ok(true), failure) => {
                self.set_moved_mark::<D>(Some(MOVED)).await?;
                Err(failure.context("the domain did not leave the ledger")?)
            }
            (Err(error), _) => {
                *place = Source::Unreadable {
                    home,
                    reason: format!("{error:#}").into(),
                };
                Err(error)
            }
        }
    }

    /// Go on with the rows of the main Store, although the ledger that took
    /// them is not here. Only a person may choose this.
    pub(in crate::store) async fn leave_lost_domain<D: Domain>(&self) -> Result<()> {
        let mut place = D::place(self).source.write().await;
        ensure!(
            matches!(&*place, Source::Lost(_)),
            "{} are not lost",
            D::NAME
        );
        self.set_moved_mark::<D>(None).await?;
        *place = Source::Main;
        Ok(())
    }

    async fn export_domain<D: Return>(&self, ledger: &Ledger, rows: D::Rows) -> Result<()> {
        D::write_main(self, rows.clone()).await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("before the ledger commit")?;
        ledger
            .core::<D, _>(WriteClass::Control, move |tx| {
                ensure!(D::read(tx)? == rows, "the ledger has other {}", D::NAME);
                D::clear(tx)
            })
            .await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the ledger commit")?;
        Ok(())
    }
}

#[cfg(test)]
mod missing_tests;
