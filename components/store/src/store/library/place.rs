//! Where the orders are: in the main Store, or in the Home ledger.
//!
//! The ledger decides. A mark in the main Store keeps the rows left behind
//! from answering again.
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, OnceLock},
    time::Duration,
};

use anyhow::{Context as _, Result, ensure};
use tokio::sync::watch;

use super::{
    StorageBackend, Store,
    documents::Beside,
    rows::{self, Command, Key, LibraryTables, List, Orders, Reply},
    sql,
};
use crate::{
    actor_ledger::{Ledger, WriteClass},
    ledger_format,
    store::{
        ledger_place::{NO_WITNESS, open_read_only, says},
        restore::RestoreIndexRow,
    },
};

/// The reserved owner whose row in `workspace_item_order` is the mark. No user
/// has such an ID. Its value has the form of an order.
const MARK: &str = "matrix.library";
/// The rows are being copied. The ledger tells whether that succeeded.
const MOVING: &str = r#"["moving"]"#;
/// The ledger has the orders.
const MOVED: &str = r#"["moved"]"#;

/// How long a write waits for its commit. The write queue of all sessions
/// waits with it, and an order is not worth more than this.
const PATIENCE: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_secs(5);

type Answer<T> = Pin<Box<dyn Future<Output = Result<T>> + Send>>;

/// The `library` actor of the open Home.
pub trait LibraryCommands: Send + Sync {
    fn command(&self, command: Command) -> Answer<Reply>;
    /// Where the text of a draft goes that a command only names.
    fn drafts(&self) -> Option<Beside> {
        None
    }
    /// Whether the Home has gone for good.
    fn closed(&self) -> bool;
}

type Lists = BTreeMap<Key, Vec<String>>;

#[derive(Default)]
struct State {
    /// The newest value of each list.
    lists: Lists,
    /// The lists whose newest value the ledger does not have yet.
    unsent: BTreeSet<Key>,
    sending: bool,
    /// The last attempt failed, or takes too long to wait for.
    stalled: bool,
}

/// The orders in the ledger.
struct Home {
    commands: OnceLock<Arc<dyn LibraryCommands>>,
    state: parking_lot::Mutex<State>,
    /// Changes after each attempt to store a list.
    progress: watch::Sender<u64>,
}

#[derive(Clone, Default)]
enum Source {
    #[default]
    Main,
    Home(Arc<Home>),
    /// The orders left the main Store, and their ledger is not here.
    Lost(Arc<str>),
}

/// The one place of a process. Every view of its Store shares it.
#[derive(Default)]
pub(in crate::store) struct Place {
    source: tokio::sync::RwLock<Source>,
    /// Folders, places, drafts and Trash.
    pub(super) side: tokio::sync::RwLock<super::side::Side>,
    pub(super) files: OnceLock<(PathBuf, Option<PathBuf>)>,
}

impl Home {
    fn new(lists: Lists) -> Self {
        Self {
            commands: OnceLock::new(),
            state: parking_lot::Mutex::new(State {
                lists,
                ..State::default()
            }),
            progress: watch::Sender::default(),
        }
    }

    fn connect(self: &Arc<Self>, commands: Arc<dyn LibraryCommands>) -> Result<()> {
        ensure!(self.commands.set(commands).is_ok(), "already connected");
        self.send();
        Ok(())
    }

    /// The next list to store. None ends the sender.
    fn next(&self) -> Option<(Key, Vec<String>)> {
        let mut state = self.state.lock();
        let key = state.unsent.first().cloned();
        state.sending = key.is_some();
        let key = key?;
        let keys = state.lists.get(&key).cloned().unwrap_or_default();
        Some((key, keys))
    }

