//! The one way to forget an actor. What it was told, answered and stored goes.
//! A reservation stays, emptied, so its number is never given out again and a
//! late result finds it settled. An actor can have any number of turns, so one
//! commit decides, see `erase_with`, and `forget` follows it piece by piece.
use crate::{Journal, encode, id};
use actor_contract::{Effect, EffectClass, Input, Proposal, Timer, TimerTag, Turn};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, Statement, Transaction, params};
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
pub const OWN: [&str; 9] = [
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

/// So much is overwritten in one piece. Whoever sends or stops waits behind it.
const STEP: i64 = 256 << 10;
/// What a turn costs beside its bytes, so a piece has at most 64 of them.
const ROW: i64 = 4 << 10;

/// How far `forget` is. A process that ends in between begins at the start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Walk {
    /// The newest turn when it began.
    top: u64,
    /// Everything from this turn on is done.
    before: u64,
}

impl Journal {
    /// One commit that overwrites what its callback removes. The callback gets
    /// every attached table, and its refusal leaves everything as it was.
    #[track_caller]
    pub fn erase_with<T>(
        &self,
        apply: impl FnOnce(&Transaction<'_>, &[Table]) -> Result<T>,
    ) -> Result<T> {
        self.overwriting(Location::caller(), (GONE, true), |tx, access| {
            let tables = tables(tx, false)?;
            access.extension(|| apply(tx, &tables))
        })
    }

    /// The same where a row goes before the rows that refer to it. The caller
    /// has written down what is left and takes it later, so this commit does
    /// not grow with their number. References are not checked in it.
    #[track_caller]
    pub fn decide_with<T>(
        &self,
        apply: impl FnOnce(&Transaction<'_>, &[Table]) -> Result<T>,
    ) -> Result<T> {
        self.overwriting(Location::caller(), (Duration::ZERO, false), |tx, access| {
            let tables = tables(tx, false)?;
            access.extension(|| apply(tx, &tables))
        })
    }

    /// Forget a piece of an actor that nothing may use any more, the newest turns
    /// first, since only a later row names an earlier one. Its last turn stays
    /// whole until the others are gone, so until then it is never seen in an
    /// older state. Call it with what it returned until that is None.
    #[track_caller]
    pub fn forget(&self, actor: &str, walk: Option<Walk>) -> Result<Option<Walk>> {
        id(actor)?;
        self.overwriting(Location::caller(), (Duration::ZERO, true), |tx, _| {
            tx.execute_batch(
                "CREATE INDEX IF NOT EXISTS deliveries_origin ON deliveries(origin) WHERE origin IS NOT NULL;
                 CREATE INDEX IF NOT EXISTS deliveries_consumed ON deliveries(consumed) WHERE consumed IS NOT NULL;",
            )?;
            piece(tx, actor, walk)
        })
    }

    fn overwriting<T>(
        &self,
        at: &'static Location<'static>,
        (wait, references): (Duration, bool),
        change: impl FnOnce(&Transaction<'_>, &crate::attached::Access) -> Result<T>,
    ) -> Result<T> {
        let result = self.turn(at, |db| {
            let access = db.access.clone();
            // Overwrite what is freed. The setting covers only this change.
            db.db.pragma_update(None, "secure_delete", true)?;
            db.db.pragma_update(None, "foreign_keys", references)?;
            let result = db.transact(true, |tx| change(tx, &access));
            db.db.pragma_update(None, "foreign_keys", true)?;
            db.db.pragma_update(None, "secure_delete", false)?;
            result
        });
        if result.is_ok() {
            self.0.upkeep.cut(wait);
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

fn piece(tx: &Transaction<'_>, actor: &str, walk: Option<Walk>) -> Result<Option<Walk>> {
    let newest: Option<(u64, i64)> = tx
        .query_row(
            "SELECT revision,receipt FROM log WHERE actor=? ORDER BY revision DESC LIMIT 1",
            [actor],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let top = newest.map_or(0, |(revision, _)| revision);
    // What was never handled goes first. A turn that came meanwhile begins anew.
    let mut before = match walk.filter(|walk| walk.top == top) {
        Some(walk) => walk.before,
        // No turn has this number, so the next piece looks again.
        None if waiting(tx, actor)? => {
            return Ok(Some(Walk {
                top: u64::MAX,
                before: 0,
            }));
        }
        None => top + 1,
    };
    let mut turns = tx.prepare(
        "SELECT receipt,revision,octet_length(body)
         +ifnull((SELECT sum(octet_length(payload)) FROM effects WHERE receipt=l.receipt),0)
         +ifnull((SELECT sum(octet_length(payload)+ifnull(octet_length(answer),0)+ifnull(octet_length(raw),0))
                  FROM deliveries WHERE consumed=l.receipt),0)
         FROM log l WHERE actor=? AND revision<? ORDER BY revision DESC",
    )?;
    let mut rows = turns.query(params![actor, before])?;
    let (mut size, mut page) = (0, Vec::new());
    while size < STEP
        && let Some(row) = rows.next()?
    {
        before = row.get(1)?;
        size += ROW + row.get::<_, i64>(2)?;
        // The newest one only loses its outputs here.
        page.push((row.get::<_, i64>(0)?, before < top));
    }
    drop(rows);
    let mut emptier = Emptier::new(tx)?;
    for (receipt, whole) in &page {
        emptier.outputs(*receipt)?;
        if *whole {
            emptier.turn(*receipt)?;
        }
    }
    if !page.is_empty() {
        return Ok(Some(Walk { top, before }));
    }
    if let Some((_, receipt)) = newest {
        emptier.turn(receipt)?;
    }
    Ok(None)
}

/// Inputs that no turn consumed, and the holds. False when none is left.
fn waiting(tx: &Transaction<'_>, actor: &str) -> Result<bool> {
    let held = tx.execute(
        "DELETE FROM interruptions WHERE held_input IN (SELECT i.held_input FROM interruptions i
         CROSS JOIN deliveries d ON d.id=i.held_input WHERE d.recipient=?1 LIMIT 64)",
        [actor],
    )?;
    if held > 0 {
        return Ok(true);
    }
    let mut rows = tx.prepare(
        "SELECT id,octet_length(payload)+ifnull(octet_length(raw),0) FROM deliveries
         WHERE recipient=? AND consumed IS NULL",
    )?;
    let mut rows = rows.query([actor])?;
    let (mut size, mut piece) = (0, Vec::new());
    while size < STEP
        && let Some(row) = rows.next()?
    {
        size += ROW + row.get::<_, i64>(1)?;
        piece.push(row.get::<_, i64>(0)?);
    }
    drop(rows);
    let mut delete = tx.prepare("DELETE FROM deliveries WHERE id=?")?;
    for id in &piece {
        delete.execute([id])?;
    }
    Ok(!piece.is_empty())
}

/// Prepared once for a piece. Every row that is left stays a valid record,
/// without any content.
struct Emptier<'a> {
    effects: Statement<'a>,
    drop_effect: Statement<'a>,
    empty_effect: Statement<'a>,
    inputs: Statement<'a>,
    drop_input: Statement<'a>,
    empty_input: Statement<'a>,
    drop_turn: Statement<'a>,
    turn: Statement<'a>,
    empty_turn: Statement<'a>,
}

impl<'a> Emptier<'a> {
    fn new(tx: &'a Transaction<'_>) -> Result<Self> {
        Ok(Self {
            effects: tx.prepare(
                "SELECT effect_id,a.attempt_id IS NOT NULL,a.outcome IS NULL
                 FROM effects LEFT JOIN attempts a ON a.attempt_id=effect_id WHERE receipt=?",
            )?,
            drop_effect: tx.prepare("DELETE FROM effects WHERE effect_id=?")?,
            empty_effect: tx.prepare("UPDATE effects SET payload=?,held=0 WHERE effect_id=?")?,
            inputs: tx.prepare(
                "SELECT id,input_id,EXISTS(SELECT 1 FROM effects WHERE item=d.id)
                 OR EXISTS(SELECT 1 FROM attempts WHERE item=d.id) FROM deliveries d WHERE consumed=?",
            )?,
            drop_input: tx.prepare("DELETE FROM deliveries WHERE id=?")?,
            empty_input: tx.prepare(
                "UPDATE deliveries SET payload=?,answer=NULL,reason=NULL,raw=NULL WHERE id=?",
            )?,
            // Something it said to another actor still names its origin.
            drop_turn: tx.prepare(
                "DELETE FROM log WHERE receipt=?1
                 AND NOT EXISTS(SELECT 1 FROM effects WHERE receipt=?1)
                 AND NOT EXISTS(SELECT 1 FROM deliveries WHERE origin=?1)
                 AND NOT EXISTS(SELECT 1 FROM deliveries WHERE consumed=?1)",
            )?,
            turn: tx
                .prepare("SELECT actor,input_id,source_pos,revision FROM log WHERE receipt=?")?,
            empty_turn: tx.prepare("UPDATE log SET body=? WHERE receipt=?")?,
        })
    }

    /// The effects of a turn and the input that it consumed.
    fn outputs(&mut self, receipt: i64) -> Result<()> {
        let effects = self
            .effects
            .query_map([receipt], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<(String, bool, bool)>>>()?;
        for (effect_id, reserved, open) in effects {
            if !reserved {
                self.drop_effect.execute([&effect_id])?;
                continue;
            }
            ensure!(!open, "an attempt has no outcome");
            let effect = Effect {
                effect_id,
                kind: ERASED.into(),
                class: EffectClass::NeverRepeat,
                payload: String::new(),
            };
            self.empty_effect
                .execute(params![encode(&effect)?, effect.effect_id])?;
        }
        let inputs = self
            .inputs
            .query_map([receipt], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<(i64, String, bool)>>>()?;
        for (row, timer_id, named) in inputs {
            if !named {
                self.drop_input.execute([row])?;
                continue;
            }
            let input = Input::Timer(Timer {
                tag: TimerTag::Timer,
                timer_id,
                payload: String::new(),
            });
            self.empty_input.execute(params![encode(&input)?, row])?;
        }
        Ok(())
    }

    /// The turn itself, once its outputs are gone.
    fn turn(&mut self, receipt: i64) -> Result<()> {
        if self.drop_turn.execute([receipt])? > 0 {
            return Ok(());
        }
        let turn = self.turn.query_row([receipt], |r| {
            Ok(Turn {
                actor: r.get(0)?,
                input_id: r.get(1)?,
                source_pos: r.get(2)?,
                expected_rev: r.get::<_, u64>(3)? - 1,
                proposal: Proposal {
                    answer: None,
                    state: String::new(),
                    log: vec![],
                    messages: vec![],
                    timers: vec![],
                    effects: vec![],
                },
            })
        })?;
        self.empty_turn.execute(params![encode(&turn)?, receipt])?;
        Ok(())
    }
}
