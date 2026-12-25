//! A user moves a draft between a session of the Hub and the Trash, while the
//! library is in the ledger. The library records the move, the session decides
//! it in the main Store, and the library follows.
//!
//! The caller has the lock of the session and has staged the move in the Hub.
//! Every way out of here ends what it staged.
use std::{sync::Arc, time::Duration};

use anyhow::{Result, bail};

pub use super::sessions::{Sessions, taken_item};
use super::transfers::{Lists, decided, moving};
use crate::{
    core::{Hub, PendingDraftTransferCommit},
    matrix_session_rules::transfer::{Answer, Direction, Move, Row},
    server::actor_commands::Source,
    store::{
        Store,
        library::{
            documents::{Began, Draft, Restore},
            rows::{Command, Reply},
            side::HomeLibrary,
        },
    },
};

/// How often a move that broke off after the answer of the session is ended in
/// the background. After that the next move of the session or a start does it.
const ATTEMPTS: usize = 60;

/// A session, and the library in the ledger.
#[derive(Clone)]
pub struct Place {
    pub hub: Hub,
    pub store: Store,
    pub home: Arc<HomeLibrary>,
    pub session: String,
    /// The way to its actor, if one has its queue.
    pub actors: Source,
}

/// The move that the caller has staged in the Hub.
pub struct Staged<'a> {
    /// The rows of the session after the move.
    pub lists: Lists,
    pub commit: &'a mut PendingDraftTransferCommit,
}

impl Place {
    pub(super) const fn queues(&self) -> Sessions<'_> {
        Sessions {
            hub: &self.hub,
            store: &self.store,
            actors: &self.actors,
        }
    }

    /// End what an earlier move of this session left open.
    ///
    /// # Errors
    /// When the Store or the ledger fails.
    pub async fn settle(&self) -> Result<()> {
        self.queues()
            .settle_session(&self.session, &self.home)
            .await
    }

    /// Move the draft into the Trash. [`Began::Recorded`] and
    /// [`Began::Archived`] mean that it is there; otherwise the session has it.
    ///
    /// # Errors
    /// When the session keeps the draft, or when nobody knows the outcome. The
    /// same request can be sent again.
    pub async fn archive(&self, draft: Draft, row_key: &str, staged: Staged<'_>) -> Result<Began> {
        let transfer = new_id();
        let row = row_key.to_owned();
        let archive = self.home.with_draft(draft, |draft| Command::ArchiveDraft {
            transfer,
            draft,
            session: self.session.clone(),
            row_key: row,
        });
        let began = began(archive.await);
        match self.recorded(began, staged.commit).await? {
            Began::Recorded { transfer, document } => {
                let it = Move {
                    direction: Direction::Give,
                    draft: row_key.to_owned(),
                };
                self.follow(&transfer, it, Row::Present, staged).await?;
                Ok(Began::Recorded { transfer, document })
            }
            // As today: the row goes, although the draft has been there before.
            Began::Archived(document) => {
                let (queue, drafts) = &staged.lists;
                let removed = self.store.update_pending(&self.session, queue, drafts);
                if let Err(error) = removed.await {
                    self.hub.abort_durable_draft_transfer(staged.commit);
                    return Err(error);
                }
                self.hub.commit_durable_draft_transfer(staged.commit);
                Ok(Began::Archived(document))
            }
            other => {
                self.hub.abort_durable_draft_transfer(staged.commit);
                Ok(other)
            }
        }
    }

    /// Move the draft back into the session. [`Began::Recorded`] means that it
    /// is there now.
    ///
    /// # Errors
    /// Like [`Self::archive`].
    pub async fn restore(&self, restore: Restore, staged: Staged<'_>) -> Result<Began> {
        let (row, key) = (restore.row.clone(), restore.row_key.clone());
        let transfer = new_id();
        let restore = Command::RestoreDraft { transfer, restore };
        let began = began(self.home.command(restore).await);
        let began = self.recorded(began, staged.commit).await?;
        if let Began::Recorded { transfer, .. } = &began {
            let (queue, drafts) = &staged.lists;
            let there = queue
                .iter()
                .chain(drafts)
                .any(|other| other.id != row && other.cmid.as_ref().unwrap_or(&other.id) == &key);
            let it = Move {
                direction: Direction::Take,
                draft: key,
            };
            let row = if there { Row::Present } else { Row::Absent };
            self.follow(transfer, it, row, staged).await?;
        } else {
            self.hub.abort_durable_draft_transfer(staged.commit);
        }
        Ok(began)
    }

    /// After an error the library may have recorded the move all the same. The
    /// session was not told, so it is given up.
    async fn recorded(
        &self,
        began: Result<Began>,
        commit: &mut PendingDraftTransferCommit,
    ) -> Result<Began> {
        #[cfg(test)]
        let began = began.and_then(|began| {
            crate::store::preferences::faults::hit("after the library began").map(|()| began)
        });
        match began {
            Ok(began) => Ok(began),
            Err(lost) => {
                self.hub.abort_durable_draft_transfer(commit);
                if let Err(error) = self.settle().await {
                    let error = format!("{error:#}");
                    let session = &self.session;
                    tracing::warn!(session, %lost, error, "a draft may be on its way");
                }
                Err(lost)
            }
        }
    }

    /// Let the session answer, and the library follow.
    async fn follow(
        &self,
        transfer: &str,
        it: Move,
        row: Row,
        Staged { lists, commit }: Staged<'_>,
    ) -> Result<()> {
        let place = (&self.hub, &self.store, self.session.as_str());
        let record = decided(place, transfer, moving(it, row), lists, commit).await;
        let ended = async {
            #[cfg(test)]
            crate::store::preferences::faults::hit("after the session")?;
            self.settle().await
        };
        if let Err(error) = ended.await {
            self.end_later(transfer.to_owned());
            return Err(error);
        }
        match record.answer {
            Answer::Moved => Ok(()),
            Answer::Refused { reason } => bail!("the session refused the draft: {reason:?}"),
        }
    }

    pub(super) fn end_later(&self, transfer: String) {
        let place = self.clone();
        tokio::spawn(async move {
            for _ in 0..ATTEMPTS {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let lock = place.lock();
                let _guard = lock.lock().await;
                match place.settle().await {
                    Ok(()) => return,
                    Err(error) => {
                        let error = format!("{error:#}");
                        tracing::warn!(session = place.session, transfer, error, "ending a draft");
                    }
                }
            }
        });
    }

    /// Of every move of a draft into this session or out of it.
    #[must_use]
    pub fn lock(&self) -> Arc<tokio::sync::Mutex<()>> {
        self.hub
            .draft_transfer_lock(&format!("sess:{}", self.session))
    }
}

/// Each attempt is new, also one of the same operation.
pub fn new_id() -> String {
    format!("move-{:032x}", rand::random::<u128>())
}

pub(super) fn began(reply: Result<Reply>) -> Result<Began> {
    match reply? {
        Reply::Transfer(began) => Ok(began),
        _ => bail!("the library answered something else"),
    }
}
