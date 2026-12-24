//! The placement in the Home ledger, and the way there and back.
//!
//! The ledger decides where the placement is. A mark beside the file keeps the
//! file left behind from answering again when the ledger is gone. The file
//! stays: to a release that reads only the file, a missing one means that
//! everything is allowed.
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use anyhow::{Context as _, Result, bail, ensure};
use matrix_store::{
    actor_ledger::Ledger,
    placement_record::{self, PlacementTables, Record},
    store::DomainPlace,
};

use super::source::{Configuration, File, Found, Source, Store};
use crate::owned_json;

/// The ledger tells whether the move, or the way back, has happened.
const MOVING: &str = "moving";
const MOVED: &str = "moved";

/// Both places of one Controller.
#[derive(Clone)]
pub struct Places {
    /// The data directory with the file and the mark.
    pub directory: PathBuf,
    /// The state directory of the configured Home.
    pub home: Option<PathBuf>,
}

impl Places {
    fn mark_path(&self) -> PathBuf {
        self.directory.join("project-placement.place")
    }

    fn mark(&self) -> Result<Option<String>> {
        match std::fs::read(self.mark_path()) {
            // A damaged mark is neither of the two, and so counts as moved.
            Ok(text) => Ok(Some(serde_json::from_slice(&text).unwrap_or_default())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn set_mark(&self, mark: &str) -> Result<()> {
        owned_json::write(&self.mark_path(), &mark)
    }

    fn remove(&self, path: &Path) -> Result<()> {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(std::fs::File::open(&self.directory)?.sync_all()?),
        }
    }

    fn file(&self) -> File {
        File::in_directory(&self.directory)
    }

    /// Find out where the placement is, before anything reads it. A placement
    /// in the ledger can be read, but not edited until `connect`.
    ///
    /// # Errors
    /// When the data directory cannot be read or written.
    pub fn locate(&self) -> Result<Box<dyn Source>> {
        self.find(None)
    }

    fn find(&self, ledger: Option<&Ledger>) -> Result<Box<dyn Source>> {
        let mark = self.mark()?;
        let found = match (ledger, &self.home) {
            (Some(ledger), Some(_)) => ledger.read(placement_record::read),
            (None, Some(home)) => placement_record::read_home(home),
            (_, None) => Ok(None),
        };
        let reason = match (found, mark.as_deref()) {
            (Ok(Some(_)), mark) => {
                if mark != Some(MOVED) {
                    self.set_mark(MOVED)?;
                }
                let home = self.home.clone().context("missing Home")?;
                return Ok(Box::new(InLedger::new(home, ledger.cloned())));
            }
            (Ok(None), None) => return Ok(Box::new(self.file())),
            (Ok(None), Some(MOVING)) if self.home.is_some() => {
                // The move ended before its commit, or the way back after it.
                self.remove(&self.mark_path())?;
                return Ok(Box::new(self.file()));
            }
            (Ok(None), Some(_)) => "no configured Home ledger has it".to_owned(),
            (Err(error), _) => {
                let reason = format!("{error:#}");
                tracing::error!(%reason, "the project placement cannot be read");
                return Ok(Box::new(Unreadable::new(self, reason)));
            }
        };
        tracing::error!(%reason, "the project placement is lost");
        Ok(Box::new(Closed(reason)))
    }
}

struct InLedger {
    home: PathBuf,
    ledger: Option<Ledger>,
    /// A write failed, and what the ledger has now could not be read.
    doubt: AtomicBool,
}

impl InLedger {
    fn new(home: PathBuf, ledger: Option<Ledger>) -> Self {
        Self {
            home,
            ledger,
            doubt: AtomicBool::new(false),
        }
    }
}

fn found(record: Option<Record>) -> Found {
    match record {
        Some(Record { text: None, .. }) => Found::New,
        Some(Record { text: Some(t), .. }) => Found::Text(t),
        None => Found::Lost,
    }
}

impl Source for InLedger {
    fn place(&self) -> DomainPlace {
        DomainPlace::Home
    }

    fn read(&self) -> Result<Found> {
        Ok(found(match &self.ledger {
            Some(ledger) => ledger.read(placement_record::read)?,
            None => placement_record::read_home(&self.home)?,
        }))
    }

    fn write(&self, previous: &str, value: &Configuration) -> Result<()> {
        let ledger = self.ledger.as_ref().context("the Home is not open")?;
        let record = Record {
            revision: value.revision.clone(),
            text: Some(serde_json::to_vec_pretty(value)?),
        };
        let Err(error) = placement_record::replace(ledger, previous, record.clone()) else {
            return Ok(());
        };
        // The commit may have happened although its answer was lost.
        match ledger.read(placement_record::read) {
            Ok(Some(stored)) if stored == record => Ok(()),
            Ok(_) => Err(error),
            Err(_) => {
                self.doubt.store(true, Ordering::Relaxed);
                Err(error)
            }
        }
    }

    fn after_doubt(&self) -> Result<Option<Found>> {
        if !self.doubt.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let stored = self.read()?;
        self.doubt.store(false, Ordering::Relaxed);
        Ok(Some(stored))
    }
}

/// Reads as lost, and refuses every edit.
struct Closed(String);

impl Source for Closed {
    fn place(&self) -> DomainPlace {
        DomainPlace::Lost
    }

    fn read(&self) -> Result<Found> {
        Ok(Found::Lost)
    }

    fn write(&self, _: &str, _: &Configuration) -> Result<()> {
        bail!("the project placement is unavailable: {}", self.0)
    }
}

/// There is a ledger, and it cannot be read. Refuses every edit until it can.
pub(super) struct Unreadable {
    places: Places,
    reason: String,
}

impl Unreadable {
    pub(super) fn new(places: &Places, reason: String) -> Self {
        Self {
            places: places.clone(),
            reason,
        }
    }
}

impl Source for Unreadable {
    fn place(&self) -> DomainPlace {
        DomainPlace::Unreadable
    }

    fn read(&self) -> Result<Found> {
        Ok(Found::Unreadable)
    }

    fn write(&self, _: &str, _: &Configuration) -> Result<()> {
        bail!("the project placement is unavailable: {}", self.reason)
    }

    fn recovered(&self, ledger: Option<&Ledger>) -> Result<Option<Box<dyn Source>>> {
        let source = self.places.find(ledger)?;
        // A file that is missing for a moment is not lost.
        Ok(
            (!matches!(source.read(), Ok(Found::Unreadable | Found::Lost) | Err(_)))
                .then_some(source),
        )
    }
}

/// How the ledger takes the record over: `placement_record::import`, or that
/// of a later release in a test.
type Import = fn(&Ledger, &Path, Record) -> Result<()>;

/// The way there and back. The text does not change, so neither does any
/// decision, nor the revision that seeds the egress evidence. All blocking.
impl Store {
    /// Give a placement that `locate` found in the ledger the open Home. One
    /// that is in its file stays there, and nothing is written.
    ///
    /// # Errors
    /// When the ledger does not have what was read before it was open.
    pub fn connect(&self, places: &Places, ledger: &Ledger) -> Result<()> {
        // First, so that a ledger that can be read again later is complete.
        let _ = self.ledger.set(ledger.clone());
        let mut source = self.source.lock();
        self.recover(&mut source)?;
        if source.place() == DomainPlace::Main {
            return Ok(());
        }
        ledger.install_core::<PlacementTables>()?;
        let stored = ledger.read(placement_record::read)?;
        let stored = stored.context("the ledger does not have the placement")?;
        ensure!(
            stored.revision == self.snapshot().revision,
            "the ledger has another placement"
        );
        let home = places.home.clone().context("no Home")?;
        *source = Box::new(InLedger::new(home, Some(ledger.clone())));
        Ok(())
    }

    /// Move the placement from its file into the ledger of the open Home. A
    /// failure leaves it in the file, and it can be repeated.
    ///
    /// # Errors
    /// `rollback_release_unverified` until this release and this host allow it.
    pub fn move_to_home(&self, places: &Places, ledger: &Ledger, floor: &Path) -> Result<()> {
        self.move_as(places, ledger, floor, placement_record::import)
    }

    /// The move of a later release, which writes the format.
    ///
    /// # Errors
    /// Like `move_to_home`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn move_to_home_for_test(
        &self,
        places: &Places,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<()> {
        self.move_as(places, ledger, floor, placement_record::import_for_test)
    }

    pub(super) fn move_as(
        &self,
        places: &Places,
        ledger: &Ledger,
        floor: &Path,
        import: Import,
    ) -> Result<()> {
        let home = places.home.clone().context("no Home")?;
        let _ = self.ledger.set(ledger.clone());
        // No edit from here on. Readers go on with the snapshot.
        let mut source = self.source.lock();
        ensure!(places.mark()?.is_none(), "the placement is not in its file");
        let revision = self.snapshot().revision;
        let text = match places.file().read()? {
            Found::Text(text) => Some(text),
            _ => None,
        };
        let on_disk = Configuration::read(text.clone().map_or(Found::New, Found::Text), None)?;
        ensure!(
            on_disk.revision == revision,
            "the file is not the placement in use"
        );
        places.set_mark(MOVING)?;
        let failure = import(ledger, floor, Record { revision, text }).err();
        match (ledger.read(placement_record::read), failure) {
            (Ok(Some(_)), failure) => {
                if let Some(error) = failure {
                    tracing::warn!(%error, "the placement moved, but the answer was lost");
                }
                *source = Box::new(InLedger::new(home, Some(ledger.clone())));
                places.set_mark(MOVED)
            }
            (Ok(None), failure) => {
                places.remove(&places.mark_path())?;
                Err(failure.context("the move left no trace")?)
            }
            (Err(error), _) => {
                // Both places have the same text, so the snapshot is still
                // right. Only an edit could go to the wrong one, and it looks
                // first where the placement is.
                *source = Box::new(Unreadable::new(places, format!("{error:#}")));
                Err(error)
            }
        }
    }

    /// Move the placement back into its file, byte for byte.
    ///
    /// # Errors
    /// A failure leaves it where the next start finds it.
    pub fn move_to_file(&self, places: &Places, ledger: &Ledger) -> Result<()> {
        let mut source = self.source.lock();
        let record = ledger.read(placement_record::read)?;
        let record = record.context("the ledger has no placement")?;
        ensure!(
            record.revision == self.snapshot().revision,
            "the ledger has another placement than is in use"
        );
        let file = places.file();
        match &record.text {
            Some(text) => owned_json::write_bytes(&file.0, text)?,
            None => places.remove(&file.0)?,
        }
        places.set_mark(MOVING)?;
        let failure = placement_record::give_back(ledger, record).err();
        match (ledger.read(placement_record::read), failure) {
            (Ok(None), _) => {
                *source = Box::new(file);
                places.remove(&places.mark_path())
            }
            (Ok(Some(_)), failure) => {
                places.set_mark(MOVED)?;
                Err(failure.context("the placement did not leave the ledger")?)
            }
            (Err(error), _) => {
                *source = Box::new(Unreadable::new(places, format!("{error:#}")));
                Err(error)
            }
        }
    }
}
