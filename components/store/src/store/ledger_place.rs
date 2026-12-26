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

use anyhow::{Context as _, Result, anyhow, bail, ensure};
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
    file_origin, ledger_format,
};

mod fences;
mod fits;
mod settle;
mod together_back;
pub use settle::Keep;
pub(in crate::store) use settle::Settle;
pub(in crate::store) use together_back::{Back, Table, with};

/// The reserved owner of the marks in `agent_api_operations`, one row for each
/// domain. No user has such an ID.
pub(in crate::store) const MARKS: &str = "matrix.moved";
/// The owner is always `MARKS`: no receipt of an operation is written here.
pub(in crate::store) const PUT_MARK: &str = "INSERT INTO agent_api_operations \
    (owner_user_id,parent_session_id,operation_id,request_hash,created_at_ms) \
    VALUES ($1,'',$2,$3,0) ON CONFLICT (owner_user_id,parent_session_id,operation_id) \
    DO UPDATE SET request_hash=excluded.request_hash";
pub(in crate::store) const DROP_MARK: &str = "DELETE FROM agent_api_operations \
    WHERE owner_user_id=$1 AND parent_session_id='' AND operation_id=$2";
/// The ledger tells whether the move, or the way back, has happened.
pub(in crate::store) const MOVING: &str = "moving";
/// The main Store knows of no move, but a start could not tell. Only a domain with
/// `GUARDED` tables leaves this mark. No ledger takes it back: another one, or an
/// older copy, can also be read. A person does, see `settle`.
pub(in crate::store) const UNREADABLE: &str = "unreadable";
const MOVED: &str = "moved";

/// Checked in the ledger. An error refuses the move.
pub(in crate::store) type Condition = Box<dyn FnOnce(&Connection) -> Result<()> + Send>;

/// A part of the main Store that moves as a whole. `core_<NAME>_moved` has a
/// row exactly while the ledger has it.
pub(in crate::store) trait Domain: CoreTables + Sized {
    const FORMAT: u32;
    /// It can go there and back again and again, so each move there has a generation.
    /// `core_<NAME>_moved` has it as `generation`, and the mark behind a colon. A
    /// ledger with another one than the mark is not the one of the last move.
    const REPEATS: bool = false;
    /// If the ledger has it with another generation than the mark, a person can choose
    /// between the two. The domain then refuses every use by itself.
    const CHOICE: bool = false;
    /// The tables of the main Store that nobody changes once the rows have left, also
    /// not in a transaction of another domain. A start that finds the domain anywhere
    /// but there guards them in the commit that writes the mark.
    const GUARDED: &'static [&'static str] = &[];
    /// Deleting a session takes its rows in the `GUARDED` tables with it, also the old
    /// ones that a move left behind. They are guarded against every other change. The
    /// domain then has to be in `session_lineage::purge_list`.
    const WITH_SESSION: bool = false;
    /// What shows a person how to settle it once its place is in doubt.
    const COMMAND: &'static str = "";
    /// A ledger that was put back from a copy lacks what came after it, which can be a
    /// hold or a revocation. With this, it also puts the domain in doubt, after every
    /// restore: `core_<NAME>_moved` has the last one that somebody has dealt with as
    /// `restored`, an INTEGER that can be NULL.
    const COPY_IN_DOUBT: bool = false;
    /// Those that only move together with it, and itself. See `fit_together`.
    const TOGETHER: &'static [&'static str] = &[];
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
    /// For a domain that `REPEATS`, once the mark keeps deletions away: the main Store
    /// still has these rows.
    fn check_main(store: &Store, rows: Self::Rows) -> impl Future<Output = Result<()>> + Send {
        async move {
            let stored = Self::read_main(store).await?;
            ensure!(stored == rows, "the returned {} differ", Self::NAME);
            Ok(())
        }
    }
    /// Remove every row, and the one in `core_<NAME>_moved`.
    fn clear(tx: &CoreTx<'_, Self>) -> Result<()>;
    /// The same after a person has chosen the rows of the main Store, with everything
    /// that the ledger still wanted to do for its own.
    fn clear_refused(tx: &CoreTx<'_, Self>) -> Result<()> {
        Self::clear(tx)
    }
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
    /// Of the move that brought the domain here, if the domain has them.
    generation: Option<String>,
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

/// The last move that began for each domain, written before its mark in the main Store.
/// So a ledger that has no rows can say that it is the one of that move, and not an
/// older copy.
struct Begun;

impl CoreTables for Begun {
    const NAME: &'static str = "begun";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_begun_moves(
            domain TEXT PRIMARY KEY,
            generation TEXT NOT NULL
        ) STRICT;
    "];
}

