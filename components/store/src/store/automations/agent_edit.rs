//! An interactive edit and all dependent pending revisions commit together.
use super::StageRevisionInput;
use crate::store::{PostgresStorage, SqliteStorage, observed_sql as sql};
use anyhow::{Result, ensure};

pub struct Restage {
    pub head: String,
    pub input: StageRevisionInput,
}

pub(in crate::store) const TARGETS:&str="SELECT a.id,b.revision_id FROM automations a
 JOIN automation_revision_bindings b ON b.owner_user_id=a.owner_user_id AND b.revision_id=COALESCE(a.pending_revision_id,a.active_revision_id)
 JOIN binding_snapshots s ON s.owner_user_id=b.owner_user_id AND s.id=b.snapshot_id
 WHERE a.owner_user_id=$1 AND s.agent_id=$2 AND a.state<>'archived' ORDER BY a.id";

macro_rules! edits {
    ($storage:ty,$db:ty) => {
        impl $storage {
            pub(in crate::store) async fn automation_targets(
                &self,
                owner: &str,
                id: &str,
            ) -> Result<Vec<(String, String)>> {
                Ok(sql::query_as(TARGETS)
                    .bind(owner)
                    .bind(id)
                    .fetch_all(&self.pool)
                    .await?)
            }

            pub(in crate::store) async fn check_archive_tx(
                &self, tx: &mut sqlx::Transaction<'_, $db>, owner:&str,id:&str,
            ) -> Result<()> {
                Self::lock_key_tx(tx,&format!("owner:stage:{owner}"),chrono::Utc::now().timestamp_millis()).await?;
                let active: Option<String> = sql::query_scalar("SELECT a.id FROM automations a
                    JOIN automation_revision_bindings b ON b.owner_user_id=a.owner_user_id AND b.revision_id IN (a.active_revision_id,a.pending_revision_id)
                    JOIN binding_snapshots s ON s.owner_user_id=b.owner_user_id AND s.id=b.snapshot_id
                    WHERE a.owner_user_id=$1 AND s.agent_id=$2 AND a.state<>'archived' LIMIT 1")
                    .bind(owner).bind(id).fetch_optional(&mut **tx).await?;
                ensure!(active.is_none(),"agent_in_use");
                let folders:Vec<String>=sql::query_scalar("SELECT defaults_json FROM session_folders WHERE owner_user_id=$1")
                    .bind(owner).fetch_all(&mut **tx).await?;
                for raw in folders {
                    ensure!(serde_json::from_str::<serde_json::Value>(&raw)?["default_agent_id"]!=id,"agent_in_use");
                }
                let routes:Vec<String>=sql::query_scalar("SELECT agent_ids FROM routes WHERE owner_user_id=$1")
                    .bind(owner).fetch_all(&mut **tx).await?;
                for raw in routes {
                    ensure!(!serde_json::from_str::<Vec<String>>(&raw)?.iter().any(|s|s==id),"agent_in_use");
                }
                Ok(())
            }

            pub(in crate::store) async fn lock_targets_tx(
                &self,
                tx: &mut sqlx::Transaction<'_, $db>,
                owner: &str,
                id: &str,
                plans: &[Restage],
                selected: Option<&[String]>,
            ) -> Result<()> {
                Self::lock_key_tx(
                    tx,
                    &format!("owner:stage:{owner}"),
                    chrono::Utc::now().timestamp_millis(),
                )
                .await?;
                let mut targets: Vec<(String, String)> = sql::query_as(TARGETS)
                    .bind(owner)
                    .bind(id)
                    .fetch_all(&mut **tx)
                    .await?;
                if let Some(ids) = selected {
                    targets.retain(|(id, _)| ids.contains(id));
                    ensure!(targets.len() == ids.len(), "agent_conflict");
                }
                ensure!(
                    targets.len() == plans.len()
                        && targets.iter().zip(plans).all(|((target, head), plan)| {
                            plan.input.owner_user_id == owner
                                && plan.input.existing_automation_id.as_ref() == Some(target)
                                && plan.head == *head
                                && plan.input.caller_placement.is_none()
                        }),
                    "agent_conflict"
                );
                Ok(())
            }

            pub(in crate::store) async fn restage_tx(
                &self,
                tx: &mut sqlx::Transaction<'_, $db>,
                id: &str,
                revision: i64,
                plans: &[Restage],
            ) -> Result<Vec<String>> {
                let mut staged = Vec::with_capacity(plans.len());
                for plan in plans {
                    self.verify_revision_tx(tx, &plan.head).await?;
                    let result = self
                        .stage_revision_tx(tx, &plan.input, Some((id, revision)), Some(&plan.head))
                        .await?;
                    ensure!(!result.replayed, "agent_conflict");
                    staged.push(result.revision.id);
                }
                Ok(staged)
            }
        }
    };
}
edits!(PostgresStorage, sqlx::Postgres);
edits!(SqliteStorage, sqlx::Sqlite);
