//! Shared restore choice and session purge. Never put prompts, reports,
//! operation hashes or dispatch credentials into the operator's evidence.
use super::{
    Back, Connection, CoreTx, Result, Session, StorageBackend, Store, Workers, WorkersView,
    history, recovery, rows, rules, sql,
};
use crate::store::{Keep, ledger_place::Settle, session_lineage::purge_list::SessionRows};
use serde_json::{Value, json};
use std::collections::BTreeSet;

impl Settle for Workers {
    type With = BTreeSet<String>;
    const AFTER: &'static str = "Workers held on either side may still be running, even without a parent. They require confirmed cleanup. Unfinished turns have unknown outcomes. Displaced text remains in read-only worker history. Pending notices will not be sent again.";

    fn join(
        kept: WorkersView,
        other: Option<&WorkersView>,
        parents: &Self::With,
    ) -> Result<WorkersView> {
        history::join(kept, other, parents)
    }

    fn facts(rows: &WorkersView) -> Value {
        let sessions = rows.all_workers().map(|s| {
            json!({
                "worker": s.subagent_id, "parent": s.parent_session_id,
                "child": s.child_session_id, "possibly_running": rules::held(s), "last_turn": s.turn_count, "state": s.state, "cleanup": s.cleanup_state,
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
            "history_entries": rows.history.len(),
        })
    }

    fn copy(rows: &WorkersView) -> Result<Value> {
        Ok(Self::facts(rows))
    }

    fn loses(joined: &WorkersView, sides: &[&WorkersView]) -> Value {
        let lost = sides.iter().map(|side| {
            let sessions = side
                .all_workers()
                .filter(|s| !joined.all_workers().any(|kept| kept == *s));
            let turns = side
                .turns
                .iter()
                .filter(|t| joined.turn(&t.subagent_id, t.turn_seq) != Some(*t));
            let notices = side.notices.iter().filter(|n| !joined.notices.contains(n));
            json!({
                "sessions": sessions.map(|s| (&s.subagent_id,&s.child_session_id)).collect::<Vec<_>>(),
                "possibly_running": joined.all_workers().filter(|s|rules::held(s)).map(|s|(&s.subagent_id,&s.child_session_id)).collect::<Vec<_>>(),
                "turns": turns.map(|t| (&t.subagent_id, t.turn_seq)).collect::<Vec<_>>(),
                "notices": notices.map(|n| &n.completion_id).collect::<Vec<_>>(),
                "preserved_as": "recovered_text",
            })
        });
        json!(lost.collect::<Vec<_>>())
    }

    async fn change_main(db: &mut sqlx::SqliteConnection, rows: &WorkersView) -> Result<()> {
        // The shared choice transaction has removed the fence. A restored
        // Main can predate the worker, so an UPDATE alone would lose it.
        // A parent may have returned since an earlier choice. Replace the
        // detached set inside this same transaction so it cannot count twice.
        sql::query("DELETE FROM swarm_worker_cleanup")
            .execute(&mut *db)
            .await?;
        for table in Self::tables(rows)? {
            table.upsert(db).await?;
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
                     FROM core_swarm_workers_sessions
                     UNION SELECT json_extract(entry,'$.parent_session_id')
                     FROM core_swarm_workers_history ORDER BY 1";
        let mut stmt = db.prepare(query)?;
        Ok(stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn forget(tx: &CoreTx<'_, Self>, session: &str) -> Result<()> {
        tx.execute(
            "DELETE FROM core_swarm_workers_history
                    WHERE json_extract(entry,'$.parent_session_id')=?",
            [session],
        )?;
        let query = "SELECT entry FROM core_swarm_workers_sessions
                     WHERE json_extract(entry,'$.parent_session_id')=?";
        let mut stmt = tx.prepare(query)?;
        let workers = stmt
            .query_map([session], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for row in workers {
            let worker: Session = rows::decode(&row)?;
            let id = worker.subagent_id.clone();
            if rules::held(&worker) {
                // Main has already committed its purge. Keep only the cleanup
                // obligation so returning cannot recreate a missing parent's rows.
                let worker = recovery::detached(worker);
                let insert = "INSERT INTO core_swarm_workers_cleanup(identity,entry) VALUES(?,?)
                              ON CONFLICT(identity) DO UPDATE SET entry=excluded.entry";
                tx.execute(
                    insert,
                    [recovery::identity(&worker), serde_json::to_string(&worker)?],
                )?;
                tracing::warn!(session, worker = %worker.subagent_id, "worker still needs cleanup after purge");
            }
            for table in &Self::TABLES[..3] {
                tx.execute(&format!("DELETE FROM {table} WHERE id=?"), [&id])?;
            }
        }
        Ok(())
    }
}

impl Store {
    async fn worker_parents(&self) -> Result<BTreeSet<String>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            anyhow::bail!("workers require SQLite")
        };
        let ids: Vec<String> = sql::query_scalar("SELECT id FROM sessions")
            .fetch_all(&db.pool)
            .await?;
        Ok(ids.into_iter().collect())
    }

    /// # Errors
    /// When the main rows cannot be inspected.
    pub async fn swarm_workers_doubt(&self) -> Result<Option<Value>> {
        self.doubt::<Workers>(&self.worker_parents().await?).await
    }

    /// # Errors
    /// The operator must have seen these exact rows on both sides.
    pub async fn settle_swarm_workers(&self, keep: Keep, accept: &str) -> Result<()> {
        self.settle::<Workers>(keep, accept, &self.worker_parents().await?)
            .await
    }
}
