//! A critical hold permits one native interruption. Its exact effect is
//! remembered across restart. The dispatcher still validates the target.
use crate::{MAX, decode, encode};
use actor_contract::{
    CommandAnswer, EffectClass, Input, NotAccepted, NotAcceptedTag, Proposal, Turn,
};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, Transaction, params};

pub(crate) fn install(db: &rusqlite::Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS interruptions (
            held_input INTEGER PRIMARY KEY REFERENCES deliveries,
            effect_id TEXT NOT NULL REFERENCES effects(effect_id)
        ) STRICT;
        CREATE TEMP VIEW dispatchable AS
        SELECT e.rowid AS cursor, e.* FROM effects e JOIN log l USING(receipt)
        WHERE e.held=0 AND NOT EXISTS (
            SELECT 1 FROM deliveries h WHERE h.recipient=l.actor AND h.parked=1 AND h.critical=1
              AND NOT EXISTS (SELECT 1 FROM interruptions i
                              WHERE i.held_input=h.id AND i.effect_id=e.effect_id)
        );
        -- Effects without a reservation. A sweep reads these few rows and not
        -- every effect of the past. The set lives in this connection only.
        -- A watcher that replaces its triggers leaves these alone, by their names.
        CREATE TEMP TABLE unclaimed_effects(cursor INTEGER PRIMARY KEY);
        INSERT INTO unclaimed_effects SELECT rowid FROM main.effects e
          WHERE NOT EXISTS (SELECT 1 FROM attempts WHERE attempt_id=e.effect_id);
        CREATE TEMP TRIGGER unclaimed_added AFTER INSERT ON main.effects BEGIN
          INSERT OR IGNORE INTO unclaimed_effects VALUES(new.rowid); END;
        CREATE TEMP TRIGGER unclaimed_gone AFTER DELETE ON main.effects BEGIN
          DELETE FROM unclaimed_effects WHERE cursor=old.rowid; END;
        CREATE TEMP TRIGGER unclaimed_claimed AFTER INSERT ON main.attempts BEGIN
          DELETE FROM unclaimed_effects
          WHERE cursor=(SELECT rowid FROM effects WHERE effect_id=new.attempt_id); END;
        CREATE TEMP TRIGGER unclaimed_released AFTER DELETE ON main.attempts BEGIN
          INSERT OR IGNORE INTO unclaimed_effects
          SELECT rowid FROM effects WHERE effect_id=old.attempt_id; END;",
    )?;
    Ok(())
}

pub(crate) fn check(tx: &Transaction<'_>, turn: &Turn, input: Option<&[u8]>) -> Result<bool> {
    let held: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM deliveries WHERE recipient=? AND parked=1 AND critical=1)",
        [&turn.actor],
        |r| r.get(0),
    )?;
    if !held {
        return Ok(false);
    }
    let Some(Input::Message(message)) = input.map(decode).transpose()? else {
        anyhow::bail!("critical hold");
    };
    let p = &turn.proposal;
    let [effect] = p.effects.as_slice() else {
        anyhow::bail!("critical hold")
    };
    let request: serde_json::Value = serde_json::from_str(&message.payload)?;
    let target: serde_json::Value = serde_json::from_str(&effect.payload)?;
    ensure!(
        request["tag"] == "stop"
            && effect.kind == "stop"
            && effect.class == EffectClass::NeverRepeat
            && target["attempt_id"].as_str() == Some(effect.effect_id.as_str())
            && p.messages.is_empty()
            && (p.timers.is_empty()
                || matches!(p.timers.as_slice(), [t]
            if t.timer.timer_id == effect.effect_id && t.timer.payload == effect.kind)),
        "critical hold"
    );
    Ok(true)
}

pub(crate) fn bind(tx: &Transaction<'_>, turn: &Turn) -> Result<()> {
    // A second command conflicts with the first even after it was claimed.
    tx.execute(
        "INSERT INTO interruptions SELECT id,? FROM deliveries
                WHERE recipient=? AND parked=1 AND critical=1",
        params![turn.proposal.effects[0].effect_id, turn.actor],
    )?;
    Ok(())
}

/// An accepted but unclaimed interruption keeps its right through a new hold.
pub(crate) fn carry(tx: &Transaction<'_>, actor: &str, key: &str) -> Result<()> {
    let mut stmt = tx.prepare(
        "SELECT e.payload FROM effects e JOIN log l USING(receipt) WHERE l.actor=? AND e.held=0
         AND NOT EXISTS(SELECT 1 FROM attempts WHERE attempt_id=e.effect_id) ORDER BY e.rowid",
    )?;
    let mut rows = stmt.query([actor])?;
    while let Some(row) = rows.next()? {
        let effect: actor_contract::Effect = decode(&row.get::<_, Vec<u8>>(0)?)?;
        if effect.kind == "stop" && effect.class == EffectClass::NeverRepeat {
            tx.execute(
                "INSERT OR IGNORE INTO interruptions SELECT id,? FROM deliveries
                 WHERE recipient=? AND input_id=?",
                params![effect.effect_id, actor, key],
            )?;
            break;
        }
    }
    Ok(())
}

pub(crate) fn dismiss(tx: &Transaction<'_>, actor: &str, key: &str) -> Result<()> {
    let previous = tx
        .query_row(
            "SELECT body,revision FROM log WHERE actor=? ORDER BY revision DESC LIMIT 1",
            [actor],
            |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, u64>(1)?)),
        )
        .optional()?;
    let (state, rev) = if let Some((bytes, rev)) = previous {
        let t: Turn = decode(&bytes)?;
        ensure!(
            t.actor == actor && t.expected_rev + 1 == rev && t.source_pos == rev && rev < MAX,
            "invalid receipt"
        );
        (t.proposal.state, rev)
    } else {
        (String::new(), 0)
    };
    let turn = Turn {
        actor: actor.into(),
        input_id: key.into(),
        expected_rev: rev,
        source_pos: rev + 1,
        proposal: Proposal {
            state,
            answer: Some(CommandAnswer::NotAccepted(NotAccepted {
                tag: NotAcceptedTag::NotAccepted,
                reason: "dismissed".into(),
            })),
            log: vec![],
            effects: vec![],
            timers: vec![],
            messages: vec![],
        },
    };
    crate::turns::consume(tx, &turn, &encode(&turn)?, true)?;
    Ok(())
}