/// Whether `generation` is the last move that began in this ledger.
fn has_begun(db: &Connection, name: &str, generation: &str) -> Result<bool> {
    if says(db, "core_begun_moves")? != Some(true) {
        return Ok(false);
    }
    let query = "SELECT EXISTS(SELECT 1 FROM core_begun_moves WHERE domain=? AND generation=?)";
    Ok(db.query_row(query, [name, generation], |row| row.get(0))?)
}

/// Write the rows of one domain in the commit of all, and compare them.
type Write = Box<
    dyn FnOnce(&CoreTx<'_, Together>, i64, &Path, &'static [u32]) -> Result<()> + Send + 'static,
>;
type Read<'a> = Pin<Box<dyn Future<Output = Result<Write>> + Send + 'a>>;

/// What has to hold about both places together, once no row of the main Store changes
/// any more. The first part asks the main Store, and the second one the ledger, in the
/// commit itself and with the new rows.
pub(in crate::store) struct LastLook<'a> {
    pub main: Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>,
    pub ledger: Condition,
}

/// A domain on its way into the ledger. Nobody else reads or writes it.
pub(in crate::store) struct Leaving<'a> {
    name: &'static str,
    place: RwLockWriteGuard<'a, Source>,
    opened: Opened,
    repeats: bool,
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
            deal_with_restores::<D>(&tx)?;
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
    /// Where a start has looked for the ledger.
    looked: std::sync::Mutex<Option<PathBuf>>,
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
            looked: std::sync::Mutex::new(None),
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

    fn look_there(&self, home: Option<PathBuf>) {
        *self.looked.lock().unwrap_or_else(PoisonError::into_inner) = home;
    }

    fn looked(&self) -> Option<PathBuf> {
        let looked = self.looked.lock();
        looked.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The open Home, once there is one.
    pub(in crate::store) fn opened(&self) -> Option<Ledger> {
        self.ledger.get().cloned()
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
    pub(super) supply: Place<super::supply::home::Supply>,
    pub(super) portolan: Place<super::supply::home::Portolan>,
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
    #[cfg(test)]
    pub(super) model: Place<model_tests::ModelTables>,
    /// Held during the deletion of a user, and while finishing an earlier one.
    pub(super) deletions: Mutex<()>,
    /// What a later release may write, in a test.
    #[cfg(any(test, feature = "test-support"))]
    later: OnceLock<&'static [u32]>,
}

impl Places {
    /// The formats that this release may put in use.
    #[cfg(any(test, feature = "test-support"))]
    pub(in crate::store) fn writes(&self) -> &'static [u32] {
        self.later.get().copied().unwrap_or(ledger_format::WRITES)
    }

    #[cfg(not(any(test, feature = "test-support")))]
    #[expect(clippy::unused_self, reason = "a test asks a later release")]
    pub(in crate::store) const fn writes(&self) -> &'static [u32] {
        ledger_format::WRITES
    }

    /// Go on as the first release that writes the work into the ledger.
    #[cfg(any(test, feature = "test-support"))]
    pub(in crate::store) fn write_work(&self) {
        let _ = self.later.set(ledger_format::NOTICE_WRITERS);
    }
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

/// What a ledger says of a domain, if a move ever prepared it.
enum Found {
    Empty,
    /// With the generation of the move, if the domain has them.
    Here(Option<String>),
    /// The same in a copy that was put back, see `COPY_IN_DOUBT`.
    Copy,
}

/// What the ledger under `home` says of the domain, through the open one if there is
/// one. `None` without a file, and like `says`.
fn look<D: Domain>(home: &Path, ledger: Option<&Ledger>) -> Result<Option<Found>> {
    let found = |db: &Connection| {
        Ok(match says(db, &moved_table(D::NAME))? {
            None => None,
            Some(false) => Some(Found::Empty),
            Some(true) if !D::REPEATS => Some(Found::Here(None)),
            Some(true) => {
                if D::COPY_IN_DOUBT && is_copy::<D>(db, home)? {
                    return Ok(Some(Found::Copy));
                }
                Some(Found::Here(Some(generation(db, D::NAME)?)))
            }
        })
    };
    match ledger {
        Some(ledger) => ledger.read(found),
        None => open_read_only(home)?.map_or(Ok(None), |db| found(&db)),
    }
}

