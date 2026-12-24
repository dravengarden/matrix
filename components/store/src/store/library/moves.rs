//! Moving folders and sessions into the Trash while the library has the
//! folders and the main Store the sessions. The steps are those of [`trash`].
//!
//! The way back needs none of this: as before the move of the library, it is a
//! row of writes in the queue, which can each be repeated.
use std::{collections::HashMap, sync::Arc, time::Duration};

use anyhow::{Context as _, Result, bail};
use tokio::sync::oneshot;

#[cfg(any(test, feature = "test-support"))]
use super::faults;
use super::{
    Store,
    folders::Refused,
    rows::{Command, Reply},
    side::HomeLibrary,
    trash::{self, Request, Sessions},
};
use crate::store::{
    StartupFailureTrashCheck, TrashIdleResult,
    reservations::{Decision, Move, Reserve},
};

/// How long an operation that could not be ended waits for the next attempt.
const RETRY: Duration = Duration::from_secs(5);

/// What the Hub has worked out.
pub(in crate::store) struct IntoTrash {
    /// Sorted, and each only once.
    pub sessions: Vec<String>,
    /// Every folder that moves, also those below the chosen ones.
    pub folders: Vec<String>,
    /// Where the sessions that the user has filed show now.
    pub pins: HashMap<String, Option<String>>,
    pub at_ms: i64,
    pub startup_failure: Option<StartupFailureTrashCheck>,
    pub cascade: Vec<(String, String)>,
}

impl IntoTrash {
    fn request(&self) -> Request {
        let member = |id: &String| (id.clone(), self.pins.get(id).cloned().flatten());
        Request {
            // The Hub has checked the user for each folder.
            user: None,
            sees_all: true,
            folders: self.folders.clone(),
            sessions: Sessions::Trash {
                at_ms: self.at_ms,
                members: self.sessions.iter().map(member).collect(),
            },
        }
    }
}

impl Store {
    /// The caller has stopped the folder changes of the Hub and flushed its
    /// write queue. If it goes away, nothing moves unless that is decided.
    pub(in crate::store) async fn trash_beside_library(
        &self,
        home: Arc<HomeLibrary>,
        items: IntoTrash,
    ) -> Result<TrashIdleResult> {
        let (answer, moved) = oneshot::channel();
        let store = self.clone();
        tokio::spawn(async move {
            let operation = format!("trash-{:032x}", rand::random::<u128>());
            let prepared = store.prepare_move(&home, &operation, &items).await;
            // Until here everything can be taken back.
            let ready = matches!(prepared, Ok(None)) && !answer.is_closed();
            let decision = store.decide_move(&home, &operation, ready).await;
            let result = match (decision, prepared) {
                (Ok(Decision::Final), _) => Ok(TrashIdleResult::Moved),
                (Ok(Decision::Aborted), Ok(Some(refused))) => {
                    // The sessions are free before the user tries again.
                    store
                        .release_move(&home, &operation, Decision::Aborted)
                        .await;
                    Ok(refused)
                }
                (Ok(Decision::Aborted), prepared) => {
                    store
                        .release_move(&home, &operation, Decision::Aborted)
                        .await;
                    Err(match prepared {
                        Err(error) => error,
                        Ok(_) => anyhow::anyhow!("the library did not decide the move"),
                    })
                }
                (Err(error), _) => Err(error),
            };
            let moved = matches!(result, Ok(TrashIdleResult::Moved));
            let _ = answer.send(result);
            if moved {
                // They have their marks. Only the hold is left.
                store.release_move(&home, &operation, Decision::Final).await;
            }
        });
        moved.await.context("the move into the Trash stopped")?
    }

