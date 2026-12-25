//! The same moves for a session whose queue an actor has. The library records the
//! move, the actor decides it with one commit, and the library follows.
//!
//! The caller has the lock of the session.
use anyhow::Result;

use super::{
    moves::{Place, began, new_id, taken_item},
    transfers::Restored,
};
use crate::{
    core::QueuedMessage,
    matrix_session_rules::transfer::{Answer, Reason, Record},
    store::library::{
        documents::{Began, Draft, Restore},
        rows::Command,
    },
};

/// What the library did, or why the session keeps what it has.
pub type Moved = Result<Began, Reason>;

impl Place {
    /// Move a draft into the Trash. The session has it unless the library says
    /// [`Began::Recorded`] or [`Began::Archived`].
    ///
    /// # Errors
    /// When the session keeps the draft, or when nobody knows the outcome. The
    /// same request can be sent again.
    pub async fn give_away(&self, draft: Draft, copied: QueuedMessage) -> Result<Moved> {
        let (transfer, key) = (new_id(), copied.cmid.clone());
        let row_key = key.unwrap_or_else(|| copied.id.clone());
        let archive = self.home.with_draft(draft, |draft| Command::ArchiveDraft {
            transfer,
            draft,
            session: self.session.clone(),
            row_key,
        });
        let began = self.begun(began(archive.await)).await?;
        let transfer = match &began {
            Began::Recorded { transfer, .. } => transfer.clone(),
            // The Trash has had it before, so it only leaves the session.
            Began::Archived(_) => new_id(),
            _ => return Ok(Ok(began)),
        };
        let given = self.queues().give(&self.session, &transfer, copied).await;
        Ok(self.follow_actor(&transfer, given).await?.map(|()| began))
    }

    /// Move a draft back into the session. [`Began::Recorded`] means that it is
    /// there now, under the ID that `shown` says.
    ///
    /// # Errors
    /// Like [`Self::give_away`].
    pub async fn take_back(
        &self,
        mut restore: Restore,
        draft: Restored,
    ) -> Result<(Moved, String)> {
        let transfer = new_id();
        let item = taken_item(&self.session, &transfer);
        restore.row = if draft.is_recovery {
            format!("recovery-{item}")
        } else {
            item
        };
        let shown = restore.row.clone();
        let restore = Command::RestoreDraft { transfer, restore };
        let began = self.begun(began(self.home.command(restore).await)).await?;
        let Began::Recorded { transfer, .. } = &began else {
            return Ok((Ok(began), shown));
        };
        let taken = self.queues().take(&self.session, transfer, draft).await;
        let followed = self.follow_actor(transfer, taken).await?;
        Ok((followed.map(|()| began), shown))
    }

    /// After an error the library may have recorded the move all the same. The
    /// actor was not told, so it is given up.
    async fn begun(&self, began: Result<Began>) -> Result<Began> {
        #[cfg(test)]
        let began = began.and_then(|began| {
            crate::store::preferences::faults::hit("after the library began").map(|()| began)
        });
        if began.is_err()
            && let Err(error) = self.settle().await
        {
            let error = format!("{error:#}");
            tracing::warn!(session = self.session, error, "a draft may be on its way");
        }
        began
    }

    async fn follow_actor(
        &self,
        transfer: &str,
        said: Result<Record>,
    ) -> Result<Result<(), Reason>> {
        // Its answer may only be lost. Asking makes it certain.
        let said = match said {
            Ok(record) => Ok(record),
            Err(lost) => {
                let asked = self.queues().ask(&self.session, transfer).await;
                asked.map_err(|unknown| lost.context(format!("{unknown:#}")))
            }
        };
        let ended = async {
            #[cfg(test)]
            crate::store::preferences::faults::hit("after the session")?;
            self.settle().await
        };
        if let Err(error) = ended.await {
            self.end_later(transfer.to_owned());
            return Err(error);
        }
        Ok(match said?.answer {
            Answer::Moved => Ok(()),
            Answer::Refused { reason } => Err(reason),
        })
    }
}
