//! Home-only changes. A lost reply never authorizes another send.
use super::*;
use crate::store::subagents::{SettleSubagentTurn, SubagentState};
use rusqlite::{OptionalExtension as _, params};

type Tx<'a> = CoreTx<'a, Workers>;

fn active(tx: &Tx<'_>, id: &str) -> Result<Option<(Session, Turn)>> {
    let text: Option<String> = tx
        .query_row(
            "SELECT entry FROM core_swarm_workers_sessions WHERE id=?",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(text) = text else { return Ok(None) };
    let s: Session = rows::decode(&text)?;
    if s.state != SubagentState::Running {
        return Ok(None);
    }
    let turn: String = tx.query_row(
        "SELECT entry FROM core_swarm_workers_turns WHERE id=? AND seq=?",
        params![id, s.active_turn_seq],
        |r| r.get(0),
    )?;
    Ok(Some((s, rows::decode(&turn)?)))
}

fn save_turn(tx: &Tx<'_>, t: &Turn) -> Result<()> {
    tx.execute(
        "UPDATE core_swarm_workers_turns SET entry=? WHERE id=? AND seq=?",
        params![serde_json::to_string(t)?, t.subagent_id, t.turn_seq],
    )?;
    Ok(())
}

impl Store {
    async fn change_worker<T: Send + 'static>(
        &self,
        change: impl FnOnce(&Tx<'_>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let place = self.worker_place().await?;
        place
            .home()
            .context("workers have not moved")?
            .write::<Workers, _>(change)
            .await
    }

    /// # Errors
    /// Unavailable Home or invalid active turn. A stale request returns None.
    pub async fn swarm_worker_cancel(
        &self,
        parent: String,
        id: String,
        change: Cancellation,
    ) -> Result<Option<Turn>> {
        self.change_worker(move |tx| {
            let Some((s, mut t)) = active(tx, &id)? else {
                return Ok(None);
            };
            if s.parent_session_id != parent || !change.apply(&s, &mut t) {
                return Ok(None);
            }
            save_turn(tx, &t)?;
            Ok(Some(t))
        })
        .await
    }

    /// # Errors
    /// The result, cancellation settlement and notice must commit together.
    pub async fn settle_swarm_worker(&self, req: SettleSubagentTurn) -> Result<Option<Session>> {
        self.change_worker(move |tx|{
            let Some((mut s,mut t))=active(tx,&req.subagent_id)? else{return Ok(None)};
            if t.turn_seq!=req.expected_turn_seq{return Ok(None);}
            let notice=rules::settle(req,&mut s,&mut t);
            tx.execute("UPDATE core_swarm_workers_sessions SET entry=? WHERE id=?",params![serde_json::to_string(&s)?,s.subagent_id])?;
            save_turn(tx,&t)?;
            if let Some(n)=notice{
                tx.execute("INSERT INTO core_swarm_workers_notices VALUES(?,?,?,?) ON CONFLICT(completion) DO NOTHING",
                    params![n.completion_id,n.subagent_id,n.turn_seq,serde_json::to_string(&n)?])?;
            }
            Ok(Some(s))
        }).await
    }

    /// Only a successful new Claim permits dispatch. The caller supplies the
    /// current parent generation while holding its Clear lock.
    /// # Errors
    /// Any uncertain result requires reconciliation.
    pub async fn swarm_worker_notice(
        &self,
        parent: String,
        generation: i64,
        completion: String,
        command: String,
        change: Delivery,
        now: i64,
    ) -> Result<bool> {
        self.change_worker(move |tx| {
            let text: Option<String> = tx
                .query_row(
                    "SELECT entry FROM core_swarm_workers_notices WHERE completion=?",
                    [&completion],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(text) = text else { return Ok(false) };
            let mut n: Notice = rows::decode(&text)?;
            if n.parent_session_id != parent
                || n.clear_generation != generation
                || !change.apply(&mut n, &command, now)
            {
                return Ok(false);
            }
            tx.execute(
                "UPDATE core_swarm_workers_notices SET entry=? WHERE completion=?",
                params![serde_json::to_string(&n)?, completion],
            )?;
            Ok(true)
        })
        .await
    }
}
