//! What each transition did, and how long that is kept. An actor keeps a
//! snapshot of its state every 64 revisions and every record since the
//! snapshot before the last one. Receipts and outstanding work never depend
//! on these rows (req-ab5310).
use anyhow::Result;
use rusqlite::{Connection, params};

use super::{HomeWriter, delivery, ledger::now_ms, local_cas::GRACE_MS};

/// Revisions between two snapshots.
const SNAPSHOT_EVERY: i64 = 64;
/// Rows one transaction prunes, so that it never holds up a user command.
const CHUNK: i64 = 256;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Pruned {
    /// Records and snapshots of past transitions.
    pub history: usize,
    /// References to Objects that nothing needs any more.
    pub references: usize,
    /// Receipts that nothing refers to.
    pub receipts: usize,
}

impl Pruned {
    pub(super) fn add(&mut self, other: Self) {
        self.history += other.history;
        self.references += other.references;
        self.receipts += other.receipts;
    }
}

/// What a reader found to prune. The writer checks each row again.
#[derive(Default)]
pub(super) struct PrunePlan {
    history: String,
    feeds: [String; 2],
    references: String,
    receipts: String,
    settled: String,
    released: String,
    /// Whether deleted actors left anything to clear.
    deleted: bool,
}

/// Install the tables and take over the states that an earlier release kept
/// in `log`. It keeps doing so after a rollback, so repeat this at each open.
pub(super) fn install(tx: &Connection) -> Result<()> {
    tx.execute_batch(include_str!("history.sql"))?;
    let marked: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('deliveries') WHERE name='undelivered')",
        [],
        |row| row.get(0),
    )?;
    if !marked {
        tx.execute_batch(
            "ALTER TABLE deliveries ADD COLUMN undelivered INTEGER NOT NULL DEFAULT 0
             CHECK(undelivered IN (0,1))",
        )?;
    }
    tx.execute_batch(
        "INSERT INTO history(receipt,actor,revision,state)
            SELECT receipt,actor,revision,state FROM log WHERE length(state)>0;
         UPDATE log SET state=x'' WHERE length(state)>0;",
    )?;
    Ok(())
}

/// Add the record of one transition. Without a record the state cannot be
/// derived from an earlier snapshot, so keep the state itself.
pub(super) fn append(
    tx: &Connection,
    receipt: i64,
    actor: &str,
    revision: i64,
    record: Option<&[u8]>,
    state: &[u8],
) -> Result<()> {
    let last: Option<i64> = tx
        .prepare_cached("SELECT max(revision) FROM history WHERE actor=? AND state IS NOT NULL")?
        .query_row([actor], |row| row.get(0))?;
    let snapshot = record.is_none() || last.is_none_or(|last| revision - last >= SNAPSHOT_EVERY);
    tx.prepare_cached(
        "INSERT INTO history(receipt,actor,revision,record,state) VALUES(?,?,?,?,?)",
    )?
    .execute(params![
        receipt,
        actor,
        revision,
        record,
        snapshot.then_some(state)
    ])?;
    Ok(())
}

/// Add one reference to a published Object.
pub(super) fn refer(tx: &Connection, digest: &str) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO objects VALUES(?,1) ON CONFLICT(digest) DO UPDATE SET refcount=refcount+1",
    )?
    .execute([digest])?;
    Ok(())
}

/// Drop one reference, whose own row is already gone. The bytes stay for the
/// whole grace period after the last one.
pub(super) fn unrefer(tx: &Connection, digest: &str) -> Result<()> {
    // An earlier release is still counted if the Object was taken up again.
    let last: bool = tx
        .prepare_cached(
            "SELECT refcount-(SELECT count(*) FROM released_objects WHERE digest=?1)<=1
             FROM objects WHERE digest=?1",
        )?
        .query_row([digest], |row| row.get(0))?;
    if last {
        // Its count passes to the grace period.
        tx.execute("UPDATE objects SET refcount=1 WHERE digest=?", [digest])?;
        tx.execute(
            "INSERT OR REPLACE INTO released_objects VALUES(?,?)",
            params![digest, now_ms()],
        )?;
    } else {
        count_down(tx, digest)?;
    }
    Ok(())
}

fn count_down(tx: &Connection, digest: &str) -> Result<()> {
    let left = tx.execute(
        "UPDATE objects SET refcount=refcount-1 WHERE digest=? AND refcount>1",
        [digest],
    )?;
    if left == 0 {
        tx.execute("DELETE FROM objects WHERE digest=?", [digest])?;
    }
    Ok(())
}

/// Releases whose grace period is over.
fn expired() -> String {
    format!("at_ms<{}", now_ms() - GRACE_MS)
}

/// A row of `history` older than the actor's last two snapshots.
const PAST: &str = "(actor IN (SELECT actor FROM deleted) OR revision<(SELECT revision
    FROM history s WHERE s.actor=history.actor AND s.state IS NOT NULL
    ORDER BY revision DESC LIMIT 1 OFFSET 1))";