/// The generation of the move that brought the domain here.
fn generation(db: &Connection, name: &str) -> Result<String> {
    let query = format!("SELECT generation FROM {}", moved_table(name));
    Ok(db.query_row(&query, [], |row| row.get(0))?)
}

/// Whether the ledger in `home` was put back since somebody has looked at its rows.
fn is_copy<D: Domain>(db: &Connection, home: &Path) -> Result<bool> {
    let query = format!("SELECT restored FROM {}", moved_table(D::NAME));
    let dealt_with = db.query_row(&query, [], |row| row.get(0))?;
    file_origin::ledger_restored_since(db, home, dealt_with)
}

/// The rows are right for this ledger as it is now.
fn deal_with_restores<D: Domain>(tx: &CoreTx<'_, D>) -> Result<()> {
    if D::COPY_IN_DOUBT {
        let query = format!("UPDATE {} SET restored=?", moved_table(D::NAME));
        tx.execute(&query, [file_origin::recorded_restore(tx)?])?;
    }
    Ok(())
}

/// A mark with the generation of its move. A query over the marks has to compare only
/// what is before the colon.
fn move_mark(step: &str, generation: &str) -> String {
    format!("{step}:{generation}")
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

/// Why the rows of a domain with generations are lost, although a ledger has some.
const ANOTHER_MOVE: &str = "the Home ledger is not the one of the last move";
const OLDER_COPY: &str = "the Home ledger was put back from a copy, and may lack later changes";
/// Why they stay closed after a ledger could not be read, whatever is found since.
const NOT_PROVEN: &str = "the Home ledger could not be read once, and nothing shows since \
     that no move took place";
/// Why they are unavailable until the next start, which finds out where they are.
const NOT_NOTED: &str = "a move has ended and could not be noted; the next start does that";

/// Behind the generation in a mark `moving`: a person chose the rows of the main Store,
/// and the ledger has not agreed yet. It is not the mark of the ledger's rows, so a
/// start asks again.
const CHOSEN: &str = ":main";

fn moved_table(name: &str) -> String {
    format!("core_{name}_moved")
}

/// Whether this ledger has the domain. False too if the tables are missing.
pub(in crate::store) fn has<D: Domain>(db: &Connection) -> Result<bool> {
    Ok(says(db, &moved_table(D::NAME))? == Some(true))
}

/// This ledger has the domain, and from the move that this process knows. Asked in each
/// transaction, because another file can be in the place of the ledger.
fn check<D: Domain>(db: &Connection, expected: Option<&str>) -> Result<()> {
    ensure!(has::<D>(db)?, "{} are not in this ledger", D::NAME);
    if let Some(expected) = expected {
        let there = generation(db, D::NAME)?;
        ensure!(there == expected, "{} lost: {ANOTHER_MOVE}", D::NAME);
    }
    Ok(())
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
                check::<D>(&tx, home.generation.as_deref())?;
                read(&tx)
            };
            if let Some(ledger) = home.ledger.get() {
                return ledger.read(checked);
            }
            let db = open_read_only(&home.path)?.context("the ledger is gone")?;
            // Until the Home is open, each read can find another file.
            let copy = D::COPY_IN_DOUBT && has::<D>(&db)? && is_copy::<D>(&db, &home.path)?;
            ensure!(!copy, "{} lost: {OLDER_COPY}", D::NAME);
            checked(&db)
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
        let expected = self.generation.clone();
        ledger
            .core::<D, T>(WriteClass::Control, move |tx| {
                check::<D>(tx, expected.as_deref())?;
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
                sql::query(PUT_MARK)
                    .bind(MARKS)
                    .bind(name)
                    .bind(mark)
                    .execute(&db.pool)
                    .await?;
            } else {
                sql::query(DROP_MARK)
                    .bind(MARKS)
                    .bind(name)
                    .execute(&db.pool)
                    .await?;
            }
        });
        Ok(())
    }

    /// Mark all of them in one commit, or none.
    async fn set_marks(&self, names: &[&str], mark: Option<&str>) -> Result<()> {
        macro_rules! set {
            ($tx:expr) => {{
                let mut tx = $tx;
                for name in names {
                    if let Some(mark) = mark {
                        let query = sql::query(PUT_MARK).bind(MARKS).bind(*name).bind(mark);
                        query.execute(&mut *tx).await?;
                    } else {
                        let query = sql::query(DROP_MARK).bind(MARKS).bind(*name);
                        query.execute(&mut *tx).await?;
                    }
                    #[cfg(any(test, feature = "test-support"))]
                    faults::hit(if mark.is_some_and(|mark| mark.starts_with(MOVING)) {
                        "between the first marks"
                    } else {
                        "between the last marks"
                    })?;
                }
                sql::commit(tx).await?;
            }};
        }
        match &self.backend {
            StorageBackend::Postgres(db) => set!(sql::begin(&db.pool).await?),
            StorageBackend::Sqlite(db) => {
                set!(sql::immediate(&db.pool, "ledger_place::set_marks").await?);
            }
        }
        Ok(())
    }

    /// Note how a move of them ended. If that fails, this process may use none of them:
    /// their place here is still the one from before the move.
    async fn note_end(&self, names: &[&str], mark: Option<&str>) -> Result<()> {
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("before the end is noted")?;
        self.set_marks(names, mark).await.context(NOT_NOTED)?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the end is noted")?;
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
        self.locate::<D>(home, false).await
    }

    /// `never` says that the host has not run a release that could move the domain.
    async fn locate<D: Domain>(&self, home: Option<PathBuf>, never: bool) -> Result<()> {
        let mut place = D::place(self).source.write().await;
        D::place(self).look_there(home.clone());
        *place = self.find_domain::<D>(home, never).await?;
        #[cfg(any(test, feature = "test-support"))]
        let located = &D::place(self).order.located;
        #[cfg(any(test, feature = "test-support"))]
        located.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Source::Lost(reason) | Source::Unreadable { reason, .. } = &*place {
            tracing::error!(
                %reason,
                domain = D::NAME,
                command = D::COMMAND,
                "a moved domain is unavailable"
            );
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
        let never = floor.is_none_or(|floor| {
            // A damaged record says nothing.
            !ledger_format::floor_recorded(floor)
                || (1..D::FORMAT).contains(&ledger_format::reader_floor(floor))
        });
        self.locate::<D>(home, never).await
    }

    async fn find_domain<D: Domain>(&self, home: Option<PathBuf>, never: bool) -> Result<Source> {
        let mark = self.moved_mark::<D>().await?;
        let ledger = &D::place(self).ledger;
        let found = match home.clone() {
            Some(home) => {
                let ledger = ledger.get().cloned();
                spawn_blocking(move || look::<D>(&home, ledger.as_ref())).await?
            }
            None => Ok(None),
        };
        let known = mark.as_deref().and_then(|mark| mark.split_once(':'));
        let step = known.map_or(mark.as_deref(), |(step, _)| Some(step));
        let source = match (found, step, home) {
            (Ok(Some(Found::Copy)), _, _) => Source::Lost(OLDER_COPY.into()),
            // An older copy of either store. Neither has all the rows.
            (Ok(Some(Found::Here(Some(there)))), _, Some(path))
                if known.is_none_or(|(_, here)| here != there) =>
            {
                if D::CHOICE {
                    // Its mark stays, so that each start asks for the choice again.
                    Source::Home(Arc::new(Home {
                        path,
                        ledger: Arc::clone(ledger),
                        generation: Some(there),
                    }))
                } else {
                    Source::Lost(ANOTHER_MOVE.into())
                }
            }
            (Ok(Some(Found::Here(there))), step, Some(path)) => {
                if step != Some(MOVED) {
                    let mark = there.as_deref().map(|there| move_mark(MOVED, there));
                    let mark = mark.as_deref().unwrap_or(MOVED);
                    self.note_found::<D>(mark).await?;
                }
                Source::Home(Arc::new(Home {
                    path,
                    ledger: Arc::clone(ledger),
                    generation: there,
                }))
            }
            // Also a new installation, which has no ledger yet.
            (Ok(_), None, _) => Source::Main,
            (Err(_), None, Some(_)) if never => Source::Main,
            (Ok(Some(Found::Empty)), Some(MOVING), Some(home)) => {
                // The move ended before its commit, or the way back after it. Only
                // the ledger of that move can say so.
                if D::REPEATS && !self.began_here::<D>(home, known).await? {
                    Source::Lost(ANOTHER_MOVE.into())
                } else {
                    self.set_moved_mark::<D>(None).await?;
                    Source::Main
                }
            }
            // Also without a mark: the main Store can be an older copy.
            (Err(error), _, Some(home)) => Source::Unreadable {
                home,
                reason: format!("{error:#}").into(),
            },
            (_, Some(UNREADABLE), _) => Source::Lost(NOT_PROVEN.into()),
            (Ok(None), Some(_), Some(_)) => Source::Lost(NO_WITNESS.into()),
            _ => Source::Lost("no configured Home ledger has them".into()),
        };
        // The main Store is a copy without the mark, or nobody can tell.
        if step.is_none() && !D::GUARDED.is_empty() && !matches!(source, Source::Main) {
            self.note_found::<D>(UNREADABLE).await?;
        }
        Ok(source)
    }

    /// Whether this ledger, which has no rows, is the one of the move in the mark.
    async fn began_here<D: Domain>(
        &self,
        home: PathBuf,
        known: Option<(&str, &str)>,
    ) -> Result<bool> {
        let Some((_, generation)) = known else {
            return Ok(false);
        };
        let generation = generation.strip_suffix(CHOSEN).unwrap_or(generation);
        let generation = generation.to_owned();
        let ledger = D::place(self).ledger.get().cloned();
        let ask = move |db: &Connection| has_begun(db, D::NAME, &generation);
        spawn_blocking(move || match ledger {
            Some(ledger) => ledger.read(ask),
            None => open_read_only(&home)?.map_or(Ok(false), |db| ask(&db)),
        })
        .await?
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

    /// Whether it can be read. Reads every row of the ledger, and looks again at one that
    /// could not be read. One that fails now is `Unreadable` from here on, so requests
    /// look again, and a person can choose. Waits for a move.
    pub(in crate::store) async fn is_available<D: Domain>(&self) -> bool {
        let home = match self.stay::<D>().await {
            Ok(stay) => stay.home().cloned(),
            Err(_) => return false,
        };
        let Some(home) = home else {
            return true;
        };
        let read = home.read::<D, _>(|db| D::read(db).map(drop));
        let Err(error) = read.await else {
            return true;
        };
        let mut source = D::place(self).source.write().await;
        if matches!(&*source, Source::Home(now) if Arc::ptr_eq(now, &home)) {
            let reason = format!("{error:#}");
            tracing::error!(reason, domain = D::NAME, "a moved domain is unavailable");
            *source = Source::Unreadable {
                home: home.path.clone(),
                reason: reason.into(),
            };
        }
        matches!(&*source, Source::Main | Source::Home(_))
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
        if !D::TOGETHER.is_empty() {
            let ledger = place.opened();
            let fits = self.fit_together(D::TOGETHER, Some(home.clone()), ledger);
            if let Some(reason) = fits.await? {
                *next = Some(Instant::now() + LOOK_AGAIN);
                // A file that is missing for a moment is not lost.
                if reason != NO_WITNESS {
                    self.close_domain::<D>(reason).await;
                }
                return Ok(());
            }
        }
        let found = self.find_domain::<D>(Some(home), false).await;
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
        let home = self.stay::<D>().await?.home().cloned();
        if let Some(home) = home {
            let look = ledger.clone();
            let opened = spawn_blocking(move || {
                look.read(|db| {
                    check::<D>(db, home.generation.as_deref())?;
                    Ok(D::COPY_IN_DOUBT && is_copy::<D>(db, &home.path)?)
                })
            });
            // Another file than the one that `locate_domain` has read.
            let (reason, error) = match opened.await? {
                Ok(false) => (None, None),
                Ok(true) => (Some(OLDER_COPY), None),
                Err(error) => (Some(ANOTHER_MOVE), Some(error)),
            };
            if let Some(reason) = reason {
                self.close_domain::<D>(reason).await;
                return Err(error.unwrap_or_else(|| anyhow!("{} lost: {reason}", D::NAME)));
            }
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
                self.move_together(vec![leaving], home, ledger, floor, writes, None)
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
            repeats: D::REPEATS,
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
        last: Option<LastLook<'_>>,
    ) -> Result<()> {
        let repeats = all.iter().all(|one| one.repeats);
        let names: Vec<_> = all.iter().map(|one| one.name).collect();
        let generation = repeats.then(|| uuid::Uuid::new_v4().simple().to_string());
        let import = self.import(&all, ledger, (floor, writes), last, generation.clone());
        let failure = import.await.err();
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
        let there = match there.await {
            // The look itself broke off, so nobody knows.
            Err(error) if repeats => Err(error.into()),
            there => there?,
        };
        if let (Some(generation), Ok(there)) = (&generation, &there) {
            let mark = there.then(|| move_mark(MOVED, generation));
            if let Err(error) = self.note_end(&names, mark.as_deref()).await {
                for one in &mut all {
                    *one.place = Source::Lost(NOT_NOTED.into());
                }
                return Err(error);
            }
        }
        match (there, failure) {
            (Ok(true), failure) => {
                if let Some(error) = failure {
                    tracing::warn!(%error, "the domains moved, but the answer was lost");
                }
                for one in &mut all {
                    *one.place = Source::Home(Arc::new(Home {
                        path: home.to_owned(),
                        ledger: Arc::clone(&one.opened),
                        generation: generation.clone(),
                    }));
                }
                if !repeats {
                    for one in &all {
                        self.set_mark(one.name, Some(MOVED)).await?;
                    }
                }
                Ok(())
            }
            (Ok(false), failure) => {
                if !repeats {
                    for one in &all {
                        self.set_mark(one.name, None).await?;
                    }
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
        (floor, writes): (&Path, &'static [u32]),
        last: Option<LastLook<'_>>,
        generation: Option<String>,
    ) -> Result<()> {
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("before the mark")?;
        let names: Vec<_> = all.iter().map(|one| one.name).collect();
        // All of them before the first row is read, so that no change of one
        // that is read later says something about one that was read before.
        if let Some(generation) = &generation {
            let (begun, of) = (generation.clone(), names.clone());
            let install = ledger.clone();
            spawn_blocking(move || install.install_core::<Begun>()).await??;
            ledger
                .core::<Begun, _>(WriteClass::Control, move |tx| {
                    for name in of {
                        tx.execute(
                            "INSERT INTO core_begun_moves VALUES(?,?)
                             ON CONFLICT(domain) DO UPDATE SET generation=excluded.generation",
                            [name, &*begun],
                        )?;
                    }
                    Ok(())
                })
                .await?;
            self.set_marks(&names, Some(&move_mark(MOVING, generation)))
                .await?;
        } else {
            for name in &names {
                self.set_mark(name, Some(MOVING)).await?;
            }
        }
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the mark")?;
        let mut condition = None;
        if let Some(last) = last {
            last.main.await?;
            condition = Some(last.ledger);
        }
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
                    .try_for_each(|write| write(tx, now, &floor, writes))?;
                if let Some(generation) = generation {
                    for name in names {
                        let query = format!("UPDATE {} SET generation=?", moved_table(name));
                        tx.execute(&query, [&generation])?;
                    }
                }
                condition.map_or(Ok(()), |condition| condition(tx))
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
        self.leave_ledger::<D>(ledger, false).await
    }

    /// Go on with the rows of the main Store, which a person has chosen, although the
    /// ledger has others. Until the ledger agrees nothing is chosen: a start asks again,
    /// and the ledger still has all of its own.
    ///
    /// # Errors
    /// Like `return_domain`.
    pub(in crate::store) async fn refuse_ledger<D: Return>(&self, ledger: &Ledger) -> Result<()> {
        ensure!(D::REPEATS && D::CHOICE, "{} have no choice", D::NAME);
        self.leave_ledger::<D>(ledger, true).await
    }

    async fn leave_ledger<D: Return>(&self, ledger: &Ledger, chosen: bool) -> Result<()> {
        let mut place = D::place(self).source.write().await;
        let before = self.moved_mark::<D>().await?;
        let home = match &*place {
            Source::Home(home) => home.path.clone(),
            _ => bail!("{} are not in the ledger", D::NAME),
        };
        let look = ledger.clone();
        let (rows, came) = spawn_blocking(move || {
            look.read(|db| {
                let came = D::REPEATS.then(|| generation(db, D::NAME)).transpose()?;
                Ok((D::read(db)?, came))
            })
        })
        .await??;
        if came.is_none() {
            // The ledger still has them, so a start before its commit stays there.
            self.set_moved_mark::<D>(Some(MOVING)).await?;
        }
        let export = self.export_domain::<D>(ledger, rows, came.as_deref(), chosen);
        let failure = export.await.err();
        let look = ledger.clone();
        let there = spawn_blocking(move || look.read(has::<D>)).await;
        let there = there.map_err(anyhow::Error::from).flatten();
        if let (Some(came), Ok(there)) = (&came, &there) {
            let mark = match there {
                false => None,
                // The two still do not belong together.
                true if chosen => before,
                true => Some(move_mark(MOVED, came)),
            };
            if let Err(error) = self.note_end(&[D::NAME], mark.as_deref()).await {
                *place = Source::Lost(NOT_NOTED.into());
                return Err(error);
            }
        }
        match (there, failure) {
            (Ok(false), _) => {
                if came.is_none() {
                    self.set_moved_mark::<D>(None).await?;
                }
                *place = Source::Main;
                Ok(())
            }
            (Ok(true), failure) => {
                if came.is_none() {
                    self.set_moved_mark::<D>(Some(MOVED)).await?;
                }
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

    /// Whether the mark is that of the move which brought the domain into this ledger.
    pub(in crate::store) async fn is_of_last_move<D: Domain>(
        &self,
        home: &Arc<Home>,
    ) -> Result<bool> {
        let there = home.read::<D, _>(|db| generation(db, D::NAME)).await?;
        let mark = self.moved_mark::<D>().await?;
        let here = mark.as_deref().and_then(|mark| mark.split_once(':'));
        Ok(here.is_some_and(|(_, here)| here == there))
    }

    /// Go on with the rows of this ledger, although the mark is that of another move.
    /// Only a person may choose this.
    pub(in crate::store) async fn take_generation<D: Domain>(
        &self,
        home: &Arc<Home>,
    ) -> Result<()> {
        let there = home.read::<D, _>(|db| generation(db, D::NAME)).await?;
        let mark = move_mark(MOVED, &there);
        self.set_moved_mark::<D>(Some(&mark)).await
    }

    /// Go on with the rows of the main Store, although the ledger that took
    /// them is not here. Only a person may choose this.
    pub(in crate::store) async fn leave_lost_domain<D: Domain>(&self) -> Result<()> {
        let mut place = D::place(self).source.write().await;
        match &*place {
            // The ledger may have them, and the next start finds out.
            Source::Lost(reason) if &**reason == NOT_NOTED => bail!(NOT_NOTED),
            Source::Lost(_) => {}
            _ => bail!("{} are not lost", D::NAME),
        }
        self.set_moved_mark::<D>(None).await?;
        *place = Source::Main;
        Ok(())
    }

    async fn export_domain<D: Return>(
        &self,
        ledger: &Ledger,
        rows: D::Rows,
        came: Option<&str>,
        chosen: bool,
    ) -> Result<()> {
        D::write_main(self, rows.clone()).await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the main commit")?;
        if let Some(came) = came {
            // Only now, because this mark refuses each change, also those of
            // `write_main`. What was changed between the two is found here.
            let mut mark = move_mark(MOVING, came);
            if chosen {
                mark.push_str(CHOSEN);
            }
            self.set_marks(&[D::NAME], Some(&mark)).await?;
            D::check_main(self, rows.clone()).await?;
        }
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("before the ledger commit")?;
        ledger
            .core::<D, _>(WriteClass::Control, move |tx| {
                ensure!(D::read(tx)? == rows, "the ledger has other {}", D::NAME);
                if chosen {
                    D::clear_refused(tx)
                } else {
                    D::clear(tx)
                }
            })
            .await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the ledger commit")?;
        Ok(())
    }
}

#[cfg(test)]
pub(in crate::store) mod choice_tests;
#[cfg(test)]
mod missing_tests;
#[cfg(test)]
pub(in crate::store) mod model_tests;
