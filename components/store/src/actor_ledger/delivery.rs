//! The queue of committed input for actors: messages, wakes and the results
//! of their effects. The turn that takes an entry removes it in the same
//! transaction, so an entry is only ever retried while no turn has taken it.
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use super::{Attempt, EffectClass, ExecutionState, HomeWriter, core_rows, ledger::check_epoch};

/// What the host adds to a transition that it runs as a turn.
#[derive(Clone, Copy, Default)]
pub struct TurnMeta<'a> {
    /// The Pack component that evaluated the turn. An actor keeps its first.
    pub component: Option<&'a str>,
    /// The queue entry this turn takes.
    pub delivery: Option<i64>,
    /// The input and what the actor made of it, for its history. The ledger
    /// keeps the whole state instead if there is none.
    pub record: Option<&'a [u8]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryKind {
    Message,
    Wake,
    Effect,
}

impl DeliveryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Wake => "wake",
            Self::Effect => "effect",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Delivery {
    pub id: i64,
    /// Stable across attempts and restarts, and unique across restores.
    pub op_id: String,
    pub kind: DeliveryKind,
    pub actor: String,
    pub sender: String,
    /// The sender's scope. An actor of another scope refuses the turn.
    pub owner_scope: String,
    /// The recipient's component, or the sender's for a new actor.
    pub component: Option<String>,
    pub payload: Vec<u8>,
    /// When a wake was scheduled for.
    pub at_ms: i64,
    pub attempts: i64,
    /// The host's answer to a message that had no living recipient. The
    /// payload is the whole input.
    pub undelivered: bool,
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub struct ParkedDelivery {
    pub id: i64,
    pub kind: String,
    pub actor: String,
    pub attempts: i64,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeliveryCounts {
    pub pending: i64,
    pub parked: i64,
}

/// An unsettled effect of a kind the host handles.
#[derive(Clone, Debug)]
pub struct ScheduledEffect {
    pub attempt: Attempt,
    pub class: EffectClass,
    pub execution: ExecutionState,
    /// This generation may have reached the Provider.
    pub sent: bool,
    pub kind: String,
    pub component: String,
    pub actor: String,
    pub owner_scope: String,
    pub attempts: i64,
}

/// `error` text is for the operator. Bound what a failing Pack can store.
fn bounded(error: &str) -> String {
    error.chars().take(500).collect()
}

/// Install the queue. Entries committed before it existed were never
/// delivered, so queue them once, in commit order.
pub(super) fn install(tx: &Connection) -> Result<()> {
    let installed: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='deliveries')",
        [],
        |row| row.get(0),
    )?;
    tx.execute_batch(include_str!("delivery.sql"))?;
    if !installed {
        tx.execute_batch(
            "INSERT INTO deliveries(epoch,kind,receipt,recipient,payload,at_ms,due_at_ms)
             SELECT epoch,'message',m.receipt,recipient,payload,0,0
                FROM messages m CROSS JOIN home ORDER BY m.receipt,m.rowid;
             INSERT INTO deliveries(epoch,kind,receipt,recipient,payload,at_ms,due_at_ms)
             SELECT epoch,'wake',w.receipt,actor,payload,at_ms,at_ms
                FROM wakes w JOIN log USING(receipt) CROSS JOIN home ORDER BY w.receipt,w.rowid;",
        )?;
    }
    Ok(())
}

/// Why no turn can take a message to `recipient`, if none can.
fn unreachable(tx: &Connection, recipient: &str) -> Result<Option<&'static str>> {
    if core_rows::is_reserved(recipient) {
        return Ok(Some("recipient takes no messages"));
    }
    let deleted: bool = tx
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM deleted WHERE actor=?)")?
        .query_row([recipient], |row| row.get(0))?;
    Ok(deleted.then_some("recipient deleted"))
}

