//! The queue of committed input for actors: messages, wakes and the results
//! of their effects. The turn that takes an entry removes it in the same
//! transaction, so an entry is only ever retried while no turn has taken it.
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use super::{
    Attempt, Authority, Effect, EffectClass, ExecutionState, HoldReason, HomeWriter, Lane,
    ResourceBinding, Source, core_rows, effects, guard,
    ledger::{check_epoch, now_ms},
    resources,
};

/// Entries of deleted actors that one commit clears, and their payload.
const STEP: usize = 256;
const STEP_BYTES: usize = 1024 * 1024;

/// What the host adds to a transition that it runs as a turn.
#[derive(Clone, Default)]
pub struct TurnMeta<'a> {
    /// The Pack component that evaluated the turn. An actor keeps its first.
    pub component: Option<&'a str>,
    /// The queue entry this turn takes.
    pub delivery: Option<i64>,
    /// Who asks, if it takes none.
    pub source: Source,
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

/// An effect that nobody tries again before [`HomeWriter::release_effect`].
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub struct HeldEffect {
    pub effect: String,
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

/// What brings no result this often is held, after about a day. Then only the operator
/// starts it again.
pub const MOST_TRIES: i64 = 300;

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

/// An entry that no turn may take, because its actor or sender is deleted.
const FENCED: &str = "(d.recipient IN (SELECT actor FROM deleted)
    OR EXISTS(SELECT 1 FROM log s JOIN deleted USING(actor) WHERE s.receipt=d.receipt))";

/// What is left of deleted actors in the queue and the tables that fed it.
/// Repeated at every open and prune, because an earlier release records
/// deletions without this queue.
const OF_DELETED: &str = "(recipient IN (SELECT actor FROM deleted)
    OR receipt IN (SELECT receipt FROM log JOIN deleted USING(actor)))";
const WAKES_OF_DELETED: &str = "receipt IN (SELECT receipt FROM log JOIN deleted USING(actor))";

pub(super) fn has_deleted(db: &Connection) -> Result<bool> {
    let left: bool = db.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM deliveries WHERE {OF_DELETED})
                OR EXISTS(SELECT 1 FROM messages WHERE {OF_DELETED})
                OR EXISTS(SELECT 1 FROM wakes WHERE {WAKES_OF_DELETED})"
        ),
        [],
        |row| row.get(0),
    )?;
    Ok(left || effects::has_deleted(db)?)
}

/// Clear one bounded step of that, answering whoever still waits for a
/// deleted actor. Until its turn comes an entry is fenced.
pub(super) fn drop_deleted(tx: &Connection) -> Result<()> {
    effects::cancel_deleted(tx, STEP)?;
    let mut entries = tx.prepare(&format!(
        "SELECT id,receipt,l.actor,recipient,payload,kind='message' AND undelivered=0
            AND l.actor NOT IN (SELECT actor FROM deleted)
         FROM deliveries JOIN log l USING(receipt) WHERE {OF_DELETED} ORDER BY id LIMIT {STEP}"
    ))?;
    let mut rows = entries.query([])?;
    let mut taken = Vec::new();
    let mut bytes = 0;
    while bytes < STEP_BYTES
        && let Some(row) = rows.next()?
    {
        let payload: Vec<u8> = row.get(4)?;
        bytes += payload.len();
        let (sender, recipient): (String, String) = (row.get(2)?, row.get(3)?);
        let answer: bool = row.get(5)?;
        taken.push((row.get(0)?, row.get(1)?, sender, recipient, payload, answer));
    }
    let taken: Vec<(i64, i64, String, String, Vec<u8>, bool)> = taken;
    for (id, receipt, sender, recipient, payload, answer) in taken {
        // Core made the deletion and needs no answer.
        if answer && !core_rows::is_core(&sender) {
            send(tx, receipt, &sender, &recipient, &payload)?;
        }
        tx.prepare_cached("DELETE FROM deliveries WHERE id=?")?
            .execute([id])?;
    }
    for (table, condition) in [("messages", OF_DELETED), ("wakes", WAKES_OF_DELETED)] {
        tx.execute(
            &format!(
                "DELETE FROM {table} WHERE rowid IN
                 (SELECT rowid FROM {table} WHERE {condition} LIMIT {STEP})"
            ),
            [],
        )?;
    }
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
pub(super) fn record_turn(tx: &Connection, actor: &str, meta: &TurnMeta<'_>) -> Result<()> {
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
    let actor = tx
        .prepare_cached("SELECT actor FROM effects JOIN log USING(receipt) WHERE effect_id=?")?
        .query_row([effect_id], |row| row.get(0))?;
    let source = Source::Effects;
    guard::pay(tx, &Lane { actor, source }, guard::cost(payload), now_ms())
}

/// The actors a query is about, by how their names start.
#[derive(Clone, Copy)]
pub enum Recipients<'a> {
    All,
    Of(&'a [&'a str]),
    NotOf(&'a [&'a str]),
}