    /// Hold the folders, then the sessions. `Some` if one of them refuses.
    async fn prepare_move(
        &self,
        home: &HomeLibrary,
        operation: &str,
        items: &IntoTrash,
    ) -> Result<Option<TrashIdleResult>> {
        let record = Command::Record {
            operation: operation.into(),
            request: items.request(),
        };
        match home.command(record).await {
            Err(error) if error.is::<Refused>() => {
                tracing::info!(%error, "the library refuses a move into the Trash");
                return Ok(Some(TrashIdleResult::FolderChanged));
            }
            recorded => recorded?,
        };
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after a Trash record")?;
        let change = Move::Trash {
            cascade: &items.cascade,
            startup_failure: items.startup_failure.as_ref(),
        };
        let reserved = self.reserve_sessions(operation, &items.sessions, change, items.at_ms);
        let reserved = reserved.await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after a Trash reservation")?;
        Ok(match reserved {
            Reserve::Reserved => None,
            Reserve::Refused(id) => Some(TrashIdleResult::SessionRefused(id)),
        })
    }

    /// What the library has decided. Without `commit`, and after an answer that
    /// was lost, the operation is given up unless it is final. This waits until
    /// that is known: the folders and sessions stay held meanwhile.
    ///
    /// # Errors
    /// When the Home has closed. The next start ends the operation.
    async fn decide_move(
        &self,
        home: &HomeLibrary,
        operation: &str,
        mut commit: bool,
    ) -> Result<Decision> {
        loop {
            let decide = Command::Decide {
                operation: operation.into(),
                commit,
            };
            commit = false;
            match home.command(decide).await {
                Ok(Reply::Final) => {
                    #[cfg(any(test, feature = "test-support"))]
                    faults::hit("after a Trash decision")?;
                    return Ok(Decision::Final);
                }
                Ok(Reply::Aborted) => return Ok(Decision::Aborted),
                Ok(other) => bail!("the library gave another answer: {other:?}"),
                Err(error) if home.closed() => return Err(error),
                Err(error) => tracing::error!(
                    error = format!("{error:#}"),
                    "a move into the Trash is not decided yet"
                ),
            }
            tokio::time::sleep(RETRY).await;
        }
    }

    /// End the hold of the sessions, or leave that to the next start.
    async fn release_move(&self, home: &HomeLibrary, operation: &str, decision: Decision) {
        while let Err(error) = self.release_sessions(operation, decision).await {
            tracing::error!(
                error = format!("{error:#}"),
                "a move into the Trash still holds its sessions"
            );
            if home.closed() {
                return;
            }
            tokio::time::sleep(RETRY).await;
        }
    }

    /// At a start, before the sessions are read: end what a killed process left
    /// reserved, as the library has decided.
    ///
    /// # Errors
    /// When either side cannot be read. The sessions then take no work.
    pub async fn settle_trash_moves(&self) -> Result<()> {
        let Some(home) = self.library_home().await? else {
            return Ok(());
        };
        let reserved = self.reserved_sessions().await?;
        if reserved.is_empty() {
            return Ok(());
        }
        let phases = home.read(move |db| {
            let phase = |id: String| {
                let found = trash::operation(db, &id)?;
                Ok((id, found.map(|found| found.phase)))
            };
            let ids = reserved.into_iter().map(|held| held.operation);
            ids.map(phase).collect::<Result<HashMap<_, _>>>()
        });
        let phases = phases.await?;
        let left = self.settle_reserved_sessions(|id| Ok(phases.get(id).copied().flatten()));
        for held in left.await? {
            // Nothing makes these yet.
            tracing::error!(
                sessions = held.sessions.len(),
                "sessions stay held for a way out of the Trash"
            );
        }
        Ok(())
    }

    /// At a start, once the Home is open and before anything moves: give up the
    /// operation that a killed process left open.
    ///
    /// # Errors
    /// When the ledger cannot be read.
    pub async fn give_up_trash_move(&self) -> Result<()> {
        let Some(home) = self.library_home().await? else {
            return Ok(());
        };
        let Some(open) = home.read(trash::open_operation).await? else {
            return Ok(());
        };
        // Its sessions are free already, or stay held until the next start.
        self.decide_move(&home, &open.id, false).await?;
        Ok(())
    }
}
