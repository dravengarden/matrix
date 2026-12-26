//! The move of the sign-ins into `auth.sqlite3`. A person asks for it while the
//! Controller runs; that only leaves a note in the main Store. The next start
//! carries it out after the migrations and before anything asks for a sign-in.
//!
//! One request is one try. If a start cannot do it, or ends during it, the note
//! says so and no later start tries again until a person asks again. Nobody has to
//! sign in again because of the move. There is no way back with a command.
use std::{collections::BTreeMap, path::Path, time::Instant};

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use super::file::{AuthFile, Place};
use crate::{
    file_origin::DataFile,
    ledger_format,
    store::{DomainPlace, StorageBackend, Store},
};

/// The note, beside the mark of the sign-ins.
const NOTE: &str = "auth.asked";
const RESTORED: &str = "the main Store was restored since then; ask again";
const UNKNOWN: &str = "it is not known whether the main Store was restored";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// The next start tries it.
    Waiting,
    /// A start is trying, or has ended while it did.
    Trying,
    /// A start could not do it, and changed nothing.
    Refused,
    /// A start ended during its try.
    Stopped,
    Done,
}

/// Has no name of a user and nothing that proves a sign-in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    pub step: Step,
    /// The last restore of the main Store when it was asked for. A backup can hold a
    /// request, and nobody asked the Service that is restored from it.
    restore: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// How many rows each table had, all equal in both files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<BTreeMap<String, u64>>,
    /// How much longer the start took.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub took_ms: Option<u64>,
}

/// Stands in for the release and the host that allow the move.
#[cfg(any(test, feature = "test-support"))]
pub static ALLOWED_IN_A_TEST: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// A release before the reader would let in whoever the rows left behind name, also
/// after a sign-out. So the host must have ruled such a release out.
fn may_move(floor: Option<&Path>) -> Result<()> {
    const FORMAT: u32 = ledger_format::AUTH;
    #[cfg(any(test, feature = "test-support"))]
    if ALLOWED_IN_A_TEST.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(());
    }
    ensure!(
        ledger_format::WRITES.contains(&FORMAT)
            && floor.map_or(0, ledger_format::reader_floor) >= FORMAT,
        "rollback_release_unverified"
    );
    Ok(())
}

impl Store {
    pub fn sign_ins_place(&self) -> DomainPlace {
        match (self.sign_ins_lost(), self.sign_ins_moved()) {
            (true, _) => DomainPlace::Lost,
            (false, true) => DomainPlace::Home,
            (false, false) => DomainPlace::Main,
        }
    }

