//! Which side has the folders, places, drafts and Trash of the library: the
//! main Store, or the Home ledger. The orders have a place of their own.
//!
//! Every function of the [`Store`] for these rows asks here first. The answer
//! comes from the mark in the main Store and from the ledger together, so that
//! rows a move left behind never answer again.
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::Duration,
};

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{Connection, OpenFlags};
use tokio::task::spawn_blocking;

use super::{
    LibraryCommands, StorageBackend, Store,
    documents::{Draft, Named},
    fence::Fence,
    folders,
    marks::Corrected,
    rows::{Command, LibraryTables, Reply},
};
use crate::{
    actor_ledger::Ledger, ledger_format, session_folders::SessionFolder,
    store::restore::RestoreIndexRow,
};

/// The name of the mark that a move has begun. It is there from before the
/// fence until the end, so a start can tell a move that did not happen from a
/// ledger that is gone.
const NAME: &str = "library";
const MOVING: &str = "moving";

/// The library in the ledger.
pub struct HomeLibrary {
    path: PathBuf,
    /// Until the Home is open, the rows can only be read.
    open: OnceLock<(Ledger, Arc<dyn LibraryCommands>)>,
    /// Held while this process decides an Agent whose folders are held.
    pub(super) live: Arc<tokio::sync::Mutex<()>>,
    /// What the ledger still has to store of a correction. Held while a mark
    /// changes on both sides.
    pub(super) corrected: Arc<tokio::sync::Mutex<Corrected>>,
}

#[derive(Clone, Default)]
pub enum Side {
    #[default]
    Main,
    /// The main Store has it again, but the ledger is not cleared yet. The rows
    /// can be read; a change now would look like a failed way back.
    Returning,
    Home(Arc<HomeLibrary>),
    /// It is in a ledger that is not here or cannot be read. Nothing is guessed.
    Lost(Arc<str>),
}

/// Folders, drafts and Trash cannot be read or changed now.
#[derive(Debug)]
pub struct LibraryUnavailable(Arc<str>);

impl LibraryUnavailable {
    pub(super) const fn new(reason: Arc<str>) -> Self {
        Self(reason)
    }
}

impl std::fmt::Display for LibraryUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "folders and drafts unavailable: {}", self.0)
    }
}

impl std::error::Error for LibraryUnavailable {}

/// Whether this ledger has the library. False too if the tables are missing.
fn has(db: &Connection) -> Result<bool> {
    let installed: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema
             WHERE type='table' AND name='core_library_drafts_moved')",
        [],
        |row| row.get(0),
    )?;
    Ok(installed
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM core_library_drafts_moved)",
            [],
            |row| row.get(0),
        )?)
}

fn open_read_only(home: &Path) -> Result<Option<Connection>> {
    let path = home.join("home.sqlite3");
    if !path.try_exists()? {
        return Ok(None);
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_secs(5))?;
    Ok(Some(db))
}

impl HomeLibrary {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            open: OnceLock::new(),
            live: Arc::default(),
            corrected: Arc::default(),
        }
    }

    /// Read committed rows, all of the same commit.
    ///
    /// # Errors
    /// When the ledger cannot be read, or does not have the library.
    pub async fn read<T: Send + 'static>(
        self: &Arc<Self>,
        read: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let home = Arc::clone(self);
        spawn_blocking(move || {
            let checked = |db: &Connection| {
                let tx = db.unchecked_transaction()?;
                ensure!(has(&tx)?, "the library is not in this ledger");
                read(&tx)
            };
            match home.open.get() {
                Some((ledger, _)) => ledger.read(checked),
                None => checked(&open_read_only(&home.path)?.context("the ledger is gone")?),
            }
        })
        .await?
    }

    /// Whether the Home has gone for good. The next start ends what is open.
    pub(super) fn closed(&self) -> bool {
        self.open
            .get()
            .is_none_or(|(_, commands)| commands.closed())
    }

    /// Ask the actor for a change.
    ///
    /// # Errors
    /// `folders::Refused` if it is not possible now, and when the Home is not
    /// open.
    pub async fn command(&self, command: Command) -> Result<Reply> {
        self.commands()?.command(command).await
    }

    /// Ask for a change of a draft. Its text goes beside the command and lives
    /// until the answer.
    ///
    /// # Errors
    /// Like [`Self::command`].
    pub async fn with_draft(
        &self,
        draft: Draft,
        command: impl FnOnce(Named) -> Command,
    ) -> Result<Reply> {
        let commands = self.commands()?;
        let beside = commands.drafts().context("the Home has closed")?;
        let (named, _kept) = beside.put(draft)?;
        commands.command(command(named)).await
    }

    fn commands(&self) -> Result<&Arc<dyn LibraryCommands>> {
        match self.open.get() {
            Some((_, commands)) => Ok(commands),
            None => bail!(LibraryUnavailable("the Home is not open".into())),
        }
    }
}

