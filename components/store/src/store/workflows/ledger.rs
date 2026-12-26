//! Workflows as rows of the Home ledger, for the actor `workflow:<id>`.
//! Nothing in production uses this yet.
use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{OptionalExtension as _, Params, Row, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::{
    StorageBackend, Store,
    rules::{Counts, Load, Run, over_limit},
    steps::{Command, Reply},
    types::{
        WorkflowAgentRecord as Agent, WorkflowEventRecord as Event, WorkflowRecord as Record,
        WorkflowRpcReceiptRecord as Receipt, WorkflowRpcState as RpcState,
    },
};
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx},
    ledger_format,
    store::{
        NoticeDeliveryState,
        child_capacity::{
            MAX_ACTIVE_DURABLE_CHILDREN_PER_MACHINE, MAX_TOTAL_DURABLE_CHILDREN_PER_MACHINE,
        },
        ledger_place::{Back, Domain, Place, Table},
        notices::start::Said,
    },
};

pub struct WorkflowTables;

impl CoreTables for WorkflowTables {
    const NAME: &'static str = "workflows";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_workflows_runs(
            workflow TEXT PRIMARY KEY,
            parent TEXT NOT NULL,
            operation TEXT NOT NULL,
            account TEXT NOT NULL,
            machine TEXT NOT NULL,
            -- It runs, or its cleanup is not confirmed.
            held INTEGER NOT NULL,
            -- Its Machine may forget it, and has not yet.
            purgeable INTEGER NOT NULL,
            created_at_ms INTEGER NOT NULL,
            finished_at_ms INTEGER,
            entry TEXT NOT NULL,
            -- Given at the start, large, and never changed.
            trajectory TEXT NOT NULL,
            definitions TEXT NOT NULL,
            UNIQUE(parent, operation)
        ) STRICT;
        CREATE INDEX core_workflows_runs_held ON core_workflows_runs(machine) WHERE held;
        CREATE INDEX core_workflows_runs_purgeable
            ON core_workflows_runs(finished_at_ms, workflow) WHERE purgeable;
        CREATE TABLE core_workflows_agents(
            agent TEXT PRIMARY KEY,
            workflow TEXT NOT NULL,
            position INTEGER NOT NULL,
            session TEXT NOT NULL UNIQUE,
            created_by TEXT NOT NULL,
            account TEXT NOT NULL,
            machine TEXT NOT NULL,
            works INTEGER NOT NULL,
            held INTEGER NOT NULL,
            progresses INTEGER NOT NULL,
            entry TEXT NOT NULL,
            UNIQUE(workflow, position),
            UNIQUE(workflow, created_by)
        ) STRICT;
        CREATE INDEX core_workflows_agents_held ON core_workflows_agents(machine) WHERE held;
        CREATE TABLE core_workflows_receipts(
            workflow TEXT NOT NULL,
            rpc TEXT NOT NULL,
            pending INTEGER NOT NULL,
            entry TEXT NOT NULL,
            PRIMARY KEY(workflow, rpc)
        ) STRICT;
        CREATE INDEX core_workflows_receipts_pending
            ON core_workflows_receipts(workflow) WHERE pending;
        CREATE TABLE core_workflows_events(
            workflow TEXT NOT NULL,
            seq INTEGER NOT NULL,
            entry TEXT NOT NULL,
            PRIMARY KEY(workflow, seq)
        ) STRICT;
        -- Present once this ledger, and not the main Store, has the workflows.
        CREATE TABLE core_workflows_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            at_ms INTEGER NOT NULL,
            -- Of the move that brought them, as in the mark of the main Store.
            generation TEXT NOT NULL DEFAULT ''
        ) STRICT;
    "];
}

/// The actors `workflow:<id>` in the open Home.
pub trait WorkflowCommands: Send + Sync {
    /// An error means that nobody knows whether the step was done.
    fn step<'a>(&'a self, workflow: &'a str, command: Command) -> Said<'a, Reply>;
}

type Tx<'a> = CoreTx<'a, WorkflowTables>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub run: Run,
    /// The Machine was asked to start it. Never asked again.
    pub asked: bool,
    /// The parent was given a notice about its end.
    pub told: bool,
    /// Of the conversation of the parent that started it.
    pub clear_generation: u64,
}

