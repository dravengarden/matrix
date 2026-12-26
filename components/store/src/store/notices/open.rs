//! Whether any work is open: a call, a command, a workflow, a watch, an approval, a
//! browser that is being changed, or a notice that is not settled. Work moves only
//! while there is none, on either way, so the move carries only what is over.
use std::collections::BTreeMap;

use anyhow::{Result, bail, ensure};
use tokio::task::spawn_blocking;

use crate::{
    actor_ledger::{Connection, Ledger},
    store::{
        StorageBackend, Store,
        ledger_place::{LastLook, main},
        observed_sql as sql,
        session_work::all_in_ledger,
    },
};

/// The kinds of the view that move. Subagents, swarms, wakeups and automations do not.
const IN_MAIN: &str = "SELECT work_kind, work_id FROM session_work \
    WHERE work_kind IN ('managed_call', 'pending_approval', 'background_command', 'workflow', \
        'peer_watch', 'managed_call_notice', 'background_command_notice', 'workflow_notice', \
        'peer_notice', 'approval_notice') \
    UNION SELECT 'browser', browser_id FROM standalone_browsers \
    WHERE deleting_ms IS NOT NULL OR pending_reset_request_id IS NOT NULL ORDER BY 1, 2";

/// What the sessions with an actor hold or still have to tell.
const IN_SESSIONS: &str = "SELECT 'lease of a ' || kind, work_id FROM core_session_leases \
    WHERE state <> 'ended' AND kind IN ('call', 'command', 'workflow', 'watch') \
    UNION SELECT 'notice in a session', notice_id FROM core_session_notices \
    WHERE state IN ('waiting', 'sending', 'sent') ORDER BY 1, 2";

/// So many of each kind are named.
const NAMED: usize = 5;

type Item = (String, String);

/// How many of each kind, and the first of them.
fn list(items: &[Item]) -> String {
    let mut kinds: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (kind, id) in items {
        kinds.entry(kind).or_default().push(id);
    }
    let kinds = kinds.into_iter().map(|(kind, ids)| {
        let more = if ids.len() > NAMED { ", ..." } else { "" };
        let some = ids[..ids.len().min(NAMED)].join(", ");
        format!("{} {} ({some}{more})", ids.len(), kind.replace('_', " "))
    });
    kinds.collect::<Vec<_>>().join("; ")
}

fn none(items: &[Item]) -> Result<()> {
    if !items.is_empty() {
        bail!("work is open: {}", list(items));
    }
    Ok(())
}

fn in_sessions(db: &Connection) -> Result<Vec<Item>> {
    let there = "SELECT count(*) FROM sqlite_schema WHERE type='table' \
        AND name IN ('core_session_leases','core_session_notices')";
    let tables: i64 = db.query_row(there, [], |row| row.get(0))?;
    if tables == 0 {
        return Ok(Vec::new());
    }
    let mut query = db.prepare(IN_SESSIONS)?;
    let items = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(items.collect::<Result<_, _>>()?)
}

/// What only the ledger has while it has the work: a browser that is being changed, a
/// push about an end that nobody has taken, and a message to or from an actor of this
/// work that has not arrived.
const IN_LEDGER: &str = "SELECT 'browser', browser FROM core_tasks_browsers WHERE pending \
    UNION SELECT 'push', session FROM core_calls_occurrences \
    UNION SELECT 'message on its way', recipient FROM deliveries \
        LEFT JOIN log ON log.receipt = deliveries.receipt \
        WHERE kind = 'message' AND EXISTS (SELECT 1 FROM json_each( \
            '[\"call:\",\"task:\",\"workflow:\",\"notices:\",\"approvals:\"]') AS of \
            WHERE instr(recipient, of.value) = 1 OR instr(log.actor, of.value) = 1) \
    ORDER BY 1, 2";

/// The last look, in the commit of either way. On the way there it also sees the new
/// rows, so nothing goes that could not come back.
pub(super) fn nothing_in_ledger(db: &Connection) -> Result<()> {
    let work = all_in_ledger(db)?.into_iter();
    let mut items: Vec<Item> = work
        .filter(|row| row.role == "owner")
        .map(|row| (row.work_kind, row.work_id))
        .collect();
    items.extend(in_sessions(db)?);
    let mut query = db.prepare(IN_LEDGER)?;
    let others = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    items.extend(others.collect::<Result<Vec<Item>, _>>()?);
    none(&items)
}

impl Store {
    async fn open_in_main(&self) -> Result<Vec<Item>> {
        Ok(main!(
            self,
            db,
            sql::query_as(IN_MAIN).fetch_all(&db.pool).await?
        ))
    }

    /// How many sessions the Hub has. Their work needs the path of today.
    async fn sessions_in_the_hub(&self) -> Result<i64> {
        let query = "SELECT COUNT(*) FROM sessions AS s WHERE s.deleted_at_ms IS NULL \
            AND NOT EXISTS (SELECT 1 FROM settings AS mark \
                WHERE mark.key = 'session_ledger:session:' || s.id \
                AND json_extract(mark.value, '$.state') = 'moved')";
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only a SQLite Store has a ledger")
        };
        Ok(sql::query_scalar(query).fetch_one(&db.pool).await?)
    }

    pub(in crate::store) async fn no_session_in_the_hub(&self) -> Result<()> {
        let hub = self.sessions_in_the_hub().await?;
        ensure!(hub == 0, "{hub} sessions are in the Hub; move them first");
        Ok(())
    }

    /// The last look before the commit of the move. By then the main Store takes no
    /// change of this work any more, and the second part is in the commit. So work that
    /// starts meanwhile is seen by one of the two, or it is refused.
    pub(super) fn nothing_is_open(&self) -> LastLook<'_> {
        LastLook {
            main: Box::pin(async {
                self.no_session_in_the_hub().await?;
                none(&self.open_in_main().await?)
            }),
            ledger: Box::new(nothing_in_ledger),
        }
    }

    /// The same look before anything is written, so that a move which finds open work
    /// changes nothing at all.
    pub(super) async fn is_quiet(&self, ledger: &Ledger) -> Result<()> {
        self.nothing_is_open().main.await?;
        let look = ledger.clone();
        spawn_blocking(move || look.read(|db| none(&in_sessions(db)?))).await?
    }
}