macro_rules! main {
    ($store:expr, $db:ident, $body:expr) => {
        match &$store.backend {
            StorageBackend::Postgres($db) => $body,
            StorageBackend::Sqlite($db) => $body,
        }
    };
}

impl Side {
    /// `None` while the main Store answers.
    ///
    /// # Errors
    /// [`LibraryUnavailable`] if neither side does.
    pub fn home(self) -> Result<Option<Arc<HomeLibrary>>> {
        match self {
            Self::Main | Self::Returning => Ok(None),
            Self::Home(home) => Ok(Some(home)),
            Self::Lost(reason) => bail!(LibraryUnavailable(reason)),
        }
    }
}

impl Store {
    /// Where to read. `None` is the main Store.
    ///
    /// # Errors
    /// [`LibraryUnavailable`] if neither side can answer.
    pub async fn library_home(&self) -> Result<Option<Arc<HomeLibrary>>> {
        self.library.side.read().await.clone().home()
    }

    /// Where to write. `None` is the main Store.
    ///
    /// # Errors
    /// [`LibraryUnavailable`] if neither side takes changes now.
    pub async fn library_writer(&self) -> Result<Option<Arc<HomeLibrary>>> {
        let side = self.library.side.read().await.clone();
        if matches!(side, Side::Returning) {
            bail!(LibraryUnavailable("the way back has not ended".into()));
        }
        side.home()
    }

    /// Why folders and drafts cannot be read, if they cannot.
    pub async fn library_lost(&self) -> Option<Arc<str>> {
        match &*self.library.side.read().await {
            Side::Lost(reason) => Some(Arc::clone(reason)),
            Side::Main | Side::Returning | Side::Home(_) => None,
        }
    }

    /// Find out which side has it, before anything reads it. An error here
    /// leaves today's side only if the main Store has no mark.
    pub(super) async fn find_library(&self, home: Option<&Path>) -> Result<()> {
        let fence = self.library_fence().await?;
        let found = match home.map(Path::to_owned) {
            Some(home) => {
                spawn_blocking(move || open_read_only(&home)?.map_or(Ok(false), |db| has(&db)))
                    .await?
            }
            None => Ok(false),
        };
        let side = match (fence, found, home) {
            (Some(Fence::Moved), Ok(true), Some(home)) => {
                self.set_mark(NAME, None).await?;
                Side::Home(Arc::new(HomeLibrary::new(home.to_owned())))
            }
            (Some(Fence::Moved), Ok(_), Some(_))
                if self.mark(NAME).await?.as_deref() == Some(MOVING) =>
            {
                // The move ended before its commit.
                self.remove_fence().await?;
                self.set_mark(NAME, None).await?;
                Side::Main
            }
            (Some(Fence::Moved), Ok(_), _) => {
                Side::Lost("no configured Home ledger has them".into())
            }
            (Some(Fence::Moved), Err(error), _) => Side::Lost(format!("{error:#}").into()),
            (Some(Fence::Returned), ..) => Side::Returning,
            (None, Ok(true), _) => Side::Lost(
                "the Home ledger has them, and the main Store does not know of the move".into(),
            ),
            (None, Ok(false), _) => Side::Main,
            (None, Err(error), _) => {
                tracing::warn!(
                    error = format!("{error:#}"),
                    "the Home ledger cannot be read; no mark says that the library is there"
                );
                Side::Main
            }
        };
        if let Side::Lost(reason) = &side {
            tracing::error!(%reason, "folders and drafts are unavailable");
        }
        *self.library.side.write().await = side;
        Ok(())
    }

    /// Give the library in the ledger its open Home, or end a way back.
    pub(super) async fn open_library(
        &self,
        ledger: &Ledger,
        commands: &Arc<dyn LibraryCommands>,
    ) -> Result<()> {
        let side = self.library.side.read().await.clone();
        match side {
            Side::Main | Side::Lost(_) => Ok(()),
            Side::Home(home) => {
                let install = ledger.clone();
                spawn_blocking(move || install.install_core::<LibraryTables>()).await??;
                let opened = home.open.set((ledger.clone(), Arc::clone(commands)));
                ensure!(opened.is_ok(), "already connected");
                Ok(())
            }
            Side::Returning => {
                self.return_library(ledger).await?;
                *self.library.side.write().await = Side::Main;
                Ok(())
            }
        }
    }

    /// Move the library into the ledger of the open Home. The caller stops its
    /// writers first; the mark refuses any that is left. A failure leaves it in
    /// the main Store, and it can be repeated.
    ///
    /// # Errors
    /// `rollback_release_unverified` until this release and this host allow it.
    pub async fn move_library_contents(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
        commands: Arc<dyn LibraryCommands>,
    ) -> Result<()> {
        self.move_contents_as(home, ledger, floor, commands, ledger_format::WRITES)
            .await
    }

