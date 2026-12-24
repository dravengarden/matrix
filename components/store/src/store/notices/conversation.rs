//! What a Clear and a purge of a session change in the Home ledger.
//!
//! The main Store commits first, because the transcript is what a person cleared.
//! Its commit notes the Clear, and the actors are told afterwards. After a crash
//! between the two the note is still there, and the next start tells them. A purge
//! needs no note: the ledger forgets the work of every session that is gone.
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};

use super::{ledger::NoticeTables, watches::WatchTables};
use crate::store::{
    StorageBackend, Store,
    ledger_place::{Domain, MARKS, main},
    managed_calls::ledger::{self as calls, CallTables},
    observed_sql as sql,
    tasks::{TaskTables, commands as tasks},
    workflows::ledger::{self as workflows, WorkflowTables},
};

const KEY: &str = "work_ledger:clear:";

/// A Clear that the actors may not know yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Cleared {
    /// Calls from before this are taken off the list.
    calls_before_ms: i64,
    /// When the conversation was cleared.
    at_ms: i64,
    /// Of the new conversation.
    generation: u64,
}

/// Whether the ledger has all the work. Read in the transaction of the caller.
async fn all_moved(tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>) -> Result<bool> {
    let moved: i64 = sql::query_scalar(
        "SELECT COUNT(*) FROM agent_api_operations \
         WHERE owner_user_id = ?1 AND parent_session_id = '' AND request_hash = 'moved' \
           AND operation_id IN ('calls', 'tasks', 'workflows', 'watches', 'notices')",
    )
    .bind(MARKS)
    .fetch_one(&mut **tx)
    .await?;
    ensure!(moved == 0 || moved == 5, "only some of the work has moved");
    Ok(moved == 5)
}

/// Note the Clear in its transaction, after it has raised the generation. False if
/// the main Store has the work, and the caller has to change it there.
pub(in crate::store) async fn note_work_clear(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session: &str,
    calls_before_ms: i64,
    at_ms: i64,
) -> Result<bool> {
    if !all_moved(tx).await? {
        return Ok(false);
    }
    let generation: Option<i64> =
        sql::query_scalar("SELECT generation FROM session_widget_clears WHERE session_id = ?1")
            .bind(session)
            .fetch_optional(&mut **tx)
            .await?;
    let generation = generation.context("a Clear without a generation")?;
    let cleared = Cleared {
        calls_before_ms,
        at_ms,
        generation: u64::try_from(generation)?,
    };
    // A Clear also covers those before it.
    sql::query(
        "INSERT INTO settings(key, value, updated_at_ms) VALUES (?1, ?2, ?3) \
         ON CONFLICT (key) DO UPDATE SET value = excluded.value, \
         updated_at_ms = excluded.updated_at_ms",
    )
    .bind(format!("{KEY}{session}"))
    .bind(serde_json::to_string(&cleared)?)
    .bind(at_ms)
    .execute(&mut **tx)
    .await
    .context("note a Clear for the ledger")?;
    Ok(true)
}

impl Store {
    /// Each sweep and each start: what a crash or a closed Home left undone.
    ///
    /// # Errors
    /// When a Clear or a purge has not reached the ledger yet.
    pub async fn settle_moved_work(&self) -> Result<()> {
        let cleared = self.finish_work_clears(None).await;
        self.forget_work_of_purged_sessions().await?;
        cleared
    }

