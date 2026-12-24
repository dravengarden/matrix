//! The move of folders, places, drafts and Trash into the Home ledger and back.
//! A person asks for it while the Controller runs; that only leaves a note in
//! the main Store. The next start carries it out before the Hub reads anything,
//! when nothing else writes.
//!
//! Each start tries at most once. If it cannot be done, the library stays where
//! it is, the note says why, and the start goes on. A start that ended during
//! its try is not followed by another one until a person asks again.
use std::{future::Future, path::Path, pin::Pin, sync::Arc, time::Instant};

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use tokio::task::spawn_blocking;

#[cfg(any(test, feature = "test-support"))]
use super::faults;
use super::{
    LibraryCommands, Store,
    fence::ensure_settled,
    import::Library,
    marks,
    rows::{Command, Reply},
    side::{LibraryUnavailable, Side},
};
use crate::{
    actor_ledger::{DEFAULT_WAL_CAP_FRAMES, HomeWriter, Ledger},
    ledger_format,
    store::DomainPlace,
};

/// The note, beside the marks of what has moved.
const NOTE: &str = "library.asked";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// The next start tries it.
    Waiting,
    /// A start is trying, or has ended while it did.
    Trying,
    /// The last start could not do it. The next one tries again.
    Refused,
    /// A start ended during its try. No start tries again by itself.
    Stopped,
    Done,
}

/// How much there is. Never what.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    pub folders: usize,
    pub places: usize,
    pub documents: usize,
    pub versions: usize,
    pub operations: usize,
    pub tombstones: usize,
    pub folder_receipts: usize,
    pub trashed_sessions: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    pub to: DomainPlace,
    pub step: Step,
    /// When it was asked for, and once it is done, on the side that has it.
    pub counts: Counts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// How much longer the start took.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub took_ms: Option<u64>,
}

#[cfg(any(test, feature = "test-support"))]
tokio::task_local! {
    /// Within it, this is the later release that writes the format.
    pub static LATER_RELEASE: ();
}

fn writes() -> &'static [u32] {
    #[cfg(any(test, feature = "test-support"))]
    if LATER_RELEASE.try_with(|()| ()).is_ok() {
        return &[ledger_format::LIBRARY];
    }
    ledger_format::WRITES
}

/// Before the Home is open, nobody asks the actor.
struct NotOpen;

impl LibraryCommands for NotOpen {
    fn command(&self, _: Command) -> Pin<Box<dyn Future<Output = Result<Reply>> + Send>> {
        Box::pin(async { bail!("the Home is not open") })
    }

    fn closed(&self) -> bool {
        true
    }
}

fn count(library: &Library, trashed_sessions: usize) -> Counts {
    let [documents, versions, operations, tombstones] = library.drafts.counts();
    Counts {
        folders: library.folders.folders.len(),
        places: library.folders.places.len(),
        documents,
        versions,
        operations,
        tombstones,
        folder_receipts: library.receipts.len(),
        trashed_sessions,
    }
}

impl Store {
    pub async fn library_place(&self) -> DomainPlace {
        match &*self.library.side.read().await {
            Side::Main | Side::Returning => DomainPlace::Main,
            Side::Home(_) => DomainPlace::Home,
            Side::Lost(_) => DomainPlace::Lost,
        }
    }

