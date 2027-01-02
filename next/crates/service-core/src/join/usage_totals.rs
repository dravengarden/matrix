//! Account observations have no session, transcript, model or account identity
//! beyond the existing local scope and authentication generation.
use crate::account_contract::{ObservedTotals, ObservedWindows};
use anyhow::Result;
use machine_wire::TurnUsage;
use rusqlite::{Transaction, params};

const DAY: u64 = 86_400_000;
const MAX: u64 = (1 << 53) - 1;

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS settings_observed(
        scope TEXT NOT NULL, generation INTEGER NOT NULL, at INTEGER NOT NULL,
        input INTEGER, output INTEGER, cached INTEGER) STRICT;
        CREATE INDEX IF NOT EXISTS settings_by_account ON settings_observed(scope,generation,at);
        CREATE INDEX IF NOT EXISTS settings_by_time ON settings_observed(at);",
    )?;
    Ok(())
}

// Once per applied turn end in the same transaction as the worker cursor.
// A context window is a gauge, never a turn count or input token delta.
pub(super) fn add(
    tx: &Transaction<'_>,
    scope: &str,
    generation: u64,
    at: u64,
    usage: Option<&TurnUsage>,
) -> Result<()> {
    let usage = usage.filter(|u| u.input_tokens <= MAX && u.output_tokens <= MAX);
    let cached = usage.and_then(|u| u.cached_input_tokens.filter(|c| *c <= u.input_tokens));
    tx.execute(
        "INSERT INTO settings_observed VALUES(?,?,?,?,?,?)",
        params![
            scope,
            generation,
            at,
            usage.map(|u| u.input_tokens),
            usage.map(|u| u.output_tokens),
            cached
        ],
    )?;
    tx.execute("DELETE FROM settings_observed WHERE rowid IN (SELECT rowid FROM settings_observed WHERE at < ? LIMIT 64)", [at.saturating_sub(30*DAY)])?;
    Ok(())
}

pub(crate) fn first(
    tx: &Transaction<'_>,
    scope: &str,
    generation: u64,
    now: u64,
) -> Result<Option<u64>> {
    Ok(tx.query_row(
        "SELECT min(at) FROM settings_observed WHERE scope=? AND generation=? AND at BETWEEN ? AND ?",
        (scope, generation, now.saturating_sub(30 * DAY), now),
        |row| row.get(0),
    )?)
}

pub(crate) fn latest(
    tx: &Transaction<'_>,
    scope: &str,
    generation: u64,
    now: u64,
) -> Result<Option<u64>> {
    Ok(tx.query_row(
        "SELECT max(at) FROM settings_observed WHERE scope=? AND generation=? AND at BETWEEN ? AND ?",
        (scope, generation, now.saturating_sub(30 * DAY), now),
        |row| row.get(0),
    )?)
}

pub(crate) fn windows(
    tx: &Transaction<'_>,
    scope: &str,
    generation: u64,
    now: u64,
) -> Result<ObservedWindows> {
    let mut stmt = tx.prepare(
        "SELECT count(*),count(input),count(cached),
        total(input),total(output),total(cached),total(input) FILTER(WHERE cached IS NOT NULL)
        FROM settings_observed WHERE scope=? AND generation=? AND at BETWEEN ? AND ?",
    )?;
    let mut read = |start| stmt.query_row((scope, generation, start, now), |r| totals(r, 0));
    Ok(ObservedWindows {
        at: now,
        today: read(now - now % DAY)?,
        day: read(now.saturating_sub(DAY))?,
        week: read(now.saturating_sub(7 * DAY))?,
        month: read(now.saturating_sub(30 * DAY))?,
    })
}

/// What the turns within a time used, in steps of an hour or a day. One read
/// of the index of the account, which keeps 30 days.
pub(crate) fn range(
    tx: &Transaction<'_>,
    scope: &str,
    generation: u64,
    (from, to, step): (u64, u64, u64),
) -> Result<Vec<(u64, ObservedTotals)>> {
    let mut stmt = tx.prepare(
        "SELECT at-at%?5,count(*),count(input),count(cached),
        total(input),total(output),total(cached),total(input) FILTER(WHERE cached IS NOT NULL)
        FROM settings_observed WHERE scope=?1 AND generation=?2 AND at BETWEEN ?3 AND ?4
        GROUP BY 1 ORDER BY 1",
    )?;
    Ok(stmt
        .query_map((scope, generation, from, to, step), |r| {
            Ok((r.get(0)?, totals(r, 1)?))
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn totals(r: &rusqlite::Row<'_>, first: usize) -> rusqlite::Result<ObservedTotals> {
    let count = |i: usize| -> rusqlite::Result<Option<u64>> {
        let n = r.get::<_, f64>(first + i)?;
        Ok((n <= MAX as f64).then_some(n as u64))
    };
    Ok(ObservedTotals {
        turns: r.get(first)?,
        measured: r.get(first + 1)?,
        hits_known: r.get(first + 2)?,
        input: count(3)?,
        output: count(4)?,
        cached: count(5)?,
        covered_input: count(6)?,
    })
}

pub(crate) fn add_totals(a: ObservedTotals, b: ObservedTotals) -> ObservedTotals {
    let sum = |a: Option<u64>, b: Option<u64>| {
        a.zip(b)
            .map(|(a, b)| a.saturating_add(b))
            .filter(|n| *n <= MAX)
    };
    ObservedTotals {
        turns: a.turns + b.turns,
        measured: a.measured + b.measured,
        hits_known: a.hits_known + b.hits_known,
        input: sum(a.input, b.input),
        output: sum(a.output, b.output),
        cached: sum(a.cached, b.cached),
        covered_input: sum(a.covered_input, b.covered_input),
    }
}

/// The same account on another Machine.
pub(crate) fn add_windows(all: ObservedWindows, more: ObservedWindows) -> ObservedWindows {
    ObservedWindows {
        at: all.at,
        today: add_totals(all.today, more.today),
        day: add_totals(all.day, more.day),
        week: add_totals(all.week, more.week),
        month: add_totals(all.month, more.month),
    }
}

#[test]
fn observations_are_scoped_and_unknown_cache_is_not_zero() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    let tx = db.transaction()?;
    install(&tx)?;
    let now = 40 * DAY + 1;
    let mut u = TurnUsage {
        input_tokens: 10,
        output_tokens: 2,
        total_tokens: 12,
        cached_input_tokens: Some(4),
        uncached_input_tokens: None,
        cache_write_tokens: None,
        reasoning_tokens: None,
    };
    for (name, generation, age) in [("a", 1, 0), ("a", 2, 0), ("b", 1, 0), ("a", 1, 31 * DAY)] {
        add(&tx, name, generation, now - age, Some(&u))?;
    }
    u.cached_input_tokens = None;
    add(&tx, "a", 1, now - 100, Some(&u))?;
    add(&tx, "a", 1, now - 8 * DAY, None)?;
    assert_eq!(first(&tx, "a", 1, now)?, Some(now - 8 * DAY));
    assert_eq!(first(&tx, "a", 2, now)?, Some(now));
    assert_eq!(first(&tx, "a", 3, now)?, None);
    let w = windows(&tx, "a", 1, now)?;
    assert_eq!(
        (w.today.turns, w.day.turns, w.week.turns, w.month.turns),
        (1, 2, 2, 3)
    );
    assert_eq!((w.month.measured, w.month.hits_known), (2, 1));
    assert_eq!(
        (w.month.input, w.month.covered_input, w.month.cached),
        (Some(20), Some(10), Some(4))
    );
    Ok(())
}
