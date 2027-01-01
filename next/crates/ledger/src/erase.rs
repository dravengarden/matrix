//! The one way to forget an actor. What it was told, answered and stored goes.
//! A reservation stays, emptied, so its number is never given out again and a
//! late result finds it settled.
use crate::{Journal, encode, id};
use actor_contract::{Effect, EffectClass, Input, Proposal, Timer, TimerTag, Turn};
use anyhow::{Result, ensure};
use rusqlite::{Transaction, params};
use std::panic::Location;
use std::time::Duration;

/// A page reads for less, so the old text has left the log when this returns.
/// A backup that runs keeps it until the backup ends.
const GONE: Duration = Duration::from_secs(1);

/// The kind of an effect whose content was erased.
pub const ERASED: &str = "erased";

/// One attached table with the names of its columns.
pub struct Table {
    pub name: String,
    pub columns: Vec<String>,
}

/// Rows that only the journal itself changes.
pub(crate) const OWN: [&str; 9] = [
    "home",
    "log",
    "effects",
    "interruptions",
    "deliveries",
    "attempts",
    "snapshots",
    "reviews",
    "backup_history",
];

impl Journal {
    /// Erase these actors and what the callback removes, in one commit. The
    /// callback runs first and gets every attached table. Its refusal, or an
    /// attempt without any outcome, leaves everything as it was.
    #[track_caller]
    pub fn erase_with<T>(
        &self,
        actors: &[String],
        apply: impl FnOnce(&Transaction<'_>, &[Table]) -> Result<T>,
    ) -> Result<T> {
        for actor in actors {
            id(actor)?;
        }
        let result = self.turn(Location::caller(), |db| {
        let access = db.access.clone();
        // Overwrite what is freed. The setting covers only this change.
        db.db.pragma_update(None, "secure_delete", true)?;
        let result = db.transact(true, |tx| {
            tx.execute_batch(
                "CREATE INDEX IF NOT EXISTS deliveries_origin ON deliveries(origin) WHERE origin IS NOT NULL;
                 CREATE INDEX IF NOT EXISTS deliveries_consumed ON deliveries(consumed) WHERE consumed IS NOT NULL;",
            )?;
            let tables = tables(tx, false)?;
            // The order of the deletes does not matter, a gap refuses the commit.
            tx.pragma_update(None, "defer_foreign_keys", true)?;
            let value = access.extension(|| apply(tx, &tables))?;
            for actor in actors {
                erase(tx, actor)?;
            }
            Ok(value)
        });
        db.db.pragma_update(None, "secure_delete", false)?;
        result
});
        if result.is_ok() {
            self.0.upkeep.cut(GONE);
        }
        result
    }
}

pub(crate) fn tables(tx: &Transaction<'_>, own: bool) -> Result<Vec<Table>> {
    let mut names = tx.prepare(
        "SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY name",
    )?;
    let mut columns = tx.prepare("SELECT name FROM pragma_table_info(?)")?;
    let mut tables = Vec::new();
    for name in names.query_map([], |r| r.get::<_, String>(0))? {
        let name = name?;
        if !own && OWN.contains(&name.as_str()) {
            continue;
        }
        tables.push(Table {
            columns: columns
                .query_map([&name], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?,
            name,
        });
    }
    Ok(tables)
}

fn erase(tx: &Transaction<'_>, actor: &str) -> Result<()> {
    let open: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM attempts JOIN effects ON effect_id=attempt_id
         JOIN log USING(receipt) WHERE actor=? AND outcome IS NULL)",
        [actor],
        |r| r.get(0),
    )?;
    ensure!(!open, "an attempt has no outcome");
    for sql in [
        "DELETE FROM interruptions WHERE held_input IN (SELECT id FROM deliveries WHERE recipient=?1)
         OR effect_id IN (SELECT effect_id FROM effects JOIN log USING(receipt) WHERE actor=?1)",
        "DELETE FROM effects WHERE receipt IN (SELECT receipt FROM log WHERE actor=?)
         AND NOT EXISTS(SELECT 1 FROM attempts WHERE attempt_id=effect_id)",
        "DELETE FROM deliveries WHERE recipient=?
         AND NOT EXISTS(SELECT 1 FROM effects WHERE item=deliveries.id)
         AND NOT EXISTS(SELECT 1 FROM attempts WHERE item=deliveries.id)",
        // Something this actor said to another one still names its origin.
        "DELETE FROM log WHERE actor=?
         AND NOT EXISTS(SELECT 1 FROM effects WHERE receipt=log.receipt)
         AND NOT EXISTS(SELECT 1 FROM deliveries WHERE origin=log.receipt)
         AND NOT EXISTS(SELECT 1 FROM deliveries WHERE consumed=log.receipt)",
    ] {
        tx.execute(sql, [actor])?;
    }
    empty(tx, actor)
}

/// Every row that is left stays a valid record, without any content.
fn empty(tx: &Transaction<'_>, actor: &str) -> Result<()> {
    let mut rows =
        tx.prepare("SELECT effect_id FROM effects JOIN log USING(receipt) WHERE actor=?")?;
    for key in rows.query_map([actor], |r| r.get::<_, String>(0))? {
        let effect = Effect {
            effect_id: key?,
            kind: ERASED.into(),
            class: EffectClass::NeverRepeat,
            payload: String::new(),
        };
        tx.execute(
            "UPDATE effects SET payload=?,held=0 WHERE effect_id=?",
            params![encode(&effect)?, effect.effect_id],
        )?;
    }
    let mut rows = tx.prepare("SELECT id,input_id FROM deliveries WHERE recipient=?")?;
    for row in rows.query_map([actor], |r| Ok((r.get::<_, i64>(0)?, r.get(1)?)))? {
        let (row, timer_id) = row?;
        let input = Input::Timer(Timer {
            tag: TimerTag::Timer,
            timer_id,
            payload: String::new(),
        });
        tx.execute(
            "UPDATE deliveries SET payload=?,answer=NULL,reason=NULL,raw=NULL WHERE id=?",
            params![encode(&input)?, row],
        )?;
    }
    let mut rows =
        tx.prepare("SELECT receipt,input_id,source_pos,revision FROM log WHERE actor=?")?;
    let mut rows = rows.query([actor])?;
    while let Some(row) = rows.next()? {
        let turn = Turn {
            actor: actor.into(),
            input_id: row.get(1)?,
            source_pos: row.get(2)?,
            expected_rev: row.get::<_, u64>(3)? - 1,
            proposal: Proposal {
                answer: None,
                state: String::new(),
                log: vec![],
                messages: vec![],
                timers: vec![],
                effects: vec![],
            },
        };
        tx.execute(
            "UPDATE log SET body=? WHERE receipt=?",
            params![encode(&turn)?, row.get::<_, i64>(0)?],
        )?;
    }
    Ok(())
}