/// Which receipts a step can touch, besides those that an agent works for.
#[derive(Clone, Copy, Debug)]
pub enum Touches<'a> {
    None,
    One(&'a str),
    /// Everyone that waits.
    Pending,
    /// Only for a whole workflow, as it moves.
    All,
}

fn json<T: DeserializeOwned>(row: &Row<'_>, column: usize) -> rusqlite::Result<T> {
    let text: String = row.get(column)?;
    serde_json::from_str(&text).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, error.into())
    })
}

fn all<T: DeserializeOwned>(db: &Connection, sql: &str, params: impl Params) -> Result<Vec<T>> {
    let mut query = db.prepare_cached(sql)?;
    let rows = query.query_map(params, |row| json(row, 0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn head(row: &Row<'_>) -> rusqlite::Result<Entry> {
    let mut entry: Entry = json(row, 0)?;
    entry.run.record.trajectory_snapshot_json = row.get(1)?;
    entry.run.record.definitions_json = row.get(2)?;
    Ok(entry)
}

/// # Errors
/// When the ledger cannot be read.
pub fn one(db: &Connection, workflow: &str, touches: Touches<'_>) -> Result<Option<Entry>> {
    let sql = "SELECT entry,trajectory,definitions FROM core_workflows_runs WHERE workflow=?";
    let found = db.query_row(sql, [workflow], head).optional()?;
    let Some(mut entry) = found else {
        return Ok(None);
    };
    let run = &mut entry.run;
    run.agents = agents(db, workflow)?;
    let mut receipts: Vec<Receipt> = match touches {
        Touches::None | Touches::One(_) => Vec::new(),
        Touches::Pending => {
            let sql = "SELECT entry FROM core_workflows_receipts WHERE workflow=? AND pending";
            all(db, sql, [workflow])?
        }
        Touches::All => {
            let sql = "SELECT entry FROM core_workflows_receipts WHERE workflow=?";
            all(db, sql, [workflow])?
        }
    };
    let mut named: Vec<&str> = (run.agents.iter())
        .filter_map(|agent| agent.active_rpc_id.as_deref())
        .collect();
    if let Touches::One(rpc) = touches {
        named.push(rpc);
    }
    for rpc in named {
        receipts.extend(receipt(db, workflow, rpc)?);
    }
    run.receipts = receipts
        .into_iter()
        .map(|receipt| (receipt.rpc_id.clone(), receipt))
        .collect();
    Ok(Some(entry))
}

/// The agents of a workflow, in the order of their creation.
///
/// # Errors
/// When the ledger cannot be read.
pub fn agents(db: &Connection, workflow: &str) -> Result<Vec<Agent>> {
    let sql = "SELECT entry FROM core_workflows_agents WHERE workflow=? ORDER BY position";
    all(db, sql, [workflow])
}

/// # Errors
/// When the ledger cannot be read.
pub fn receipt(db: &Connection, workflow: &str, rpc: &str) -> Result<Option<Receipt>> {
    let sql = "SELECT entry FROM core_workflows_receipts WHERE workflow=? AND rpc=?";
    let found = db.query_row(sql, [workflow, rpc], |row| json(row, 0));
    Ok(found.optional()?)
}

/// The first events of a workflow.
///
/// # Errors
/// When the ledger cannot be read.
pub fn events(db: &Connection, workflow: &str, limit: i64) -> Result<Vec<Event>> {
    let sql = "SELECT entry FROM core_workflows_events WHERE workflow=? ORDER BY seq LIMIT ?";
    all(db, sql, params![workflow, limit])
}

/// # Errors
/// When the ledger cannot be read.
pub fn event(db: &Connection, workflow: &str, seq: i64) -> Result<Option<Event>> {
    let sql = "SELECT entry FROM core_workflows_events WHERE workflow=? AND seq=?";
    Ok(all(db, sql, params![workflow, seq])?.pop())
}

fn names(db: &Connection, sql: &str) -> Result<Vec<String>> {
    let mut query = db.prepare_cached(sql)?;
    let rows = query.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Those that are over, and whose caller may still take the result.
///
/// # Errors
/// When the ledger cannot be read.
pub fn awaited(db: &Connection) -> Result<Vec<String>> {
    let sql = "SELECT workflow FROM core_workflows_runs
         WHERE json_extract(entry,'$.run.held_notice') IS NOT NULL ORDER BY workflow";
    names(db, sql)
}

/// Those with a request that is not answered.
///
/// # Errors
/// When the ledger cannot be read.
pub fn asking(db: &Connection) -> Result<Vec<String>> {
    let sql = "SELECT DISTINCT workflow FROM core_workflows_receipts WHERE pending
         ORDER BY workflow";
    names(db, sql)
}

fn heads(db: &Connection, rest: &str, params: impl Params) -> Result<Vec<Record>> {
    let sql = format!("SELECT entry,trajectory,definitions FROM core_workflows_runs WHERE {rest}");
    let mut query = db.prepare_cached(&sql)?;
    let rows = query.query_map(params, head)?;
    rows.map(|entry| Ok(entry?.run.record)).collect()
}

/// # Errors
/// When the ledger cannot be read.
pub fn head_of(db: &Connection, workflow: &str) -> Result<Option<Record>> {
    Ok(heads(db, "workflow=?", [workflow])?.pop())
}

/// The workflow that this operation of the session started.
///
/// # Errors
/// When the ledger cannot be read.
pub fn by_operation(db: &Connection, parent: &str, operation: &str) -> Result<Option<Record>> {
    Ok(heads(db, "parent=? AND operation=?", [parent, operation])?.pop())
}

/// Those of a session, the newest first.
///
/// # Errors
/// When the ledger cannot be read.
pub fn of_parent(db: &Connection, parent: &str) -> Result<Vec<Record>> {
    heads(
        db,
        "parent=? ORDER BY created_at_ms DESC,workflow DESC",
        [parent],
    )
}

/// Those that run, or whose cleanup is not confirmed. The host asks their
/// Machines, and stops what has to stop.
///
/// # Errors
/// When the ledger cannot be read.
pub fn held(db: &Connection) -> Result<Vec<Record>> {
    heads(db, "held ORDER BY workflow", [])
}

/// Those that their Machine still has to forget.
///
/// # Errors
/// When the ledger cannot be read.
pub fn purgeable(db: &Connection, limit: i64) -> Result<Vec<Record>> {
    heads(
        db,
        "purgeable ORDER BY finished_at_ms,workflow LIMIT ?",
        [limit],
    )
}

/// The agents that are not over, or not cleaned up.
///
/// # Errors
/// When the ledger cannot be read.
pub fn held_agents(db: &Connection) -> Result<Vec<Agent>> {
    let sql = "SELECT entry FROM core_workflows_agents WHERE held ORDER BY workflow,position";
    all(db, sql, [])
}

/// # Errors
/// When the ledger cannot be read.
pub fn agent(db: &Connection, agent: &str) -> Result<Option<Agent>> {
    let sql = "SELECT entry FROM core_workflows_agents WHERE agent=?";
    Ok(all(db, sql, [agent])?.pop())
}

/// The agent that this request of the workflow created.
///
/// # Errors
/// When the ledger cannot be read.
pub fn created_by(db: &Connection, workflow: &str, rpc: &str) -> Result<Option<Agent>> {
    let sql = "SELECT entry FROM core_workflows_agents WHERE workflow=? AND created_by=?";
    Ok(all(db, sql, [workflow, rpc])?.pop())
}

/// Whether a workflow or an agent of this account runs, or is not cleaned up.
///
/// # Errors
/// When the ledger cannot be read.
pub fn holds_account(db: &Connection, account: &str) -> Result<bool> {
    let sql = "SELECT EXISTS(SELECT 1 FROM core_workflows_runs WHERE account=?1 AND held)
                   OR EXISTS(SELECT 1 FROM core_workflows_agents WHERE account=?1 AND held)";
    Ok(db.query_row(sql, [account], |row| row.get(0))?)
}

/// The sessions of all agents.
///
/// # Errors
/// When the ledger cannot be read.
pub fn agent_sessions(db: &Connection) -> Result<Vec<String>> {
    names(db, "SELECT session FROM core_workflows_agents")
}

/// The agent whose session this is.
///
/// # Errors
/// When the ledger cannot be read.
pub fn agent_in(db: &Connection, session: &str) -> Result<Option<Agent>> {
    let sql = "SELECT entry FROM core_workflows_agents WHERE session=?";
    Ok(all(db, sql, [session])?.pop())
}

/// What a new workflow is counted against.
///
/// # Errors
/// When the ledger cannot be read.
pub fn counts(db: &Connection, parent: &str, machine: &str) -> Result<Counts> {
    Ok(db.query_row(
        "SELECT
             (SELECT count(*) FROM core_workflows_runs WHERE parent=? AND held),
             (SELECT count(*) FROM core_workflows_runs WHERE machine=? AND held)",
        [parent, machine],
        |row| {
            Ok(Counts {
                session: row.get(0)?,
                machine: row.get(1)?,
            })
        },
    )?)
}

/// The agents of all workflows on a Machine.
///
/// # Errors
/// When the ledger cannot be read.
pub fn load(db: &Connection, machine: &str) -> Result<Load> {
    Ok(db.query_row(
        "SELECT coalesce(sum(works),0), count(*), coalesce(max(progresses),0)
         FROM core_workflows_agents WHERE machine=? AND held",
        [machine],
        |row| {
            Ok(Load {
                active: row.get(0)?,
                total: row.get(1)?,
                progressing: row.get(2)?,
            })
        },
    )?)
}

/// Add a workflow that starts. The limits are counted again in this commit,
/// because another one may have started since they were read.
///
/// # Errors
/// When there are too many, or when the operation has started one before.
pub fn begin(tx: &Tx<'_>, entry: &Entry) -> Result<()> {
    let record = &entry.run.record;
    let counts = counts(tx, &record.parent_session_id, &record.target_machine_id)?;
    if let Some(full) = over_limit(counts) {
        bail!("too many workflows: {full:?}");
    }
    insert(tx, entry)
}

/// Another workflow may have taken the room since it was read. `new`: this one
/// has one more agent, and not only one more turn. `others`: other children.
///
/// # Errors
/// When there are too many.
pub fn within_room(tx: &Tx<'_>, machine: &str, others: Load, new: bool) -> Result<()> {
    let own = load(tx, machine)?;
    ensure!(
        own.active + others.active <= MAX_ACTIVE_DURABLE_CHILDREN_PER_MACHINE
            && (!new || own.total + others.total <= MAX_TOTAL_DURABLE_CHILDREN_PER_MACHINE),
        "too many children on the Machine"
    );
    Ok(())
}

/// The entry without what never changes.
fn text(entry: &Entry) -> Result<String> {
    let mut entry = Entry {
        run: Run {
            agents: Vec::new(),
            receipts: std::collections::BTreeMap::new(),
            ..entry.run.clone()
        },
        ..*entry
    };
    entry.run.record.trajectory_snapshot_json.clear();
    entry.run.record.definitions_json.clear();
    Ok(serde_json::to_string(&entry)?)
}

fn insert(tx: &Tx<'_>, entry: &Entry) -> Result<()> {
    let record = &entry.run.record;
    tx.prepare_cached("INSERT INTO core_workflows_runs VALUES(?,?,?,?,?,?,?,?,?,?,?,?)")?
        .execute(params![
            record.workflow_id,
            record.parent_session_id,
            record.operation_id,
            record.provider_account_id,
            record.target_machine_id,
            record.is_held(),
            record.is_purgeable(),
            record.created_at_ms,
            record.finished_at_ms,
            text(entry)?,
            record.trajectory_snapshot_json,
            record.definitions_json,
        ])?;
    Ok(())
}

/// Store what a step changed. `before` is the entry that the step began with.
///
/// # Errors
/// When there is no such workflow.
pub fn update(tx: &Tx<'_>, before: &Entry, after: &Entry, event: Option<&Event>) -> Result<()> {
    let record = &after.run.record;
    let changed = tx.execute(
        "UPDATE core_workflows_runs SET held=?2, purgeable=?3, finished_at_ms=?4, entry=?5
         WHERE workflow=?1",
        params![
            record.workflow_id,
            record.is_held(),
            record.is_purgeable(),
            record.finished_at_ms,
            text(after)?,
        ],
    )?;
    ensure!(changed == 1, "no such workflow");
    for (position, agent) in after.run.agents.iter().enumerate() {
        if before.run.agents.get(position) != Some(agent) {
            put_agent(tx, position, agent)?;
        }
    }
    for (rpc, receipt) in &after.run.receipts {
        if before.run.receipts.get(rpc) != Some(receipt) {
            put_receipt(tx, receipt)?;
        }
    }
    event.map_or(Ok(()), |event| add_event(tx, event))
}

fn put_agent(tx: &Tx<'_>, position: usize, agent: &Agent) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO core_workflows_agents VALUES(?,?,?,?,?,?,?,?,?,?,?)
         ON CONFLICT(agent) DO UPDATE SET works=excluded.works, held=excluded.held,
             progresses=excluded.progresses, entry=excluded.entry",
    )?
    .execute(params![
        agent.agent_id,
        agent.workflow_id,
        i64::try_from(position)?,
        agent.session_id,
        agent.create_rpc_id,
        agent.provider_account_id,
        agent.runtime_machine_id,
        agent.works(),
        agent.is_held(),
        agent.progresses(),
        serde_json::to_string(agent)?,
    ])?;
    Ok(())
}

fn put_receipt(tx: &Tx<'_>, receipt: &Receipt) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO core_workflows_receipts VALUES(?,?,?,?)
         ON CONFLICT(workflow,rpc) DO UPDATE SET pending=excluded.pending, entry=excluded.entry",
    )?
    .execute(params![
        receipt.workflow_id,
        receipt.rpc_id,
        receipt.state == RpcState::Pending,
        serde_json::to_string(receipt)?,
    ])?;
    Ok(())
}

fn add_event(tx: &Tx<'_>, event: &Event) -> Result<()> {
    tx.prepare_cached("INSERT INTO core_workflows_events VALUES(?,?,?)")?
        .execute(params![
            event.workflow_id,
            event.seq,
            serde_json::to_string(event)?
        ])?;
    Ok(())
}

/// Its session was purged.
///
/// # Errors
/// When the workflow is not over.
pub fn forget(tx: &Tx<'_>, workflow: &str) -> Result<()> {
    let sql = "DELETE FROM core_workflows_runs WHERE workflow=? AND NOT held";
    ensure!(
        tx.execute(sql, [workflow])? == 1,
        "the workflow is not over"
    );
    for table in ["agents", "receipts", "events"] {
        let sql = format!("DELETE FROM core_workflows_{table} WHERE workflow=?");
        tx.execute(&sql, [workflow])?;
    }
    Ok(())
}

/// A workflow with all that belongs to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Whole {
    entry: Entry,
    events: Vec<Event>,
}

/// Whether the actor can go on exactly where the main Store is.
fn fits(whole: &Whole) -> Result<()> {
    let (run, told) = (&whole.entry.run, whole.entry.told);
    let record = &run.record;
    ensure!(
        !(told && record.state.is_active()),
        "its session has a notice, but it is not over"
    );
    ensure!(
        run.held_notice.is_none(),
        "its caller may still take the result"
    );
    let own = |agent: &Agent| agent.parent_session_id == record.parent_session_id;
    ensure!(run.agents.iter().all(own), "an agent of another session");
    for (seq, event) in (1..).zip(&whole.events) {
        ensure!(event.seq == seq, "event {seq} is missing");
    }
    Ok(())
}

impl Domain for WorkflowTables {
    const FORMAT: u32 = ledger_format::WORK;
    const REPEATS: bool = true;
    const TOGETHER: &'static [&'static str] = &crate::store::notices::moving::WORK;
    type Rows = Vec<Whole>;

    fn main_tables() -> Vec<String> {
        FENCED.map(Into::into).into()
    }

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.workflows
    }

    async fn read_main(store: &Store) -> Result<Vec<Whole>> {
        let StorageBackend::Sqlite(db) = &store.backend else {
            bail!("only the workflows of a SQLite Store move")
        };
        let (mut rows, mut refused) = (Vec::new(), Vec::new());
        for record in db.all_workflows().await? {
            let id = record.workflow_id.clone();
            let receipts = db.workflow_rpc_receipts(&id).await?;
            let events = db.list_workflow_events(&id, i64::MAX).await?;
            let notice = db.notice_of_workflow(&id).await?;
            let held = |state: NoticeDeliveryState| state == NoticeDeliveryState::PendingSync;
            let length = |event: &Event| i64::try_from(event.body.chars().count());
            // Nobody hears of one that is over, or whose conversation is gone.
            let clear_generation = if record.state.is_active() && record.clear_generation == 0 {
                db.clears_of(&record.parent_session_id).await?
            } else {
                0
            };
            let whole = Whole {
                entry: Entry {
                    clear_generation,
                    run: Run {
                        agents: db.list_workflow_agents(&id).await?,
                        receipt_count: i64::try_from(receipts.len())?,
                        event_count: i64::try_from(events.len())?,
                        event_length: events.iter().map(length).sum::<Result<_, _>>()?,
                        held_notice: notice
                            .clone()
                            .and_then(|(state, text)| held(state).then_some(text)),
                        receipts: receipts
                            .into_iter()
                            .map(|receipt| (receipt.rpc_id.clone(), receipt))
                            .collect(),
                        record,
                    },
                    // Whether the last Controller sent the start is not known, so
                    // nobody sends it again. The next question to the Machine
                    // tells.
                    asked: true,
                    told: notice.is_some_and(|(state, _)| !held(state)),
                },
                events,
            };
            if let Err(why) = fits(&whole) {
                let session = &whole.entry.run.record.parent_session_id;
                refused.push(format!("the workflow {id} of session {session}: {why:#}"));
            }
            rows.push(whole);
        }
        // All of them, so that nobody has to try again to find the next one.
        ensure!(refused.is_empty(), "cannot move: {}", refused.join("; "));
        Ok(rows)
    }

    fn read(db: &Connection) -> Result<Vec<Whole>> {
        let mut query = db.prepare("SELECT workflow FROM core_workflows_runs ORDER BY workflow")?;
        let ids = query.query_map([], |row| row.get::<_, String>(0))?;
        ids.map(|id| {
            let id = id?;
            Ok(Whole {
                entry: one(db, &id, Touches::All)?.context("no such workflow")?,
                events: events(db, &id, i64::MAX)?,
            })
        })
        .collect()
    }

    fn write(tx: &Tx<'_>, rows: &Vec<Whole>, at_ms: i64) -> Result<()> {
        for Whole { entry, events } in rows {
            insert(tx, entry)?;
            for (position, agent) in entry.run.agents.iter().enumerate() {
                put_agent(tx, position, agent)?;
            }
            for receipt in entry.run.receipts.values() {
                put_receipt(tx, receipt)?;
            }
            for event in events {
                add_event(tx, event)?;
            }
        }
        tx.execute(
            "INSERT INTO core_workflows_moved(singleton,at_ms) VALUES(1,?)",
            params![at_ms],
        )?;
        Ok(())
    }
}