    /// What was asked for last, and what became of it.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn sign_ins_asked(&self) -> Result<Option<Asked>> {
        let note = self.mark(NOTE).await?;
        note.map(|text| serde_json::from_str(&text).context("the note of the sign-ins' move"))
            .transpose()
    }

    async fn note_sign_ins(&self, asked: Option<&Asked>) -> Result<()> {
        let text = asked.map(serde_json::to_string).transpose()?;
        self.set_mark(NOTE, text.as_deref()).await
    }

    /// Ask the next start to move the sign-ins there. It moves nothing now. Asking
    /// for the main Store while they are in it takes back what was asked.
    ///
    /// # Errors
    /// `rollback_release_unverified` until this release and this host allow it. When
    /// they are lost, or have moved and should come back.
    pub async fn ask_sign_ins(&self, to: DomainPlace, floor: Option<&Path>) -> Result<()> {
        match (self.sign_ins_place(), to) {
            (DomainPlace::Main, DomainPlace::Main) => {
                let asked = self.sign_ins_asked().await?;
                if asked.is_some_and(|asked| asked.step != Step::Done) {
                    self.note_sign_ins(None).await?;
                }
                return Ok(());
            }
            (DomainPlace::Home, DomainPlace::Home) => return Ok(()),
            (DomainPlace::Main, DomainPlace::Home) => {}
            (DomainPlace::Home, DomainPlace::Main) => {
                bail!("the sign-ins do not move back: the old rows lack every later sign-out")
            }
            _ => bail!("the sign-ins are unavailable"),
        }
        may_move(floor)?;
        ensure!(
            self.auth_main_path().is_some(),
            "only a SQLite file can move them"
        );
        let restore = self.origins.last_restore(DataFile::Main).context(UNKNOWN)?;
        let asked = Asked {
            step: Step::Waiting,
            restore,
            reason: None,
            rows: None,
            took_ms: None,
        };
        self.note_sign_ins(Some(&asked)).await?;
        tracing::info!("the next start moves the sign-ins to their own file");
        Ok(())
    }

    fn auth_main_path(&self) -> Option<std::path::PathBuf> {
        match &self.backend {
            StorageBackend::Sqlite(db) => db.database_path.clone(),
            StorageBackend::Postgres(_) => None,
        }
    }

    /// At a start, right after the migrations and before anything asks for a sign-in
    /// or works in the background: do what was asked, then find out where they are.
    ///
    /// # Errors
    /// Like [`Self::locate_auth`]. A move that fails never ends the start.
    pub async fn start_sign_ins(&self, floor: Option<&Path>) -> Result<Place> {
        let started = Instant::now();
        let tried = self.move_asked_sign_ins(floor).await;
        let place = self.locate_auth().await?;
        if let Some((mut asked, error)) = tried {
            asked.took_ms = u64::try_from(started.elapsed().as_millis()).ok();
            // An error is not always a no: the files tell where they are.
            if matches!(place, Place::File { .. }) {
                asked.step = Step::Done;
            } else {
                asked.step = if error.is_some() {
                    Step::Refused
                } else {
                    Step::Stopped
                };
                asked.reason = Some(match place {
                    Place::Lost(lost) => format!("they are unavailable: {}", lost.as_str()),
                    _ => error.unwrap_or_else(|| "a start ended during the move".into()),
                });
            }
            self.answer_sign_ins(&asked).await;
        }
        Ok(place)
    }

    /// Whether this start, or one that ended meanwhile, tried it, and what went wrong.
    async fn move_asked_sign_ins(&self, floor: Option<&Path>) -> Option<(Asked, Option<String>)> {
        let mut asked = match self.sign_ins_asked().await {
            Ok(asked) => asked?,
            Err(error) => {
                let error = format!("{error:#}");
                tracing::error!(%error, "nobody can tell whether the sign-ins should move");
                return None;
            }
        };
        match asked.step {
            Step::Waiting => {}
            Step::Trying => return Some((asked, None)),
            Step::Refused | Step::Stopped | Step::Done => return None,
        }
        let moved = self.try_sign_ins(&mut asked, floor).await;
        Some((asked, moved.err().map(|error| format!("{error:#}"))))
    }

    async fn try_sign_ins(&self, asked: &mut Asked, floor: Option<&Path>) -> Result<()> {
        may_move(floor)?;
        let restore = self.origins.last_restore(DataFile::Main).context(UNKNOWN)?;
        ensure!(restore == asked.restore, RESTORED);
        let main = self.auth_main_path().context("no file")?;
        // Without this note a start that ends could be followed by another for ever.
        asked.step = Step::Trying;
        self.note_sign_ins(Some(asked)).await?;
        #[cfg(any(test, feature = "test-support"))]
        crate::store::preferences::faults::hit("after the sign-ins' note")?;
        let origins = std::sync::Arc::clone(&self.origins);
        // It waits for the write lock.
        let moved = move || AuthFile::beside(&main, &origins).relocate();
        let rows = tokio::task::spawn_blocking(moved).await??;
        asked.rows = Some(
            rows.into_iter()
                .map(|(table, n)| (table.into(), n))
                .collect(),
        );
        #[cfg(any(test, feature = "test-support"))]
        crate::store::preferences::faults::hit("before the sign-ins are found")?;
        Ok(())
    }

    async fn answer_sign_ins(&self, asked: &Asked) {
        if asked.step == Step::Done {
            tracing::info!(?asked, "the sign-ins were moved");
        } else {
            tracing::error!(?asked, "the sign-ins were not moved");
        }
        if let Err(error) = self.note_sign_ins(Some(asked)).await {
            let error = format!("{error:#}");
            tracing::error!(%error, "what became of the sign-ins' move is not noted");
        }
    }
}
