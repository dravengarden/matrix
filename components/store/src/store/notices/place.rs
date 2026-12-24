//! Who may change the notices that are in the main Store.
use anyhow::Result;

use super::ledger::{NoticeTables, moves};
use crate::{
    agent_model::NoticeKind,
    store::{NoticeClaimRelease, Store, ledger_place::Stay},
};

impl Store {
    /// The main Store, for the notices of one kind. Those that have moved are
    /// settled by their actors only. A kind that does not move is always there.
    ///
    /// # Errors
    /// When the ledger has them, or cannot be asked.
    pub(in crate::store) async fn change_notice_in_main(
        &self,
        kind: NoticeKind,
    ) -> Result<Option<Stay<'_>>> {
        Ok(match moves(kind) {
            true => Some(self.change_in_main::<NoticeTables>().await?),
            false => None,
        })
    }

    /// The same for all that a change of a queue settles or gives back.
    pub(in crate::store) async fn change_notices_in_main(
        &self,
        settled: &[(String, String)],
        released: &[NoticeClaimRelease],
    ) -> Result<Option<Stay<'_>>> {
        let settled = settled.iter().map(|(id, _)| id);
        let mut all = settled.chain(released.iter().map(|one| &one.completion_id));
        let moves = all.any(|id| NoticeKind::from_cmid(id).is_none_or(moves));
        Ok(match moves {
            true => Some(self.change_in_main::<NoticeTables>().await?),
            false => None,
        })
    }
}