/// An Object reference of a transition that is pruned, has no work left and
/// whose digest the actor no longer keeps in its state or a snapshot.
const UNUSED: &str = "NOT EXISTS(SELECT 1 FROM history h WHERE h.receipt=log_objects.receipt)
    AND NOT EXISTS(SELECT 1 FROM deliveries d WHERE d.receipt=log_objects.receipt)
    AND NOT EXISTS(SELECT 1 FROM effects e WHERE e.receipt=log_objects.receipt AND e.charged IS NULL)
    AND NOT EXISTS(SELECT 1 FROM log l JOIN actors a USING(actor) WHERE l.receipt=log_objects.receipt
        AND a.actor NOT IN (SELECT actor FROM deleted)
        AND (instr(a.state,CAST(log_objects.digest AS BLOB))>0
            OR EXISTS(SELECT 1 FROM history h WHERE h.actor=a.actor AND h.state IS NOT NULL
                AND instr(h.state,CAST(log_objects.digest AS BLOB))>0)))";

/// A receipt that nothing refers to.
const UNREFERENCED: &str = "NOT EXISTS(SELECT 1 FROM seen_ops t WHERE t.receipt=log.receipt)
    AND NOT EXISTS(SELECT 1 FROM history t WHERE t.receipt=log.receipt)
    AND NOT EXISTS(SELECT 1 FROM deliveries t WHERE t.receipt=log.receipt)
    AND NOT EXISTS(SELECT 1 FROM effects t WHERE t.receipt=log.receipt)
    AND NOT EXISTS(SELECT 1 FROM log_objects t WHERE t.receipt=log.receipt)
    AND NOT EXISTS(SELECT 1 FROM messages t WHERE t.receipt=log.receipt)
    AND NOT EXISTS(SELECT 1 FROM wakes t WHERE t.receipt=log.receipt)";

/// A settled effect whose operation can no longer be repeated. Its row stays,
/// so that its identity is never dispatched again, but its payload can go.
const FORGOTTEN: &str = "charged IS NOT NULL AND length(payload)>0
    AND NOT EXISTS(SELECT 1 FROM seen_ops s WHERE s.receipt=effects.receipt)";

fn find(db: &Connection, table: &str, condition: &str) -> Result<String> {
    // A JSON array of rowids, for json_each in the matching DELETE.
    Ok(db.query_row(
        &format!(
            "SELECT json_group_array(id) FROM
             (SELECT rowid AS id FROM {table} WHERE {condition} LIMIT {CHUNK})"
        ),
        [],
        |row| row.get(0),
    )?)
}

/// Look for a chunk of each kind. None if there is nothing to prune.
pub(super) fn plan(db: &Connection) -> Result<Option<PrunePlan>> {
    // The queue holds its own copy of what these two tables fed it.
    let fed = |table| {
        let past = format!("NOT EXISTS(SELECT 1 FROM history h WHERE h.receipt={table}.receipt)");
        find(db, table, &past)
    };
    let plan = PrunePlan {
        history: find(db, "history", PAST)?,
        feeds: [fed("messages")?, fed("wakes")?],
        references: find(db, "log_objects", UNUSED)?,
        receipts: find(db, "log", UNREFERENCED)?,
        settled: find(db, "effects", FORGOTTEN)?,
        released: find(db, "released_objects", &expired())?,
        deleted: delivery::has_deleted(db)?,
    };
    let [messages, wakes] = &plan.feeds;
    let found = [
        &plan.history,
        messages,
        wakes,
        &plan.references,
        &plan.receipts,
        &plan.settled,
        &plan.released,
    ];
    let found = plan.deleted || found.iter().any(|ids| *ids != "[]");
    Ok(found.then_some(plan))
}

impl HomeWriter {
    pub(super) fn apply_prune(&mut self, plan: &PrunePlan) -> Result<Pruned> {
        const LISTED: &str = "rowid IN (SELECT value FROM json_each(?))";
        let tx = self.immediate()?;
        if plan.deleted {
            delivery::drop_deleted(&tx)?;
        }
        let history = tx.execute(
            &format!("DELETE FROM history WHERE {LISTED} AND {PAST}"),
            [&plan.history],
        )?;
        for (table, ids) in ["messages", "wakes"].iter().zip(&plan.feeds) {
            tx.execute(&format!("DELETE FROM {table} WHERE {LISTED}"), [ids])?;
        }
        let unused: Vec<String> = tx
            .prepare(&format!(
                "DELETE FROM log_objects WHERE {LISTED} AND {UNUSED} RETURNING digest"
            ))?
            .query_map([&plan.references], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for digest in &unused {
            unrefer(&tx, digest)?;
        }
        tx.execute(
            &format!(
                "DELETE FROM effect_schedule WHERE effect_id IN
                 (SELECT effect_id FROM effects WHERE {LISTED} AND {FORGOTTEN})"
            ),
            [&plan.settled],
        )?;
        tx.execute(
            &format!("UPDATE effects SET payload=x'' WHERE {LISTED} AND {FORGOTTEN}"),
            [&plan.settled],
        )?;
        let receipts = tx.execute(
            &format!("DELETE FROM log WHERE {LISTED} AND {UNREFERENCED}"),
            [&plan.receipts],
        )?;
        let expired: Vec<String> = tx
            .prepare(&format!(
                "DELETE FROM released_objects WHERE {LISTED} AND {} RETURNING digest",
                expired()
            ))?
            .query_map([&plan.released], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for digest in &expired {
            count_down(&tx, digest)?;
        }
        tx.commit()?;
        Ok(Pruned {
            history,
            references: unused.len(),
            receipts,
        })
    }

    /// Prune until nothing is left to prune.
    pub fn prune(&mut self) -> Result<Pruned> {
        let mut total = Pruned::default();
        while let Some(plan) = plan(&self.db)? {
            total.add(self.apply_prune(&plan)?);
        }
        Ok(total)
    }
}
