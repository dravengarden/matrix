//! Shared restore choice and session purge. Never put prompts, reports,
//! operation hashes or dispatch credentials into the operator's evidence.
use super::*;
use crate::store::{Keep, ledger_place::Settle, session_lineage::purge_list::SessionRows};
use serde_json::{Value, json};

impl Settle for Workers {
    type With = ();
    const AFTER: &'static str = "Active workers require cleanup. Unfinished turns have unknown outcomes. Pending notices will not be sent again.";

    fn join(kept: WorkersView, other: Option<&WorkersView>, (): &()) -> Result<WorkersView> {
        Ok(rules::uncertain(kept, other))
    }

    fn facts(rows: &WorkersView) -> Value {
        let sessions = rows.sessions.iter().map(|s| {
            json!({
                "worker": s.subagent_id, "parent": s.parent_session_id,
                "child": s.child_session_id, "state": s.state, "cleanup": s.cleanup_state,
            })
        });
        let turns = rows.turns.iter().map(|t| json!({
            "worker": t.subagent_id, "turn": t.turn_seq, "state": t.state, "cancel": t.cancel_state,
        }));
        let notices = rows.notices.iter().map(|n| {
            json!({
                "completion": n.completion_id, "state": n.state,
                "claimed": n.dispatch_started_at_ms.is_some(), "echo": n.echo_seq,
            })
        });
        json!({
            "sessions": sessions.collect::<Vec<_>>(),
            "turns": turns.collect::<Vec<_>>(),
            "notices": notices.collect::<Vec<_>>(),
        })
    }

    fn copy(rows: &WorkersView) -> Result<Value> {
        Ok(Self::facts(rows))
    }

    fn loses(joined: &WorkersView, sides: &[&WorkersView]) -> Value {
        let lost = sides.iter().map(|side| {
            let sessions = side
                .sessions
                .iter()
                .filter(|s| joined.session(&s.subagent_id) != Some(*s));
            let turns = side
                .turns
                .iter()
                .filter(|t| joined.turn(&t.subagent_id, t.turn_seq) != Some(*t));
            let notices = side.notices.iter().filter(|n| !joined.notices.contains(n));
            json!({
                "sessions": sessions.map(|s| &s.subagent_id).collect::<Vec<_>>(),
                "turns": turns.map(|t| (&t.subagent_id, t.turn_seq)).collect::<Vec<_>>(),
                "notices": notices.map(|n| &n.completion_id).collect::<Vec<_>>(),
            })
        });
        json!(lost.collect::<Vec<_>>())
    }

    async fn change_main(db: &mut sqlx::SqliteConnection, rows: &WorkersView) -> Result<()> {
        for s in &rows.sessions {
            sql::query("UPDATE subagent_sessions SET state=?, cleanup_state=?, killed_at_ms=? WHERE subagent_id=?")
                .bind(s.state.as_str())
                .bind(s.cleanup_state.as_str())
                .bind(s.killed_at_ms)
                .bind(&s.subagent_id)
                .execute(&mut *db)
                .await?;
        }
        for t in &rows.turns {
            let update =
                "UPDATE subagent_turns SET state=?, error=?, finished_at_ms=?, cancel_state=?,
                          cancel_operation_id=?, cancel_requested_at_ms=?, cancel_error=?
                          WHERE subagent_id=? AND turn_seq=?";
            sql::query(update)
                .bind(t.state.as_str())
                .bind(&t.error)
                .bind(t.finished_at_ms)
                .bind(&t.cancel_state)
                .bind(&t.cancel_operation_id)
                .bind(t.cancel_requested_at_ms)
                .bind(&t.cancel_error)
                .bind(&t.subagent_id)
                .bind(t.turn_seq)
                .execute(&mut *db)
                .await?;
        }
        for n in &rows.notices {
            let echo = n.echo_seq.map(i64::try_from).transpose()?;
            let update = "UPDATE subagent_notices SET state=?, reason=?, dispatch_started_at_ms=?,
                          dispatch_command_id=?, dispatch_worker_epoch=?, echo_seq=? WHERE completion_id=?";
            sql::query(update)
                .bind(n.state.code())
                .bind(&n.reason)
                .bind(n.dispatch_started_at_ms)
                .bind(&n.dispatch_command_id)
                .bind(&n.dispatch_worker_epoch)
                .bind(echo)
                .bind(&n.completion_id)
                .execute(&mut *db)
                .await?;
        }
        Ok(())
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        for table in Self::TABLES {
            tx.execute(&format!("DELETE FROM {table}"), [])?;
        }
        Ok(())
    }
}

impl SessionRows for Workers {
    fn sessions(db: &Connection) -> Result<Vec<String>> {
        let query = "SELECT DISTINCT json_extract(entry,'$.parent_session_id')
                     FROM core_swarm_workers_sessions ORDER BY 1";
        let mut stmt = db.prepare(query)?;
        Ok(stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn forget(tx: &CoreTx<'_, Self>, session: &str) -> Result<()> {
        let query = "SELECT entry FROM core_swarm_workers_sessions
                     WHERE json_extract(entry,'$.parent_session_id')=?";
        let mut stmt = tx.prepare(query)?;
        let workers = stmt
            .query_map([session], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for row in workers {
            let worker: Session = rows::decode(&row)?;
            ensure!(!rules::held(&worker), "worker cleanup is still open");
            for table in &Self::TABLES[..3] {
                tx.execute(
                    &format!("DELETE FROM {table} WHERE id=?"),
                    [&worker.subagent_id],
                )?;
            }
        }
        Ok(())
    }
}

impl Store {
    /// # Errors
    /// When the main rows cannot be inspected.
    pub async fn swarm_workers_doubt(&self) -> Result<Option<Value>> {
        self.doubt::<Workers>(&()).await
    }

    /// # Errors
    /// The operator must have seen these exact rows on both sides.
    pub async fn settle_swarm_workers(&self, keep: Keep, accept: &str) -> Result<()> {
        self.settle::<Workers>(keep, accept, &()).await
    }
}