/// Queue a message, or the answer that nobody can receive it.
pub(super) fn send(
    tx: &Connection,
    receipt: i64,
    sender: &str,
    recipient: &str,
    payload: &[u8],
) -> Result<()> {
    match unreachable(tx, recipient)? {
        Some(reason) => return_to(tx, receipt, sender, recipient, reason, payload)?,
        None => {
            tx.prepare_cached("INSERT INTO messages VALUES(?,?,?)")?
                .execute(params![receipt, recipient, payload])?;
        }
    }
    Ok(())
}

fn return_to(
    tx: &Connection,
    receipt: i64,
    sender: &str,
    recipient: &str,
    reason: &str,
    payload: &[u8],
) -> Result<()> {
    let payload = serde_json::from_slice(payload)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(payload).into()));
    let answer = json!({
        "type": "matrix.undelivered", "recipient": recipient, "reason": reason, "payload": payload,
    });
    tx.execute(
        "INSERT INTO deliveries(epoch,kind,receipt,recipient,payload,at_ms,due_at_ms,undelivered)
         SELECT epoch,'message',?1,?2,?3,0,0,1 FROM home",
        params![receipt, sender, serde_json::to_vec(&answer)?],
    )?;
    Ok(())
}

/// Input to or from a deleted actor, after answering whoever still waits for
/// it. Repeated at every open, because an earlier release records deletions
/// without this queue.
pub(super) fn drop_deleted(tx: &Connection) -> Result<()> {
    let mut waiting = tx.prepare(
        "SELECT receipt,l.actor,recipient,payload FROM deliveries JOIN log l USING(receipt)
         WHERE kind='message' AND undelivered=0 AND recipient IN (SELECT actor FROM deleted)
            AND l.actor NOT IN (SELECT actor FROM deleted) ORDER BY id",
    )?;
    let waiting: Vec<(i64, String, String, Vec<u8>)> = waiting
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<Result<_, _>>()?;
    for (receipt, sender, recipient, payload) in waiting {
        // Core made the deletion and needs no answer.
        if !core_rows::is_core(&sender) {
            send(tx, receipt, &sender, &recipient, &payload)?;
        }
    }
    tx.execute(
        "DELETE FROM deliveries WHERE recipient IN (SELECT actor FROM deleted)
         OR receipt IN (SELECT receipt FROM log JOIN deleted USING(actor))",
        [],
    )?;
    Ok(())
}

/// The component that evaluates `actor`, or None before its first turn.
pub fn component_of(db: &Connection, actor: &str) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT component FROM actor_components WHERE actor=?",
            [actor],
            |row| row.get(0),
        )
        .optional()?)
}

/// Call after the actor's row and before the commit.
pub(super) fn record_turn(tx: &Connection, actor: &str, meta: TurnMeta<'_>) -> Result<()> {
    if let Some(component) = meta.component {
        tx.execute(
            "INSERT OR IGNORE INTO actor_components VALUES(?,?)",
            params![actor, component],
        )?;
        ensure!(
            component_of(tx, actor)?.as_deref() == Some(component),
            "component mismatch"
        );
    }
    if let Some(id) = meta.delivery {
        ensure!(
            tx.execute(
                "DELETE FROM deliveries WHERE id=? AND recipient=? AND parked=0",
                params![id, actor],
            )? == 1,
            "delivery already taken"
        );
    }
    Ok(())
}

/// Queue an effect's result for its actor, in the settling transaction.
pub(super) fn report(tx: &Connection, effect_id: &str, payload: &[u8]) -> Result<()> {
    tx.execute(
        "INSERT INTO deliveries(epoch,kind,receipt,recipient,payload,at_ms,due_at_ms)
         SELECT epoch,'effect',receipt,actor,?2,0,0
         FROM effects JOIN log USING(receipt) CROSS JOIN home WHERE effect_id=?1",
        params![effect_id, payload],
    )?;
    tx.execute(
        "INSERT INTO effect_schedule(effect_id,reported) VALUES(?,1)
         ON CONFLICT(effect_id) DO UPDATE SET reported=1",
        [effect_id],
    )?;
    Ok(())
}