    /// What was asked for last, and what became of it.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn library_asked(&self) -> Result<Option<Asked>> {
        let note = self.mark(NOTE).await?;
        note.map(|text| serde_json::from_str(&text).context("the note of the library's move"))
            .transpose()
    }

    async fn note_library(&self, asked: Option<&Asked>) -> Result<()> {
        let text = asked.map(serde_json::to_string).transpose()?;
        self.set_mark(NOTE, text.as_deref()).await
    }

    /// Ask the next start to move the library there. It moves nothing now.
    /// Asking for the place where it is takes back what was asked.
    ///
    /// # Errors
    /// `rollback_release_unverified` until this release and this host allow the
    /// ledger. When a change is on its way between a session and the library.
    pub async fn ask_library(&self, to: DomainPlace) -> Result<()> {
        ensure!(
            matches!(to, DomainPlace::Main | DomainPlace::Home),
            "the library cannot be asked to go there"
        );
        let place = self.library_place().await;
        if let Some(reason) = self.library_lost().await {
            bail!(LibraryUnavailable::new(reason));
        }
        if place == to {
            let done = self.library_asked().await?;
            if done.is_some_and(|asked| asked.step != Step::Done) {
                self.note_library(None).await?;
            }
            return Ok(());
        }
        self.may_move(to)?;
        self.nothing_on_its_way().await?;
        let asked = Asked {
            to,
            step: Step::Waiting,
            counts: self.library_counts().await?,
            reason: None,
            took_ms: None,
        };
        self.note_library(Some(&asked)).await?;
        tracing::info!(?asked, "the next start moves the library");
        Ok(())
    }

    fn may_move(&self, to: DomainPlace) -> Result<()> {
        const FORMAT: u32 = ledger_format::LIBRARY;
        let files = self.library.files.get();
        let floor = files.and_then(|(_, floor)| floor.as_deref());
        ensure!(
            to == DomainPlace::Main
                || (writes().contains(&FORMAT)
                    && floor.map_or(0, ledger_format::reader_floor) >= FORMAT),
            "rollback_release_unverified"
        );
        Ok(())
    }

    /// No session is held for a move into the Trash, and no draft is between a
    /// session and the library.
    async fn nothing_on_its_way(&self) -> Result<()> {
        let reserved = self.reserved_sessions().await?.len();
        let drafts = self.open_draft_transfers().await?.len();
        ensure!(
            reserved == 0 && drafts == 0,
            "a change of the library is still open: {reserved} sessions, {drafts} drafts"
        );
        match self.library_home().await? {
            Some(home) => home.read(ensure_settled).await,
            None => Ok(()),
        }
    }

    async fn library_counts(&self) -> Result<Counts> {
        if let Some(home) = self.library_home().await? {
            let read = |db: &_| Ok(count(&Library::read(db)?, marks::read(db)?.len()));
            return home.read(read).await;
        }
        let trashed = self.trashed_sessions().await?.len();
        Ok(count(&self.main_library().await?, trashed))
    }

    /// At a start, once the library is located and before anything reads it or
    /// writes to the main Store: do what was asked. It never fails the start.
    pub async fn move_asked_library(&self) {
        let asked = match self.library_asked().await {
            Ok(Some(asked)) if asked.step != Step::Done => asked,
            Ok(_) => return,
            Err(error) => {
                let error = format!("{error:#}");
                tracing::error!(%error, "nobody can tell whether the library should move");
                return;
            }
        };
        if let Err(error) = self.try_asked(asked).await {
            let error = format!("{error:#}");
            tracing::error!(%error, "what became of the library's move is not noted");
        }
    }

    async fn try_asked(&self, mut asked: Asked) -> Result<()> {
        let started = Instant::now();
        let there = self.library_place().await == asked.to;
        if !there && matches!(asked.step, Step::Trying | Step::Stopped) {
            // Something in it may have ended that start.
            if asked.step == Step::Trying {
                asked.step = Step::Stopped;
                asked.reason = Some("the start ended during the move; ask again".into());
                self.note_library(Some(&asked)).await?;
            }
            tracing::error!(?asked, "the library was not moved");
            return Ok(());
        }
        let moved = if there {
            // The last start ended after the commit.
            Ok(())
        } else {
            asked.step = Step::Trying;
            asked.reason = None;
            // Without this note a failing start could follow another for ever.
            self.note_library(Some(&asked)).await?;
            #[cfg(any(test, feature = "test-support"))]
            faults::hit("after the note")?;
            self.move_before_start(asked.to).await
        };
        // An error is not always a no: the files tell where it is.
        let arrived = self.library_place().await == asked.to;
        match moved {
            Err(error) if !arrived => {
                asked.step = Step::Refused;
                asked.reason = Some(format!("{error:#}"));
            }
            moved => {
                if let Err(error) = moved {
                    let error = format!("{error:#}");
                    tracing::warn!(%error, "the library moved, but the answer was lost");
                }
                asked.counts = self.library_counts().await?;
                asked.step = Step::Done;
            }
        }
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("before the answer is noted")?;
        asked.took_ms = u64::try_from(started.elapsed().as_millis()).ok();
        self.note_library(Some(&asked)).await?;
        if asked.step == Step::Done {
            tracing::info!(?asked, "the library was moved");
        } else {
            tracing::error!(?asked, "the library was not moved");
        }
        Ok(())
    }

    async fn move_before_start(&self, to: DomainPlace) -> Result<()> {
        self.may_move(to)?;
        let (home, floor) = self.library.files.get().context("no Home")?;
        // This ends what a killed process left reserved. The marks of both sides
        // are compared as long as there are two.
        self.check_trash_marks().await?;
        self.nothing_on_its_way().await?;
        let path = home.clone();
        let writer = spawn_blocking(move || {
            HomeWriter::open_before_start(&path, DEFAULT_WAL_CAP_FRAMES).map(Ledger::start)
        });
        let ledger = writer.await??;
        let moved = if to == DomainPlace::Home {
            let floor: &Path = floor.as_deref().context("rollback_release_unverified")?;
            self.move_contents_as(home, &ledger, floor, Arc::new(NotOpen), writes())
                .await
        } else {
            self.return_library(&ledger).await.map(|returned| {
                let without_session = returned.without_session;
                tracing::info!(without_session, "the library is in the main Store again");
            })
        };
        // The Home cannot open before this writer has closed. The library then
        // looks for its side again, as at any start.
        *self.library.side.write().await = Side::Main;
        spawn_blocking(move || drop(ledger)).await?;
        self.find_library(Some(home)).await?;
        moved
    }
}