    /// Tell the actors of each Clear that they may not know, of one session or of
    /// all. Repeating it changes nothing. It sends nothing to an agent.
    ///
    /// # Errors
    /// When one of them could not be told. Its note stays, and so does the note of
    /// each one after it.
    pub async fn finish_work_clears(&self, session: Option<&str>) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(());
        };
        let _one = self.moved.clears.lock().await;
        let noted: Vec<(String, String, bool)> = sql::query_as(
            "SELECT substr(key, length(?1) + 1), value, \
                    EXISTS(SELECT 1 FROM sessions WHERE id = substr(key, length(?1) + 1)) \
             FROM settings WHERE key >= ?1 AND key < ?2 AND (?3 IS NULL OR key = ?1 || ?3) \
             ORDER BY key",
        )
        .bind(KEY)
        .bind("work_ledger:clear;")
        .bind(session)
        .fetch_all(&db.pool)
        .await?;
        for (session, note, exists) in noted {
            if exists {
                let cleared = serde_json::from_str(&note)?;
                self.tell_cleared(&session, cleared)
                    .await
                    .with_context(|| format!("clear the work of {session}"))?;
            }
            // Unless it was cleared again meanwhile.
            sql::query("DELETE FROM settings WHERE key = ?1 AND value = ?2")
                .bind(format!("{KEY}{session}"))
                .bind(note)
                .execute(&db.pool)
                .await?;
        }
        Ok(())
    }

    async fn tell_cleared(&self, session: &str, cleared: Cleared) -> Result<()> {
        let Cleared {
            calls_before_ms,
            at_ms,
            generation,
        } = cleared;
        // Whether a call stays on the list depends on its notice, so calls come first.
        let of = session.to_owned();
        let stay = self.stay::<CallTables>().await?;
        let home = stay.home().context("the calls are not in the ledger")?;
        let read = move |db: &_| calls::reads::to_clear(db, &of, calls_before_ms);
        for call in home.read::<CallTables, _>(read).await? {
            let commands = self.moved.calls.commands()?;
            commands.cleared(&call, calls_before_ms, generation).await?;
        }
        drop(stay);
        let of = session.to_owned();
        let stay = self.stay::<TaskTables>().await?;
        let home = stay.home().context("the tasks are not in the ledger")?;
        let read = move |db: &_| tasks::held(db, tasks::Of::Session(&of));
        for command in home.read::<TaskTables, _>(read).await? {
            if command.state.is_active() && command.created_at_ms <= at_ms {
                let commands = self.moved.task_commands.get()?;
                commands.stop(&command.command_id).await?;
            }
        }
        drop(stay);
        let of = session.to_owned();
        let stay = self.stay::<WorkflowTables>().await?;
        let home = stay.home().context("the workflows are not in the ledger")?;
        let read = move |db: &_| workflows::of_parent(db, &of);
        for run in home.read::<WorkflowTables, _>(read).await? {
            // It counts its own Clears, but only the first one makes a difference
            // once it is over.
            let known = run.clear_generation > 0 && !run.is_held();
            if !known && run.created_at_ms <= at_ms {
                let commands = self.moved.workflow_commands.get()?;
                commands.cleared(&run.workflow_id, at_ms).await?;
            }
        }
        drop(stay);
        self.notice_commands()?.clear(session, generation).await
    }

    /// What foreign keys do in the main Store: forget the work of sessions that were
    /// purged. Each sweep calls it, so nothing stays behind after a crash.
    ///
    /// # Errors
    /// When either place cannot be read, or the ledger cannot be written.
    pub async fn forget_work_of_purged_sessions(&self) -> Result<()> {
        self.forget_gone::<CallTables>(
            "SELECT parent FROM core_calls_records UNION SELECT parent FROM core_calls_approvals
             UNION SELECT parent FROM core_calls_prompts",
            &[
                "DELETE FROM core_calls_inputs WHERE parent=?1 AND NOT EXISTS(
                     SELECT 1 FROM core_calls_records WHERE parent=?1 AND active)",
                "DELETE FROM core_calls_sources WHERE parent=?1 AND NOT EXISTS(
                     SELECT 1 FROM core_calls_records WHERE parent=?1 AND active)",
                "DELETE FROM core_calls_approvals WHERE parent=?1",
                "DELETE FROM core_calls_prompts WHERE parent=?1",
                "DELETE FROM core_calls_records WHERE parent=?1 AND NOT active",
            ],
        )
        .await?;
        self.forget_gone::<TaskTables>(
            "SELECT DISTINCT session FROM core_tasks_commands",
            &["DELETE FROM core_tasks_commands WHERE session=?1 AND NOT held"],
        )
        .await?;
        self.forget_gone::<WorkflowTables>(
            "SELECT DISTINCT parent FROM core_workflows_runs",
            &[
                "DELETE FROM core_workflows_agents WHERE workflow IN (
                     SELECT workflow FROM core_workflows_runs WHERE parent=?1 AND NOT held)",
                "DELETE FROM core_workflows_receipts WHERE workflow IN (
                     SELECT workflow FROM core_workflows_runs WHERE parent=?1 AND NOT held)",
                "DELETE FROM core_workflows_events WHERE workflow IN (
                     SELECT workflow FROM core_workflows_runs WHERE parent=?1 AND NOT held)",
                "DELETE FROM core_workflows_runs WHERE parent=?1 AND NOT held",
            ],
        )
        .await?;
        self.forget_gone::<WatchTables>(
            "SELECT DISTINCT sender FROM core_watches_rows",
            &["DELETE FROM core_watches_rows WHERE sender=?1"],
        )
        .await?;
        self.forget_gone::<NoticeTables>(
            "SELECT DISTINCT session FROM core_notices_rows",
            &["DELETE FROM core_notices_rows WHERE session=?1"],
        )
        .await
    }

    async fn forget_gone<D: Domain>(
        &self,
        sessions: &'static str,
        forget: &'static [&'static str],
    ) -> Result<()> {
        let stay = self.stay::<D>().await?;
        let Some(home) = stay.home() else {
            return Ok(());
        };
        let sessions: Vec<String> = home
            .read::<D, _>(move |db| {
                let mut query = db.prepare(sessions)?;
                let all = query.query_map([], |row| row.get(0))?;
                Ok(all.collect::<Result<_, _>>()?)
            })
            .await?;
        let mut gone = Vec::new();
        for session in sessions {
            let exists: bool = main!(
                self,
                db,
                sql::query_scalar("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=$1)")
                    .bind(&session)
                    .fetch_one(&db.pool)
                    .await?
            );
            if !exists {
                gone.push(session);
            }
        }
        if gone.is_empty() {
            return Ok(());
        }
        home.write::<D, _>(move |tx| {
            for session in &gone {
                for statement in forget {
                    tx.execute(statement, [session])?;
                }
            }
            Ok(())
        })
        .await
    }
}