impl Back for WorkflowTables {
    const TABLES: &'static [&'static str] = &[
        "core_workflows_runs",
        "core_workflows_agents",
        "core_workflows_receipts",
        "core_workflows_events",
        "core_workflows_moved",
    ];

    fn for_main(db: &Connection) -> Result<Vec<Whole>> {
        let mut rows = Self::read(db)?;
        for Whole { entry, .. } in &mut rows {
            let record = &entry.run.record;
            let id = &record.workflow_id;
            ensure!(!record.state.is_active(), "the workflow {id} is not over");
            ensure!(
                entry.run.held_notice.is_none(),
                "the caller of the workflow {id} may still take its result"
            );
            // What the main Store says of each that is over.
            entry.asked = true;
            entry.clear_generation = 0;
        }
        Ok(rows)
    }

    fn tables(rows: &Vec<Whole>) -> Result<Vec<Table>> {
        let mut all = [const { Vec::new() }; 4];
        for Whole { entry, events } in rows {
            all[0].push(serde_json::to_value(&entry.run.record)?);
            for agent in &entry.run.agents {
                all[1].push(serde_json::to_value(agent)?);
            }
            for receipt in entry.run.receipts.values() {
                all[2].push(serde_json::to_value(receipt)?);
            }
            for event in events {
                all[3].push(serde_json::to_value(event)?);
            }
        }
        let [runs, agents, receipts, events] = all;
        let table = |name, key, rows| Table {
            name,
            key,
            kept: &[],
            rows,
        };
        Ok(vec![
            table("workflows", &["workflow_id"], runs),
            table("workflow_agents", &["agent_id"], agents),
            table(
                "workflow_rpc_receipts",
                &["workflow_id", "rpc_id"],
                receipts,
            ),
            table("workflow_events", &["workflow_id", "seq"], events),
        ])
    }
}

/// From the mark on, these rows of the main Store do not change any more. They
/// can still be deleted with their session.
pub(in crate::store) const FENCED: [&str; 4] = [
    "workflows",
    "workflow_events",
    "workflow_agents",
    "workflow_rpc_receipts",
];

#[cfg(test)]
#[path = "ledger_tests.rs"]
mod tests;