    /// The move of a later release, which writes the format.
    ///
    /// # Errors
    /// Like `move_library_contents`.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn move_library_contents_for_test(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
        commands: Arc<dyn LibraryCommands>,
    ) -> Result<()> {
        self.move_contents_as(home, ledger, floor, commands, &[ledger_format::LIBRARY])
            .await
    }

    pub(super) async fn move_contents_as(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
        commands: Arc<dyn LibraryCommands>,
        writes: &'static [u32],
    ) -> Result<()> {
        ensure!(
            writes.contains(&ledger_format::LIBRARY)
                && ledger_format::reader_floor(floor) >= ledger_format::LIBRARY,
            "rollback_release_unverified"
        );
        // Whoever asks for the side meanwhile waits for the answer.
        let mut side = self.library.side.write().await;
        match &*side {
            Side::Main => {}
            Side::Home(_) => return Ok(()),
            Side::Returning => bail!("the way back of the library has not ended"),
            Side::Lost(reason) => bail!(LibraryUnavailable(Arc::clone(reason))),
        }
        self.set_mark(NAME, Some(MOVING)).await?;
        let failure = async {
            self.fence_library().await?;
            #[cfg(any(test, feature = "test-support"))]
            super::faults::hit("after the library mark")?;
            // It checks for open reservations and transfers: with the mark no
            // new one can begin that changes the library.
            self.import_library_as(ledger, floor, writes).await
        }
        .await
        .err();
        let look = ledger.clone();
        match spawn_blocking(move || look.read(has)).await? {
            Ok(true) => {
                if let Some(error) = failure {
                    tracing::warn!(%error, "the library moved, but the answer was lost");
                }
                let moved = HomeLibrary::new(home.to_owned());
                let _ = moved.open.set((ledger.clone(), commands));
                *side = Side::Home(Arc::new(moved));
                self.set_mark(NAME, None).await
            }
            Ok(false) => {
                self.remove_fence().await?;
                self.set_mark(NAME, None).await?;
                Err(failure.context("the move left no trace")?)
            }
            Err(error) => {
                *side = Side::Lost(format!("{error:#}").into());
                Err(error)
            }
        }
    }

    /// Every folder, in the order of the sidebar.
    ///
    /// # Errors
    /// When the side that has them cannot be read.
    pub async fn load_session_folders(&self) -> Result<Vec<SessionFolder>> {
        match self.library_home().await? {
            None => main!(self, db, db.load_session_folders().await),
            Some(home) => home.read(|db| folders::read(db)?.in_order()).await,
        }
    }

    /// Store all folders of one owner.
    ///
    /// # Errors
    /// When they cannot be stored now.
    pub async fn replace_session_folders(
        &self,
        owner_user_id: Option<&str>,
        folders: &[SessionFolder],
    ) -> Result<()> {
        match self.library_writer().await? {
            None => main!(
                self,
                db,
                db.replace_session_folders(owner_user_id, folders).await
            ),
            Some(home) => {
                let owner = owner_user_id.map(ToOwned::to_owned);
                let put = Command::Put {
                    owners: vec![(owner, folders.to_vec())],
                    places: Vec::new(),
                };
                home.command(put).await.map(drop)
            }
        }
    }

    /// Store where users have put these sessions.
    ///
    /// # Errors
    /// When it cannot be stored now.
    pub async fn update_session_placement(
        &self,
        placements: &[(String, Option<String>)],
    ) -> Result<()> {
        match self.library_writer().await? {
            None => main!(self, db, db.update_session_placement(placements).await),
            Some(home) => {
                let put = Command::Put {
                    owners: Vec::new(),
                    places: placements.to_vec(),
                };
                home.command(put).await.map(drop)
            }
        }
    }

    /// The main Store has the places of before the move.
    pub(in crate::store) async fn place_restored(
        &self,
        sessions: &mut [RestoreIndexRow],
    ) -> Result<()> {
        let side = self.library.side.read().await.clone();
        let mut places = match side {
            Side::Main | Side::Returning => return Ok(()),
            Side::Home(home) => {
                let places = home.read(|db| Ok(folders::read(db)?.places)).await?;
                places.into_iter().collect()
            }
            // The sessions stay; nobody can change a place meanwhile.
            Side::Lost(_) => std::collections::HashMap::new(),
        };
        for row in sessions {
            row.folder_id = places.remove(&row.meta.id);
        }
        Ok(())
    }

    /// A deleted session has no place any more. One that is left does no harm:
    /// nothing shows it, and a way back leaves it out.
    pub(in crate::store) async fn forget_place(&self, session: &str) {
        let forgotten = match self.library_writer().await {
            Ok(None) => return,
            Ok(Some(home)) => {
                let sessions = vec![session.to_owned()];
                home.command(Command::Forget { sessions }).await.map(drop)
            }
            Err(error) => Err(error),
        };
        if let Err(error) = forgotten {
            tracing::warn!(
                error = format!("{error:#}"),
                "a deleted session keeps its place in the library"
            );
        }
    }
}