    /// Store the unsent lists, one at a time, until none is left. A newer
    /// value of a list replaces one that has not been sent.
    fn send(self: &Arc<Self>) {
        let Some(commands) = self.commands.get().cloned() else {
            return;
        };
        {
            let mut state = self.state.lock();
            if state.sending || state.unsent.is_empty() {
                return;
            }
            state.sending = true;
        }
        let home = Arc::clone(self);
        tokio::spawn(async move {
            while let Some((key, keys)) = home.next() {
                let command = Command::SetOrder {
                    key: key.clone(),
                    keys: keys.clone(),
                };
                let stored = commands.command(command).await;
                {
                    let mut state = home.state.lock();
                    state.stalled = stored.is_err();
                    if stored.is_ok() && state.lists.get(&key) == Some(&keys) {
                        state.unsent.remove(&key);
                    }
                    state.sending = stored.is_ok() || !commands.closed();
                }
                home.progress.send_modify(|attempts| *attempts += 1);
                if let Err(error) = stored {
                    tracing::warn!(
                        error = format!("{error:#}"),
                        "a sidebar order is not stored yet"
                    );
                    if commands.closed() {
                        return;
                    }
                    tokio::time::sleep(RETRY).await;
                }
            }
        });
    }

    fn put(self: &Arc<Self>, key: Key, keys: &[String]) {
        {
            let mut state = self.state.lock();
            state.lists.insert(key.clone(), keys.to_vec());
            state.unsent.insert(key);
        }
        self.send();
    }

    /// Wait until everything is stored, unless that cannot be soon.
    async fn settle(&self) -> bool {
        let mut progress = self.progress.subscribe();
        let done = progress.wait_for(|_| {
            let state = self.state.lock();
            state.unsent.is_empty() || !state.sending || state.stalled
        });
        let settled = tokio::time::timeout(PATIENCE, done).await.is_ok();
        let mut state = self.state.lock();
        // The next write does not wait for the same attempt again.
        state.stalled |= !settled;
        state.unsent.is_empty()
    }
}

/// What the ledger under `home` says of the orders.
enum Found {
    Here(Lists),
    NotHere,
    /// There is no file, or it is not the ledger of any move: see `says`.
    NoWitness,
}

/// Creates nothing.
fn read(home: &Path) -> Result<Found> {
    let Some(mut db) = open_read_only(home)? else {
        return Ok(Found::NoWitness);
    };
    let tx = db.transaction()?;
    match says(&tx, rows::ORDERS_MOVED)? {
        Some(true) => {}
        Some(false) => return Ok(Found::NotHere),
        None => return Ok(Found::NoWitness),
    }
    let orders = Orders::read(&tx)?.0;
    let decode = |(key, value): (Key, String)| Ok((key, serde_json::from_str(&value)?));
    orders
        .into_iter()
        .map(decode)
        .collect::<Result<_>>()
        .map(Found::Here)
}

async fn read_from(home: &Path) -> Result<Found> {
    let home = home.to_owned();
    tokio::task::spawn_blocking(move || read(&home)).await?
}

macro_rules! main {
    ($store:expr, $db:ident, $body:expr) => {
        match &$store.backend {
            StorageBackend::Postgres($db) => $body,
            StorageBackend::Sqlite($db) => $body,
        }
    };
}