impl Recipients<'_> {
    /// The prefixes as JSON, and whether a name must have one of them.
    fn parameters(self) -> Result<(String, bool)> {
        let (prefixes, wanted): (&[&str], bool) = match self {
            Self::All => (&[], false),
            Self::Of(prefixes) => (prefixes, true),
            Self::NotOf(prefixes) => (prefixes, false),
        };
        Ok((serde_json::to_string(prefixes)?, wanted))
    }
}

/// Queries over committed work, on a reader or inside an open write.
pub trait LedgerReads {
    fn db(&self) -> &Connection;

    /// At most one due entry per actor: its first. The actors come in the order in
    /// which these were queued. What waits, a wake or a retry too, is then behind
    /// fewer and fewer, however many new messages others get. Their due times say
    /// nothing here, as a message has none.
    fn due_deliveries(&self, now: i64, limit: usize) -> Result<Vec<Delivery>> {
        self.due_deliveries_to(Recipients::All, now, limit)
    }

    fn due_deliveries_to(
        &self,
        to: Recipients<'_>,
        now: i64,
        limit: usize,
    ) -> Result<Vec<Delivery>> {
        let eligible = guard::eligible();
        let mut query = self.db().prepare_cached(&format!(
            "SELECT d.id,d.epoch,d.kind,d.recipient,l.actor,sender.owner_scope,
                coalesce(rc.component,CASE WHEN recipient.actor IS NULL THEN sc.component END),
                d.payload,d.at_ms,d.attempts,d.undelivered
             FROM deliveries d JOIN log l USING(receipt) JOIN actors sender ON sender.actor=l.actor
                LEFT JOIN actors recipient ON recipient.actor=d.recipient
                LEFT JOIN actor_components rc ON rc.actor=d.recipient
                LEFT JOIN actor_components sc ON sc.actor=l.actor
             WHERE d.parked=0 AND d.due_at_ms<=?1
                AND EXISTS(SELECT 1 FROM json_each(?3) p
                    WHERE substr(d.recipient,1,length(p.value))=p.value)=?4
                AND d.recipient NOT IN (SELECT actor FROM deleted)
                AND d.id=(SELECT id FROM deliveries first
                WHERE first.recipient=d.recipient AND first.parked=0 AND first.due_at_ms<=?1
                    AND NOT EXISTS(SELECT 1 FROM log s JOIN deleted USING(actor)
                        WHERE s.receipt=first.receipt)
                    AND {eligible}
                ORDER BY first.due_at_ms,first.id LIMIT 1)
             ORDER BY d.id LIMIT ?2"
        ))?;
        let (prefixes, wanted) = to.parameters()?;
        let limit = i64::try_from(limit)?;
        let rows = query.query_map(params![now, limit, prefixes, wanted], |row| {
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

    /// When the next entry comes due that is not yet due at `now`.
    fn next_delivery_after(&self, to: Recipients<'_>, now: i64) -> Result<Option<i64>> {
        let sql = format!(
            "SELECT due_at_ms FROM deliveries d WHERE parked=0 AND due_at_ms>?1
                AND EXISTS(SELECT 1 FROM json_each(?2) p
                    WHERE substr(d.recipient,1,length(p.value))=p.value)=?3
                AND NOT {FENCED} ORDER BY due_at_ms,id LIMIT 1"
        );
        let (prefixes, wanted) = to.parameters()?;
        let mut query = self.db().prepare_cached(&sql)?;
        let next = query.query_row(params![now, prefixes, wanted], |row| row.get(0));
        // What is due in a slowed lane comes with the next point of that lane.
        let slowed = guard::next_after(self.db(), now)?;
        Ok(next.optional()?.into_iter().chain(slowed).min())
    }

    fn delivery_counts(&self) -> Result<DeliveryCounts> {
        Ok(self.db().query_row(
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

    fn parked_deliveries(&self, limit: usize) -> Result<Vec<ParkedDelivery>> {
        let mut query = self.db().prepare(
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

    /// Unsettled effects that failed [`MOST_TRIES`] times.
    fn held_effects(&self, limit: usize) -> Result<Vec<HeldEffect>> {
        let mut query = self.db().prepare(
            "SELECT s.effect_id,l.actor,s.attempts,s.error FROM effect_schedule s
                JOIN effects e USING(effect_id) JOIN log l USING(receipt)
             WHERE s.attempts>=? AND e.charged IS NULL
                AND l.actor NOT IN (SELECT actor FROM deleted)
             ORDER BY e.receipt,s.effect_id LIMIT ?",
        )?;
        let rows = query.query_map(params![MOST_TRIES, i64::try_from(limit)?], |row| {
            Ok(HeldEffect {
                effect: row.get(0)?,
                actor: row.get(1)?,
                attempts: row.get(2)?,
                error: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Unsettled effects whose component and payload `kind` the host handles.
    /// `handled` holds those pairs. Everything else is left alone.
    fn due_effects(
        &self,
        handled: &[(&str, &str)],
        now: i64,
        limit: usize,
    ) -> Result<Vec<ScheduledEffect>> {
        let mut query = self.db().prepare_cached(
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
                AND coalesce(s.attempts,0)<?4
                AND EXISTS(SELECT 1 FROM json_each(?2) k
                    WHERE k.value->>0=c.component AND k.value->>1=p.kind)
             ORDER BY p.receipt,p.effect_id LIMIT ?3",
        )?;
        let handled = serde_json::to_string(handled)?;
        let rows = query.query_map(
            params![now, handled, i64::try_from(limit)?, MOST_TRIES],
            |row| {
                Ok(ScheduledEffect {
                    attempt: Attempt {
                        effect_id: row.get(0)?,
                        home_epoch: row.get(1)?,
                        attempt_generation: row.get(2)?,
                    },
                    class: effects::class(row.get(3)?)?,
                    execution: effects::execution(&row.get::<_, String>(4)?)?,
                    sent: row.get(5)?,
                    kind: row.get(6)?,
                    actor: row.get(7)?,
                    owner_scope: row.get(8)?,
                    attempts: row.get(9)?,
                    component: row.get(10)?,
                })
            },
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// `id` as the holder of `auth` may see it. The ledger's own check only;
    /// the host also checks its device floors.
    fn effect(&self, auth: Authority<'_>, id: &str) -> Result<Effect> {
        effects::find(self.db(), auth, id)
    }

    fn validate_binding(&self, binding: &ResourceBinding) -> Result<()> {
        resources::validate(self.db(), binding, now_ms()).map(|_| ())
    }
}

impl LedgerReads for Connection {
    fn db(&self) -> &Connection {
        self
    }
}

impl LedgerReads for HomeWriter {
    fn db(&self) -> &Connection {
        &self.db
    }
}

/// Whether the entry is parked, or gone.
fn is_parked(tx: &Connection, id: i64) -> Result<bool> {
    let parked = tx
        .query_row("SELECT parked FROM deliveries WHERE id=?", [id], |row| {
            row.get(0)
        })
        .optional()?;
    Ok(parked.unwrap_or(true))
}

const fn tried_out(reason: HoldReason, points: i64) -> guard::Zero {
    guard::Zero {
        reason,
        points,
        until_ms: None,
        enforced: true,
    }
}

/// Owe the owner a word about an entry that is parked.
fn entry_alarm(tx: &Connection, id: i64, reason: HoldReason, tries: i64) -> Result<()> {
    let actor: String =
        tx.query_row("SELECT recipient FROM deliveries WHERE id=?", [id], |row| {
            row.get(0)
        })?;
    let source = guard::lane_of(tx, id, &actor)?.map(|lane| lane.source.key());
    let lane = (actor.as_str(), source.as_deref().unwrap_or_default());
    guard::alarm(tx, lane, tried_out(reason, tries), None, now_ms())
}

impl HomeWriter {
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
        let tx = self.immediate()?;
        let parks = park && !is_parked(&tx, id)?;
        tx.execute(
            "UPDATE deliveries SET attempts=?2,due_at_ms=?3,parked=?4,error=?5 WHERE id=?1",
            params![id, attempts, due_at_ms, park, bounded(error)],
        )?;
        if parks {
            entry_alarm(&tx, id, HoldReason::FailedTurns, attempts)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// `id` could not be tried, through no fault of its own. The first time it waits
    /// `delay_ms`, then twice as long each time, up to `most_ms`. After [`MOST_TRIES`] it
    /// is parked. True if this call parked it.
    pub fn delivery_unavailable(
        &mut self,
        id: i64,
        (delay_ms, most_ms): (i64, i64),
        error: &str,
    ) -> Result<bool> {
        let tx = self.immediate()?;
        if is_parked(&tx, id)? {
            return Ok(false);
        }
        let tries: i64 = tx.query_row(
            "INSERT INTO guard_tries VALUES(?,1)
             ON CONFLICT(delivery) DO UPDATE SET unavailable=unavailable+1 RETURNING unavailable",
            [id],
            |row| row.get(0),
        )?;
        let delay = delay_ms.saturating_mul(1 << (tries - 1).clamp(0, 30));
        let park = tries >= MOST_TRIES;
        let error = if park {
            format!("not tried after {tries} attempts: {error}")
        } else {
            error.into()
        };
        tx.execute(
            "UPDATE deliveries SET due_at_ms=?2,parked=?3,error=?4 WHERE id=?1",
            params![id, now_ms() + delay.min(most_ms), park, bounded(&error)],
        )?;
        if park {
            entry_alarm(&tx, id, HoldReason::Attempts, tries)?;
        }
        tx.commit()?;
        Ok(park)
    }

    /// The turn for `id` had already committed.
    pub fn delivery_done(&mut self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM deliveries WHERE id=?", [id])?;
        Ok(())
    }

    /// Queue a parked entry again, or drop it. False if it is not parked.
    pub fn resolve_parked(&mut self, id: i64, retry: bool) -> Result<bool> {
        let sql = if retry {
            "UPDATE deliveries SET parked=0,attempts=0,due_at_ms=0 WHERE id=? AND parked=1"
        } else {
            "DELETE FROM deliveries WHERE id=? AND parked=1"
        };
        let tx = self.immediate()?;
        let resolved = tx.execute(sql, [id])? == 1;
        if resolved {
            tx.execute("DELETE FROM guard_tries WHERE delivery=?", [id])?;
        }
        tx.commit()?;
        self.work_queued |= resolved && retry;
        Ok(resolved)
    }

    /// After [`MOST_TRIES`] nobody looks at it again until [`Self::release_effect`].
    /// Its outcome stays what it was: a limit proves nothing.
    pub fn effect_failed(&mut self, id: &str, due_at_ms: i64, error: &str) -> Result<()> {
        let tx = self.immediate()?;
        let attempts: i64 = tx.query_row(
            "INSERT INTO effect_schedule(effect_id,attempts,due_at_ms,error) VALUES(?1,1,?2,?3)
             ON CONFLICT(effect_id) DO UPDATE SET attempts=attempts+1,due_at_ms=?2,error=?3
             RETURNING attempts",
            params![id, due_at_ms, bounded(error)],
            |row| row.get(0),
        )?;
        // Exactly once: nobody tries it again after this.
        if attempts == MOST_TRIES {
            let actor: String = tx.query_row(
                "SELECT l.actor FROM effects JOIN log l USING(receipt) WHERE effect_id=?",
                [id],
                |row| row.get(0),
            )?;
            let source = Source::Effects.key();
            let zero = tried_out(HoldReason::Attempts, attempts);
            guard::alarm(&tx, (&actor, &source), zero, None, now_ms())?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Nothing was offered, for a reason that is known. That is no attempt.
    pub fn effect_waits(&mut self, id: &str, due_at_ms: i64, reason: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO effect_schedule(effect_id,due_at_ms,error) VALUES(?1,?2,?3)
             ON CONFLICT(effect_id) DO UPDATE SET due_at_ms=?2,error=?3",
            params![id, due_at_ms, bounded(reason)],
        )?;
        Ok(())
    }

    /// Try an effect again that is held after [`MOST_TRIES`]. False if it is not.
    pub fn release_effect(&mut self, id: &str) -> Result<bool> {
        let released = self.db.execute(
            "UPDATE effect_schedule SET attempts=0,due_at_ms=0 WHERE effect_id=? AND attempts>=?
                AND EXISTS(SELECT 1 FROM effects e
                    WHERE e.effect_id=effect_schedule.effect_id AND e.charged IS NULL)",
            params![id, MOST_TRIES],
        )?;
        self.work_queued |= released == 1;
        Ok(released == 1)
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
        self.work_queued = true;
        Ok(())
    }
}
