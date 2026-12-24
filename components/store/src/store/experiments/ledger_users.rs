//! What the deletion of a user removes from the ledger. The main Store does it
//! with a foreign key.
//!
//! Three commits: the ledger notes the deletion, the main Store deletes the
//! user, the ledger removes his rows. The note tells a later start what to
//! finish. A user who is still there keeps everything.
use std::sync::Arc;

use anyhow::{Result, ensure};

use super::ledger::{ExperimentTables, owned};
#[cfg(any(test, feature = "test-support"))]
use crate::store::preferences::faults;
use crate::{
    actor_ledger::{Connection, CoreTx},
    store::{Store, ledger_place::Home},
};

/// The user has no row in the main Store any more, or is about to lose it.
pub(super) fn ensure_present(db: &Connection, user: &str) -> Result<()> {
    let noted: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_experiments_deleted WHERE user=?)",
        [user],
        |row| row.get(0),
    )?;
    ensure!(!noted, "unknown user {user}");
    Ok(())
}

fn remove(tx: &CoreTx<'_, ExperimentTables>, user: &str) -> Result<()> {
    for experiment in owned(tx, user)? {
        for statement in [
            "DELETE FROM core_experiments_definitions WHERE id=?",
            "DELETE FROM core_experiments_revisions WHERE experiment=?",
            "DELETE FROM core_experiments_audit WHERE experiment=?",
            "DELETE FROM core_experiments_proposals
             WHERE json_extract(record,'$.experiment_id')=?",
        ] {
            tx.execute(statement, [&experiment.id])?;
        }
    }
    tx.execute(
        "DELETE FROM core_experiments_proposals WHERE json_extract(record,'$.owner_user_id')=?",
        [user],
    )?;
    // The decision snapshots name no user, and stay in the main Store too.
    tx.execute(
        "UPDATE core_experiments_deleted SET done=1 WHERE user=?",
        [user],
    )?;
    Ok(())
}

impl Home {
    async fn note_deletion(&self, user: &str) -> Result<()> {
        let user = user.to_owned();
        self.write::<ExperimentTables, _>(move |tx| {
            tx.execute(
                "INSERT INTO core_experiments_deleted VALUES(?,0) ON CONFLICT DO NOTHING",
                [user],
            )?;
            Ok(())
        })
        .await
    }

    async fn unfinished_deletions(self: &Arc<Self>) -> Result<Vec<String>> {
        self.read::<ExperimentTables, _>(|db| {
            let mut query = db.prepare("SELECT user FROM core_experiments_deleted WHERE done=0")?;
            let users = query.query_map([], |row| row.get(0))?;
            Ok(users.collect::<Result<_, _>>()?)
        })
        .await
    }

    async fn end_deletion(&self, user: String, present: bool) -> Result<()> {
        self.write::<ExperimentTables, _>(move |tx| {
            if !present {
                return remove(tx, &user);
            }
            tx.execute("DELETE FROM core_experiments_deleted WHERE user=?", [user])?;
            Ok(())
        })
        .await
    }
}

impl Store {
    /// Delete a product user. Login sessions, API tokens and experiments
    /// cascade.
    ///
    /// # Errors
    /// Returns when the delete fails, and before anything is deleted while the
    /// ledger with the experiments cannot be written.
    pub async fn delete_user(&self, id: &str) -> Result<()> {
        let place = self.experiments_place().await?;
        let Some(home) = place.home() else {
            return self.remove_user(id).await;
        };
        let _deleting = self.moved.deletions.lock().await;
        home.note_deletion(id).await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("before the user is deleted")?;
        self.remove_user(id).await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the user is deleted")?;
        if let Err(error) = self.finish_deletions(home).await {
            // The user is gone. The next change or start does the rest.
            tracing::error!(
                error = format!("{error:#}"),
                "the experiments of a deleted user are still in the ledger"
            );
        }
        Ok(())
    }

    /// Finish what an earlier deletion left.
    pub(super) async fn settle_deletions(&self, home: &Arc<Home>) -> Result<()> {
        let _deleting = self.moved.deletions.lock().await;
        self.finish_deletions(home).await
    }

    async fn finish_deletions(&self, home: &Arc<Home>) -> Result<()> {
        for user in home.unfinished_deletions().await? {
            let present = self.user_by_id(&user).await?.is_some();
            if !present {
                self.forget_name(&user).await?;
            }
            home.end_deletion(user, present).await?;
        }
        Ok(())
    }
}