impl Store {
    /// The mixed order of every user. Empty if the orders are unavailable:
    /// the sidebar then shows its default order, and nothing is overwritten.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn load_workspace_orders(&self) -> Result<Vec<(String, Vec<String>)>> {
        match &*self.library.source.read().await {
            Source::Main => {
                let rows = self.main_workspace_orders().await?;
                ensure!(
                    rows.iter().all(|(owner, _)| owner != MARK),
                    "the sidebar orders have moved to the Home ledger"
                );
                rows.into_iter()
                    .map(|(owner, value)| Ok((owner, serde_json::from_str(&value)?)))
                    .collect()
            }
            Source::Home(home) => {
                let state = home.state.lock();
                let lists = state.lists.iter();
                Ok(lists
                    .filter(|(key, _)| key.list == List::Workspace)
                    .map(|(key, keys)| (key.owner.clone(), keys.clone()))
                    .collect())
            }
            Source::Lost(_) => Ok(Vec::new()),
        }
    }

    pub async fn update_workspace_order(&self, owner: &str, order: &[String]) -> Result<()> {
        self.set_order(Key::workspace(owner), order).await
    }

    pub async fn update_session_order(&self, order: &[String]) -> Result<()> {
        self.set_order(Key::sessions(), order).await
    }

    /// In the main Store a failure is an error, and the write queue repeats
    /// the write. An order in the ledger never holds up that queue: it stays
    /// pending here, and a newer one replaces it.
    async fn set_order(&self, key: Key, order: &[String]) -> Result<()> {
        let source = self.library.source.read().await;
        match &*source {
            Source::Main => {
                ensure!(
                    self.orders_mark().await?.is_none(),
                    "the sidebar orders have moved to the Home ledger"
                );
                match key.list {
                    List::Sessions => {
                        dispatch_storage!(self, update_session_order(order))
                    }
                    List::Workspace => {
                        self.set_main_workspace_order(&key.owner, &serde_json::to_string(order)?)
                            .await
                    }
                }
            }
            Source::Home(home) => {
                let home = Arc::clone(home);
                drop(source);
                home.put(key, order);
                home.settle().await;
                Ok(())
            }
            Source::Lost(reason) => {
                tracing::error!(%reason, "a sidebar order was not stored");
                Ok(())
            }
        }
    }

    /// Before the Home closes: wait a little for orders it does not have yet.
    /// True if none is left.
    pub async fn settle_library(&self) -> bool {
        let source = self.library.source.read().await.clone();
        match source {
            Source::Home(home) => home.settle().await,
            Source::Main | Source::Lost(_) => true,
        }
    }

    /// Why the orders cannot be read or stored, if they cannot.
    pub async fn orders_lost(&self) -> Option<Arc<str>> {
        match &*self.library.source.read().await {
            Source::Lost(reason) => Some(Arc::clone(reason)),
            Source::Main | Source::Home(_) => None,
        }
    }

    /// Whether the orders are in the Home ledger.
    pub async fn library_is_home(&self) -> bool {
        matches!(&*self.library.source.read().await, Source::Home(_))
    }

    /// The main Store sorts by its own positions, which do not change any more
    /// once the ledger has the order.
    pub(in crate::store) async fn arrange_sessions(&self, sessions: &mut [RestoreIndexRow]) {
        let source = self.library.source.read().await.clone();
        let order: Vec<String> = match source {
            Source::Main => return,
            Source::Home(home) => {
                let state = home.state.lock();
                state
                    .lists
                    .get(&Key::sessions())
                    .cloned()
                    .unwrap_or_default()
            }
            Source::Lost(_) => Vec::new(),
        };
        let positions: HashMap<&str, usize> = order
            .iter()
            .enumerate()
            .map(|(position, id)| (id.as_str(), position))
            .collect();
        // Sessions that are not in the list come last, oldest first.
        sessions.sort_by_key(|row| {
            let position = positions.get(row.meta.id.as_str()).copied();
            (position.is_none(), position, row.meta.created_at_ms)
        });
    }

    async fn main_workspace_orders(&self) -> Result<Vec<(String, String)>> {
        Ok(main!(
            self,
            db,
            sql::query_as("SELECT owner_user_id,value FROM workspace_item_order")
                .fetch_all(&db.pool)
                .await?
        ))
    }

    async fn set_main_workspace_order(&self, owner: &str, value: &str) -> Result<()> {
        main!(self, db, {
            sql::query(
                "INSERT INTO workspace_item_order (owner_user_id,value) VALUES ($1,$2) \
                 ON CONFLICT(owner_user_id) DO UPDATE SET value=excluded.value",
            )
            .bind(owner)
            .bind(value)
            .execute(&db.pool)
            .await?;
        });
        Ok(())
    }

    async fn orders_mark(&self) -> Result<Option<String>> {
        Ok(main!(
            self,
            db,
            sql::query_scalar("SELECT value FROM workspace_item_order WHERE owner_user_id=$1")
                .bind(MARK)
                .fetch_optional(&db.pool)
                .await?
        ))
    }

    async fn clear_orders_mark(&self) -> Result<()> {
        main!(self, db, {
            sql::query("DELETE FROM workspace_item_order WHERE owner_user_id=$1")
                .bind(MARK)
                .execute(&db.pool)
                .await?;
        });
        Ok(())
    }

    /// The orders of the main Store as a start reads them, unchanged.
    async fn main_orders(&self) -> Result<Orders> {
        let mut rows: Vec<(Key, String)> = self
            .main_workspace_orders()
            .await?
            .into_iter()
            .filter(|(owner, _)| owner != MARK)
            .map(|(owner, value)| (Key::workspace(&owner), value))
            .collect();
        // A session without a position stays without one.
        let sessions: Vec<String> =
            match &self.backend {
                StorageBackend::Postgres(db) => {
                    sql::query_scalar(
                        "SELECT id FROM sessions WHERE deleted_at IS NULL AND position IS NOT NULL \
                     ORDER BY position ASC, created_at ASC",
                    )
                    .fetch_all(&db.pool)
                    .await?
                }
                StorageBackend::Sqlite(db) => sql::query_scalar(
                    "SELECT id FROM sessions WHERE deleted_at_ms IS NULL AND position IS NOT NULL \
                     ORDER BY position ASC, created_at_ms ASC",
                )
                .fetch_all(&db.pool)
                .await?,
            };
        rows.push((Key::sessions(), serde_json::to_string(&sessions)?));
        Ok(Orders::sorted(rows))
    }

    /// Find out where the orders are, before anything reads them. `home` is
    /// the state directory of the configured Home, and `floor` the host's
    /// record of its ledger reader floor.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn locate_library(
        &self,
        home: Option<PathBuf>,
        floor: Option<PathBuf>,
    ) -> Result<()> {
        if let Some(home) = home {
            let _ = self.library.files.set((home, floor));
        }
        self.find_orders().await?;
        let home = self.library.files.get().map(|(home, _)| home.as_path());
        self.find_library(home).await
    }

    async fn find_orders(&self) -> Result<()> {
        let mut place = self.library.source.write().await;
        let mark = self.orders_mark().await?;
        let home = self.library.files.get().map(|(home, _)| home);
        let found = match home {
            Some(home) => read_from(home).await,
            None => Ok(Found::NoWitness),
        };
        *place = match (found, mark.as_deref()) {
            (Ok(Found::Here(lists)), mark) => {
                if mark != Some(MOVED) {
                    self.set_main_workspace_order(MARK, MOVED).await?;
                }
                Source::Home(Arc::new(Home::new(lists)))
            }
            (Ok(Found::NotHere), Some(MOVING)) => {
                // The move ended before its commit. Only its ledger can say so.
                self.clear_orders_mark().await?;
                Source::Main
            }
            (Ok(_), None) => Source::Main,
            (Ok(Found::NoWitness), Some(_)) if home.is_some() => Source::Lost(NO_WITNESS.into()),
            (Ok(_), Some(_)) => Source::Lost("no configured Home ledger has them".into()),
            (Err(error), _) => Source::Lost(format!("{error:#}").into()),
        };
        if let Source::Lost(reason) = &*place {
            tracing::error!(%reason, "the sidebar orders are unavailable");
        }
        Ok(())
    }

    /// Give the Store the `library` actor of the open Home, and move the orders
    /// there once the contents are there, which only a person asks for, and
    /// this release and this host allow it.
    ///
    /// # Errors
    /// When the move fails; it leaves the orders where they were.
    pub async fn connect_library(
        &self,
        ledger: &Ledger,
        commands: Arc<dyn LibraryCommands>,
    ) -> Result<()> {
        let Some((home, floor)) = self.library.files.get() else {
            return Ok(());
        };
        self.open_library(ledger, &commands).await?;
        // The Hub has what the first look found. So lost orders stay lost
        // until the next start: a change of an empty order must not replace
        // one that can be read again.
        let source = self.library.source.read().await.clone();
        match source {
            Source::Main => {}
            Source::Home(home) => {
                let ledger = ledger.clone();
                tokio::task::spawn_blocking(move || ledger.install_core::<LibraryTables>())
                    .await??;
                return home.connect(commands);
            }
            Source::Lost(_) => return Ok(()),
        }
        match floor {
            Some(floor)
                if self.library_place().await == crate::store::DomainPlace::Home
                    && ledger_format::WRITES.contains(&ledger_format::LIBRARY_ORDERS)
                    && ledger_format::reader_floor(floor) >= ledger_format::LIBRARY_ORDERS =>
            {
                self.move_library_as(home, ledger, floor, commands, ledger_format::WRITES)
                    .await
            }
            _ => Ok(()),
        }
    }

    /// The move of a later release, which writes the format.
    ///
    /// # Errors
    /// Like the move at a start.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn move_library_for_test(
        &self,
        ledger: &Ledger,
        floor: &Path,
        commands: Arc<dyn LibraryCommands>,
    ) -> Result<()> {
        let (home, _) = self.library.files.get().context("no Home")?;
        self.move_library_as(
            home,
            ledger,
            floor,
            commands,
            &[ledger_format::LIBRARY_ORDERS],
        )
        .await
    }

    /// Move the orders into the ledger of the open Home. One way; a failure
    /// leaves them in the main Store, and it can be repeated.
    async fn move_library_as(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
        commands: Arc<dyn LibraryCommands>,
        writes: &'static [u32],
    ) -> Result<()> {
        const FORMAT: u32 = ledger_format::LIBRARY_ORDERS;
        ensure!(
            writes.contains(&FORMAT) && ledger_format::reader_floor(floor) >= FORMAT,
            "rollback_release_unverified"
        );
        // No order is written until the place is known.
        let mut place = self.library.source.write().await;
        match &*place {
            Source::Main => {}
            Source::Home(_) => return Ok(()),
            Source::Lost(reason) => anyhow::bail!("sidebar orders unavailable: {reason}"),
        }
        let install = ledger.clone();
        tokio::task::spawn_blocking(move || install.install_core::<LibraryTables>()).await??;
        self.set_main_workspace_order(MARK, MOVING).await?;
        let failure = self.import_orders(ledger, floor, writes).await.err();
        match (read_from(home).await, failure) {
            (Ok(Found::Here(lists)), failure) => {
                if let Some(error) = failure {
                    tracing::warn!(%error, "the sidebar orders moved, but the answer was lost");
                }
                let moved = Arc::new(Home::new(lists));
                moved.connect(commands)?;
                *place = Source::Home(moved);
                self.set_main_workspace_order(MARK, MOVED).await
            }
            (Ok(Found::NotHere), failure) => {
                self.clear_orders_mark().await?;
                Err(failure.context("the move left no trace")?)
            }
            (Ok(Found::NoWitness), _) => {
                *place = Source::Lost(NO_WITNESS.into());
                anyhow::bail!("sidebar orders unavailable: {NO_WITNESS}")
            }
            (Err(error), _) => {
                *place = Source::Lost(format!("{error:#}").into());
                Err(error)
            }
        }
    }

    async fn import_orders(
        &self,
        ledger: &Ledger,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<()> {
        #[cfg(any(test, feature = "test-support"))]
        super::faults::hit("after the mark")?;
        let orders = self.main_orders().await?;
        #[cfg(any(test, feature = "test-support"))]
        super::faults::hit("before the ledger commit")?;
        let (floor, now) = (floor.to_owned(), chrono::Utc::now().timestamp_millis());
        ledger
            .core::<LibraryTables, _>(WriteClass::Control, move |tx| {
                orders.import(tx, now)?;
                ledger_format::mark_as(tx, &floor, ledger_format::LIBRARY_ORDERS, writes)?;
                #[cfg(any(test, feature = "test-support"))]
                super::faults::hit("inside the ledger commit")?;
                Ok(())
            })
            .await?;
        #[cfg(any(test, feature = "test-support"))]
        super::faults::hit("after the ledger commit")?;
        Ok(())
    }
}