impl HomeWriter {
    /// At most one due entry per actor, oldest first.
    pub fn due_deliveries(&self, now: i64, limit: usize) -> Result<Vec<Delivery>> {
        let mut query = self.db.prepare_cached(
            "SELECT d.id,d.epoch,d.kind,d.recipient,l.actor,sender.owner_scope,
                coalesce(rc.component,CASE WHEN recipient.actor IS NULL THEN sc.component END),
                d.payload,d.at_ms,d.attempts,d.undelivered
             FROM deliveries d JOIN log l USING(receipt) JOIN actors sender ON sender.actor=l.actor
                LEFT JOIN actors recipient ON recipient.actor=d.recipient
                LEFT JOIN actor_components rc ON rc.actor=d.recipient
                LEFT JOIN actor_components sc ON sc.actor=l.actor
             WHERE d.parked=0 AND d.due_at_ms<=?1 AND d.id=(SELECT id FROM deliveries first
                WHERE first.recipient=d.recipient AND first.parked=0 AND first.due_at_ms<=?1
                ORDER BY first.due_at_ms,first.id LIMIT 1)
             ORDER BY d.due_at_ms,d.id LIMIT ?2",
        )?;
        let rows = query.query_map(params![now, i64::try_from(limit)?], |row| {
            let id: i64 = row.get(0)?;
            let epoch: i64 = row.get(1)?;
            let kind = match row.get::<_, String>(2)?.as_str() {
                "message" => DeliveryKind::Message,
                "wake" => DeliveryKind::Wake,
                _ => DeliveryKind::Effect,
            };
            Ok(Delivery {
                id,
                op_id: format!("matrix.{}.{epoch}.{id}", kind.as_str()),
                kind,
                actor: row.get(3)?,
                sender: core_rows::shown(row.get(4)?),
                owner_scope: row.get(5)?,
                component: row.get(6)?,
                payload: row.get(7)?,
                at_ms: row.get(8)?,
                attempts: row.get(9)?,
                undelivered: row.get(10)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// When the queue next has something to do.
    pub fn next_delivery_at(&self) -> Result<Option<i64>> {
        Ok(self.db.query_row(
            "SELECT min(due_at_ms) FROM deliveries WHERE parked=0",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn delivery_counts(&self) -> Result<DeliveryCounts> {
        Ok(self.db.query_row(
            "SELECT count(*)-coalesce(sum(parked),0),coalesce(sum(parked),0) FROM deliveries",
            [],
            |row| {
                Ok(DeliveryCounts {
                    pending: row.get(0)?,
                    parked: row.get(1)?,
                })
            },
        )?)
    }

    /// Try `id` again at `due_at_ms`. Only a failure `attempts` counts
    /// towards parking; an entry a turn has taken meanwhile is gone.
    pub fn delivery_failed(
        &mut self,
        id: i64,
        attempts: i64,
        due_at_ms: i64,
        park: bool,
        error: &str,
    ) -> Result<()> {
        self.db.execute(
            "UPDATE deliveries SET attempts=?2,due_at_ms=?3,parked=?4,error=?5 WHERE id=?1",
            params![id, attempts, due_at_ms, park, bounded(error)],
        )?;
        Ok(())
    }

    /// The turn for `id` had already committed.
    pub fn delivery_done(&mut self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM deliveries WHERE id=?", [id])?;
        Ok(())
    }

    pub fn parked_deliveries(&self, limit: usize) -> Result<Vec<ParkedDelivery>> {
        let mut query = self.db.prepare(
            "SELECT id,kind,recipient,attempts,error FROM deliveries WHERE parked=1
             ORDER BY id LIMIT ?",
        )?;
        let rows = query.query_map([i64::try_from(limit)?], |row| {
            Ok(ParkedDelivery {
                id: row.get(0)?,
                kind: row.get(1)?,
                actor: row.get(2)?,
                attempts: row.get(3)?,
                error: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Queue a parked entry again, or drop it. False if it is not parked.
    pub fn resolve_parked(&mut self, id: i64, retry: bool) -> Result<bool> {
        let sql = if retry {
            "UPDATE deliveries SET parked=0,attempts=0,due_at_ms=0 WHERE id=? AND parked=1"
        } else {
            "DELETE FROM deliveries WHERE id=? AND parked=1"
        };
        Ok(self.db.execute(sql, [id])? == 1)
    }

    /// Unsettled effects whose component and payload `kind` the host handles.
    /// `handled` holds those pairs. Everything else is left alone.
    pub fn due_effects(
        &self,
        handled: &[(&str, &str)],
        now: i64,
        limit: usize,
    ) -> Result<Vec<ScheduledEffect>> {
        let mut query = self.db.prepare_cached(
            "WITH pending AS (
                SELECT e.*,l.actor,CASE WHEN json_valid(CAST(e.payload AS TEXT))
                    THEN json_extract(CAST(e.payload AS TEXT),'$.kind') END AS kind
                FROM effects e JOIN log l USING(receipt)
                WHERE e.charged IS NULL AND e.execution<>'Running'
                    AND l.actor NOT IN (SELECT actor FROM deleted))
             SELECT p.effect_id,h.epoch,p.attempt_generation,p.class,p.execution,
                p.sent_generation IS p.attempt_generation,p.kind,p.actor,a.owner_scope,
                coalesce(s.attempts,0),c.component
             FROM pending p JOIN actors a USING(actor) JOIN actor_components c USING(actor)
                CROSS JOIN home h LEFT JOIN effect_schedule s USING(effect_id)
             WHERE coalesce(s.reported,0)=0 AND coalesce(s.due_at_ms,0)<=?1
                AND EXISTS(SELECT 1 FROM json_each(?2) k
                    WHERE k.value->>0=c.component AND k.value->>1=p.kind)
             ORDER BY p.receipt,p.effect_id LIMIT ?3",
        )?;
        let handled = serde_json::to_string(handled)?;
        let rows = query.query_map(params![now, handled, i64::try_from(limit)?], |row| {
            Ok(ScheduledEffect {
                attempt: Attempt {
                    effect_id: row.get(0)?,
                    home_epoch: row.get(1)?,
                    attempt_generation: row.get(2)?,
                },
                class: super::effects::class(row.get(3)?)?,
                execution: super::effects::execution(&row.get::<_, String>(4)?)?,
                sent: row.get(5)?,
                kind: row.get(6)?,
                actor: row.get(7)?,
                owner_scope: row.get(8)?,
                attempts: row.get(9)?,
                component: row.get(10)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn effect_failed(&mut self, id: &str, due_at_ms: i64, error: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO effect_schedule(effect_id,attempts,due_at_ms,error) VALUES(?1,1,?2,?3)
             ON CONFLICT(effect_id) DO UPDATE SET attempts=attempts+1,due_at_ms=?2,error=?3",
            params![id, due_at_ms, bounded(error)],
        )?;
        Ok(())
    }

    /// Tell the actor once that an abandoned effect's outcome is unknown.
    /// The effect keeps its outcome and reservation.
    pub fn report_abandoned(&mut self, attempt: &Attempt, payload: &[u8]) -> Result<()> {
        let tx = self.immediate()?;
        check_epoch(&tx, attempt.home_epoch)?;
        ensure!(
            tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM effects LEFT JOIN effect_schedule USING(effect_id)
                 WHERE effect_id=? AND execution='Abandoned' AND charged IS NULL
                 AND coalesce(reported,0)=0)",
                [&attempt.effect_id],
                |row| row.get::<_, bool>(0),
            )?,
            "effect not abandoned"
        );
        report(&tx, &attempt.effect_id, payload)?;
        tx.commit()?;
        Ok(())
    }
}
