//! Managed calls as rows of the Home ledger, for the actor `call:<id>`.
//! Nothing in production uses this yet. The approvals move with them, but nothing
//! changes one here yet.
use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{OptionalExtension as _, params};
use serde_json::json;

use super::approvals::{self, ManagedCallApproval as Approval, steps::Asked};
use super::{Record, Request, Row, StorageBackend, Store, checksum, rules, sql};
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx},
    ledger_format,
    store::{
        ledger_place::{Back, Domain, Place, Table},
        task_notifications::Intent,
    },
    task_notifications::Occurrence,
};

pub mod approval_reads;
pub mod reads;

pub struct CallTables;

impl CoreTables for CallTables {
    const NAME: &'static str = "calls";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_calls_records(
            admission_order INTEGER PRIMARY KEY,
            call TEXT NOT NULL UNIQUE,
            parent TEXT NOT NULL,
            request TEXT NOT NULL,
            request_document TEXT NOT NULL,
            child TEXT NOT NULL,
            state TEXT NOT NULL,
            active INTEGER NOT NULL,
            revision INTEGER NOT NULL,
            -- The whole call, and its digest: what a change is compared with.
            document TEXT NOT NULL,
            document_sha256 TEXT NOT NULL,
            -- The turn of the owner whose budget it counts against.
            owner_turn INTEGER,
            dismissed INTEGER NOT NULL,
            -- Who gets a push about its end. NULL for a system session.
            owner TEXT,
            clear_generation INTEGER NOT NULL,
            -- The parent was given a notice about its end.
            told INTEGER NOT NULL,
            -- The parent has read the result.
            read INTEGER NOT NULL,
            UNIQUE(parent, request)
        ) STRICT;
        CREATE UNIQUE INDEX core_calls_active_child ON core_calls_records(child) WHERE active;
        CREATE INDEX core_calls_parent ON core_calls_records(parent, admission_order);
        CREATE INDEX core_calls_child ON core_calls_records(child, admission_order);
        CREATE INDEX core_calls_turn ON core_calls_records(parent, owner_turn);
        CREATE INDEX core_calls_active ON core_calls_records(admission_order) WHERE active;
        -- Which call runs for a review input.
        CREATE TABLE core_calls_inputs(
            parent TEXT NOT NULL,
            identity TEXT NOT NULL,
            call TEXT NOT NULL,
            PRIMARY KEY(parent, identity)
        ) STRICT;
        CREATE INDEX core_calls_input_owner ON core_calls_inputs(call);
        -- Which call gives a review its result. It may be the review itself.
        CREATE TABLE core_calls_sources(
            call TEXT PRIMARY KEY,
            parent TEXT NOT NULL,
            source TEXT NOT NULL
        ) STRICT;
        CREATE INDEX core_calls_source ON core_calls_sources(source);
        -- Ends that nobody has taken for the owner's notifications yet.
        CREATE TABLE core_calls_occurrences(
            dedupe_key TEXT PRIMARY KEY,
            owner TEXT NOT NULL,
            session TEXT NOT NULL,
            category TEXT NOT NULL,
            destination TEXT NOT NULL,
            marker TEXT NOT NULL,
            due_at_ms INTEGER NOT NULL,
            expires_at_ms INTEGER NOT NULL
        ) STRICT;
        CREATE INDEX core_calls_due ON core_calls_occurrences(due_at_ms);
        -- What a person allows or declines, before there is a call.
        CREATE TABLE core_calls_approvals(
            approval TEXT PRIMARY KEY,
            parent TEXT NOT NULL,
            request TEXT NOT NULL,
            scope_kind TEXT NOT NULL,
            scope TEXT NOT NULL,
            state TEXT NOT NULL,
            -- Still asked, or allowed and not used yet.
            live INTEGER NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            entry TEXT NOT NULL
        ) STRICT;
        CREATE UNIQUE INDEX core_calls_approvals_live
            ON core_calls_approvals(parent, request, scope_kind, scope) WHERE live;
        -- Counts the changes of what a session is asked.
        CREATE TABLE core_calls_prompts(
            parent TEXT PRIMARY KEY,
            revision INTEGER NOT NULL
        ) STRICT;
        -- Present once this ledger, and not the main Store, has the calls.
        CREATE TABLE core_calls_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            at_ms INTEGER NOT NULL,
            -- Of the move that brought them, as in the mark of the main Store.
            generation TEXT NOT NULL DEFAULT ''
        ) STRICT;
    "];
}

type Tx<'a> = CoreTx<'a, CallTables>;

/// A row as it is stored. The documents keep their bytes when they move.
#[derive(Clone, PartialEq, sqlx::FromRow)]
pub struct Stored {
    admission_order: i64,
    call_id: String,
    parent_session_id: String,
    request_id: String,
    request_document: String,
    child_session_id: String,
    state: String,
    revision: i64,
    document: String,
    document_sha256: String,
    owner_turn: Option<i64>,
    dismissed: bool,
    told: bool,
    #[sqlx(default)]
    owner: Option<String>,
    #[sqlx(default)]
    clear_generation: i64,
    #[sqlx(default)]
    read: bool,
}

#[derive(Clone, PartialEq)]
pub struct Entry {
    pub record: Record,
    pub request: Request,
    pub owner_turn: Option<i64>,
    pub dismissed: bool,
    /// Who gets a push about its end. `None` for a system session.
    pub owner: Option<String>,
    /// Of the conversation that hears of its end.
    pub clear_generation: u64,
    /// The parent was given a notice about its end.
    pub told: bool,
    /// The parent has read the result.
    pub read: bool,
}

const COLUMNS: &str = "admission_order,call,parent,request,request_document,child,state,revision,\
     document,document_sha256,owner_turn,dismissed,told,owner,clear_generation,read";

impl Stored {
    fn of(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            admission_order: row.get(0)?,
            call_id: row.get(1)?,
            parent_session_id: row.get(2)?,
            request_id: row.get(3)?,
            request_document: row.get(4)?,
            child_session_id: row.get(5)?,
            state: row.get(6)?,
            revision: row.get(7)?,
            document: row.get(8)?,
            document_sha256: row.get(9)?,
            owner_turn: row.get(10)?,
            dismissed: row.get(11)?,
            told: row.get(12)?,
            owner: row.get(13)?,
            clear_generation: row.get(14)?,
            read: row.get(15)?,
        })
    }

    /// Checked like a row of the main Store.
    fn decode(self) -> Result<Entry> {
        let row = Row {
            call_id: self.call_id,
            parent_session_id: self.parent_session_id,
            request_id: self.request_id,
            request_document: self.request_document,
            child_session_id: self.child_session_id,
            state: self.state,
            revision: self.revision,
            document: self.document,
            document_sha256: self.document_sha256,
        };
        let (record, request) = row.decode()?;
        Ok(Entry {
            record,
            request,
            owner_turn: self.owner_turn,
            dismissed: self.dismissed,
            owner: self.owner,
            clear_generation: u64::try_from(self.clear_generation)?,
            told: self.told,
            read: self.read,
        })
    }

    fn active(&self) -> bool {
        !matches!(self.state.as_str(), "completed" | "failed" | "cancelled")
    }

    fn insert(&self, tx: &Tx<'_>) -> Result<()> {
        // The order of a new call is the next one.
        let order = (self.admission_order != 0).then_some(self.admission_order);
        tx.prepare_cached(
            "INSERT INTO core_calls_records(admission_order,call,parent,request,request_document,
                 child,state,revision,document,document_sha256,owner_turn,dismissed,told,owner,
                 clear_generation,read,active)
             VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        )?
        .execute(params![
            order,
            self.call_id,
            self.parent_session_id,
            self.request_id,
            self.request_document,
            self.child_session_id,
            self.state,
            self.revision,
            self.document,
            self.document_sha256,
            self.owner_turn,
            self.dismissed,
            self.told,
            self.owner,
            self.clear_generation,
            self.read,
            self.active(),
        ])?;
        Ok(())
    }
}

impl Entry {
    fn stored(&self) -> Result<Stored> {
        let record = &self.record;
        let document = serde_json::to_string(record)?;
        Ok(Stored {
            admission_order: 0,
            call_id: record.call_id.clone(),
            parent_session_id: record.placement.parent_session_id.clone(),
            request_id: record.request_id.clone(),
            request_document: serde_json::to_string(&self.request)?,
            child_session_id: record.child_session_id.clone(),
            state: record.state.code().into(),
            revision: i64::try_from(record.revision)?,
            document_sha256: checksum(&document),
            document,
            owner_turn: self.owner_turn,
            dismissed: self.dismissed,
            told: self.told,
            owner: self.owner.clone(),
            clear_generation: i64::try_from(self.clear_generation)?,
            read: self.read,
        })
    }
}

/// What a change names as the version that it saw.
///
/// # Errors
/// When the record cannot be written as JSON.
pub fn digest(record: &Record) -> Result<String> {
    Ok(checksum(&serde_json::to_string(record)?))
}

/// The checks of an admission that need no database.
///
/// # Errors
/// When the call is not new, or does not match its request.
pub fn check_admission(record: &Record, request: &Request) -> Result<()> {
    Store::check_call_admission(record, request)?;
    Request::parse(serde_json::to_string(request)?.as_bytes())?;
    Ok(())
}

/// Add a new call.
///
/// # Errors
/// When the parent has used the request, or another call has the child.
pub fn admit(tx: &Tx<'_>, entry: &Entry) -> Result<()> {
    entry.stored()?.insert(tx)
}

/// Nothing, if this approval still allows a call for this request. In the commit of the
/// admission, so that a withdrawal is before it or after it.
///
/// # Errors
/// When it was taken back.
pub fn check_launch(tx: &Tx<'_>, call: &Record, approval: &str) -> Result<()> {
    let parent = &call.placement.parent_session_id;
    let allows = approval_reads::allows(tx, parent, approval, &call.request_id)?;
    ensure!(allows, approvals::WITHDRAWN);
    Ok(())
}

/// Nothing, if this request has no call. In the commit of a withdrawal.
///
/// # Errors
/// When a call was faster.
pub fn check_no_call(tx: &Tx<'_>, parent: &str, request: &str) -> Result<()> {
    let call = reads::by_request(tx, parent, request)?;
    ensure!(call.is_none(), approvals::CALL_WAS_FASTER);
    Ok(())
}

/// Replace a call that still has the revision `from`.
///
/// # Errors
/// When it was changed since.
pub fn change(tx: &Tx<'_>, from: u64, entry: &Entry) -> Result<()> {
    let row = entry.stored()?;
    let changed = tx.execute(
        "UPDATE core_calls_records SET state=?3, active=?4, revision=?5, document=?6,
             document_sha256=?7, dismissed=?8, told=?9, clear_generation=?10, read=?11
         WHERE call=?1 AND revision=?2",
        params![
            row.call_id,
            i64::try_from(from)?,
            row.state,
            row.active(),
            row.revision,
            row.document,
            row.document_sha256,
            row.dismissed,
            row.told,
            row.clear_generation,
            row.read,
        ],
    )?;
    ensure!(changed == 1, "the call was changed meanwhile");
    Ok(())
}

/// Keep the end of a call until its owner's notifications take it.
///
/// # Errors
/// When it was kept before.
pub fn occurred(tx: &Tx<'_>, owner: &str, occurrence: &Occurrence, now_ms: i64) -> Result<()> {
    let category = occurrence.category;
    tx.execute(
        "INSERT INTO core_calls_occurrences VALUES(?,?,?,?,?,?,?,?)",
        params![
            occurrence.dedupe_key,
            owner,
            occurrence.session_id,
            category.code(),
            occurrence.destination,
            occurrence.marker,
            now_ms.saturating_add(category.delay_ms()),
            now_ms.saturating_add(category.ttl_ms()),
        ],
    )?;
    Ok(())
}

/// The owner's notifications have it now.
///
/// # Errors
/// When it cannot be deleted.
pub fn taken(tx: &Tx<'_>, occurrence: &Intent) -> Result<()> {
    let sql = "DELETE FROM core_calls_occurrences WHERE dedupe_key=?";
    tx.execute(sql, [&occurrence.dedupe_key])?;
    Ok(())
}

/// The call that gives a review its result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub call: String,
    /// The input that the review reserves for itself.
    reserves: Option<String>,
    known: bool,
}

/// Which call gives `record` its result. Decided once, and read again in the
/// commit, because another review may have reserved the input since.
///
/// # Errors
/// When a reservation names a call that is not there.
pub fn source(db: &Connection, record: &Record, identity: &str) -> Result<Source> {
    let parent = &record.placement.parent_session_id;
    if let Some(call) = reads::source(db, parent, &record.call_id)? {
        return Ok(Source {
            call,
            reserves: None,
            known: true,
        });
    }
    let mut identity = identity.to_owned();
    let mut query =
        db.prepare_cached("SELECT call FROM core_calls_inputs WHERE parent=? AND identity=?")?;
    for _ in 0..rules::MAX_ATTEMPTS {
        let owner: Option<String> = query
            .query_row([parent, &identity], |row| row.get(0))
            .optional()?;
        let Some(owner) = owner else {
            return Ok(Source {
                call: record.call_id.clone(),
                reserves: Some(identity),
                known: false,
            });
        };
        let original = reads::one(db, &owner)?.context("review input owner missing")?;
        if rules::takes_from(&original.record, record) {
            return Ok(Source {
                call: owner,
                reserves: None,
                known: false,
            });
        }
        identity = rules::next_input(&identity, &owner);
    }
    bail!("review retry history limit")
}

/// Store what [`source`] said.
///
/// # Errors
/// When it would say something else now.
pub fn reserve(tx: &Tx<'_>, record: &Record, identity: &str, said: &Source) -> Result<()> {
    let now = source(tx, record, identity)?;
    ensure!(now == *said, "the review input was reserved meanwhile");
    if said.known {
        return Ok(());
    }
    let parent = &record.placement.parent_session_id;
    if let Some(identity) = &said.reserves {
        let sql = "INSERT INTO core_calls_inputs VALUES(?,?,?)";
        tx.execute(sql, [parent, identity, &record.call_id])?;
    }
    let sql = "INSERT INTO core_calls_sources VALUES(?,?,?)";
    tx.execute(sql, [&record.call_id, parent, &said.call])?;
    Ok(())
}

/// Its parent was purged.
///
/// # Errors
/// When the call is not over.
pub fn forget(tx: &Tx<'_>, call: &str) -> Result<()> {
    let sql = "DELETE FROM core_calls_records WHERE call=? AND NOT active";
    ensure!(tx.execute(sql, [call])? == 1, "the call is not over");
    tx.execute("DELETE FROM core_calls_inputs WHERE call=?", [call])?;
    let sql = "DELETE FROM core_calls_sources WHERE call=?1 OR source=?1";
    tx.execute(sql, [call])?;
    Ok(())
}

/// Every row, sorted, in the state that it has. The occurrences stay behind: the
/// main Store delivers its own.
#[derive(Clone, PartialEq)]
pub struct Rows {
    calls: Vec<Stored>,
    /// Parent, identity and call.
    inputs: Vec<(String, String, String)>,
    /// Call, parent and source.
    sources: Vec<(String, String, String)>,
    approvals: Vec<Approval>,
    /// Parent and revision.
    prompts: Vec<(String, i64)>,
}

/// Only an open call still needs to know who hears of its end, and in which
/// conversation. Nobody hears of the calls of a system session or of nobody.
const MAIN: &str = "SELECT c.admission_order, c.call_id, c.parent_session_id, c.request_id, \
     c.request_document, c.child_session_id, c.state, c.revision, c.document, c.document_sha256, \
     c.owner_turn, c.dismissed, \
     EXISTS(SELECT 1 FROM managed_call_notices n WHERE n.call_id = c.call_id) AS told, \
     CASE WHEN c.state NOT IN ('completed', 'failed', 'cancelled') AND NOT s.system \
         THEN s.owner_user_id END AS owner, \
     CASE WHEN c.state NOT IN ('completed', 'failed', 'cancelled') \
         THEN COALESCE(g.generation, 0) ELSE 0 END AS clear_generation \
     FROM managed_agent_calls c \
     LEFT JOIN sessions s ON s.id = c.parent_session_id \
     LEFT JOIN session_widget_clears g ON g.session_id = c.parent_session_id \
     ORDER BY c.admission_order";

/// Whether the actor can go on exactly where the main Store is.
fn fits(call: &Stored) -> Result<()> {
    let entry = call.clone().decode()?;
    if !call.active() {
        return Ok(());
    }
    ensure!(!entry.told, "its parent has a notice, but it is not over");
    // A change names the version that it saw. The main Store would refuse every
    // change of this one.
    ensure!(
        digest(&entry.record)? == call.document_sha256,
        "this release writes it in another way"
    );
    Ok(())
}

fn insert_approval(tx: &Tx<'_>, approval: &Approval) -> Result<()> {
    use approvals::ApprovalState::{Decided, Waiting};
    tx.prepare_cached("INSERT INTO core_calls_approvals VALUES(?,?,?,?,?,?,?,?,?)")?
        .execute(params![
            approval.approval_id,
            approval.parent_session_id,
            approval.request_id,
            approval.scope_kind.code(),
            approval.scope_value,
            approval.state.code(),
            matches!(approval.state, Waiting | Decided),
            approval.expires_at_ms,
            serde_json::to_string(approval)?,
        ])?;
    Ok(())
}

/// Make the approvals of this parent `after`, if they still are `before`.
///
/// # Errors
/// When they were changed meanwhile, or are of another parent.
pub fn change_approvals(tx: &Tx<'_>, parent: &str, before: &Asked, after: &Asked) -> Result<()> {
    let now = approval_reads::of_parent(tx, parent)?;
    ensure!(now == *before, "the approvals were changed meanwhile");
    // Those that are over make room first.
    let delete = "DELETE FROM core_calls_approvals WHERE approval=?";
    for old in &before.approvals {
        if !after.approvals.contains(old) {
            tx.prepare_cached(delete)?.execute([&old.approval_id])?;
        }
    }
    for new in &after.approvals {
        ensure!(new.parent_session_id == parent, "asked of another session");
        if !before.approvals.contains(new) {
            insert_approval(tx, new)?;
        }
    }
    let sql = "INSERT INTO core_calls_prompts VALUES(?1,?2)
        ON CONFLICT(parent) DO UPDATE SET revision=?2";
    tx.execute(sql, params![parent, after.revision])?;
    Ok(())
}

fn all_approvals(db: &Connection) -> Result<Vec<Approval>> {
    let mut query = db.prepare("SELECT entry FROM core_calls_approvals ORDER BY approval")?;
    let entries = query.query_map([], |row| row.get::<_, String>(0))?;
    entries
        .map(|entry| Ok(serde_json::from_str(&entry?)?))
        .collect()
}

impl Domain for CallTables {
    const FORMAT: u32 = ledger_format::WORK;
    const REPEATS: bool = true;
    const TOGETHER: &'static [&'static str] = &crate::store::notices::moving::WORK;
    type Rows = Rows;

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.calls.place
    }

    async fn read_main(store: &Store) -> Result<Rows> {
        let StorageBackend::Sqlite(db) = &store.backend else {
            bail!("only the calls of a SQLite Store move")
        };
        // Checked again under the calls mark, and during the comparison on return.
        crate::store::subagents::require_empty(&db.pool).await?;
        let calls: Vec<Stored> = sql::query_as(MAIN).fetch_all(&db.pool).await?;
        for call in &calls {
            fits(call).with_context(|| format!("the call {} cannot move", call.call_id))?;
        }
        let inputs = "SELECT parent_session_id, input_identity, call_id FROM managed_review_inputs \
                      ORDER BY 1, 2";
        let sources = "SELECT call_id, parent_session_id, source_call_id \
                       FROM managed_review_sources ORDER BY 1";
        let (approvals, prompts) = approvals::everything(db).await?;
        Ok(Rows {
            calls,
            approvals,
            prompts,
            inputs: sql::query_as(inputs).fetch_all(&db.pool).await?,
            sources: sql::query_as(sources).fetch_all(&db.pool).await?,
        })
    }

    fn read(db: &Connection) -> Result<Rows> {
        let three = |sql: &str| -> Result<Vec<_>> {
            let mut query = db.prepare(sql)?;
            let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
            Ok(rows.collect::<Result<_, _>>()?)
        };
        let mut prompts =
            db.prepare("SELECT parent,revision FROM core_calls_prompts ORDER BY 1")?;
        let prompts = prompts.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(Rows {
            calls: reads::stored(db, "1 ORDER BY admission_order", [])?,
            inputs: three("SELECT parent,identity,call FROM core_calls_inputs ORDER BY 1,2")?,
            sources: three("SELECT call,parent,source FROM core_calls_sources ORDER BY 1")?,
            approvals: all_approvals(db)?,
            prompts: prompts.collect::<Result<_, _>>()?,
        })
    }

    fn write(tx: &Tx<'_>, rows: &Rows, at_ms: i64) -> Result<()> {
        for call in &rows.calls {
            call.insert(tx)?;
        }
        for (table, rows) in [("inputs", &rows.inputs), ("sources", &rows.sources)] {
            let sql = format!("INSERT INTO core_calls_{table} VALUES(?,?,?)");
            for (a, b, c) in rows {
                tx.prepare_cached(&sql)?.execute([a, b, c])?;
            }
        }
        for approval in &rows.approvals {
            insert_approval(tx, approval)?;
        }
        for (parent, revision) in &rows.prompts {
            let sql = "INSERT INTO core_calls_prompts VALUES(?,?)";
            tx.execute(sql, params![parent, revision])?;
        }
        tx.execute(
            "INSERT INTO core_calls_moved(singleton,at_ms) VALUES(1,?)",
            params![at_ms],
        )?;
        Ok(())
    }
}

impl Back for CallTables {
    const TABLES: &'static [&'static str] = &[
        "core_calls_records",
        "core_calls_inputs",
        "core_calls_sources",
        "core_calls_occurrences",
        "core_calls_approvals",
        "core_calls_prompts",
        "core_calls_moved",
    ];

    fn for_main(db: &Connection) -> Result<Rows> {
        let mut rows = Self::read(db)?;
        for call in &mut rows.calls {
            ensure!(!call.active(), "the call {} is not over", call.call_id);
            // The main Store asks its own rows for these, and not for a call that is over.
            call.owner = None;
            call.clear_generation = 0;
            call.read = false;
        }
        Ok(rows)
    }

    fn tables(rows: &Rows) -> Result<Vec<Table>> {
        let calls = rows.calls.iter().map(|call| {
            let entry = call.clone().decode()?;
            let finished = rules::notice_finished_at(&entry.record);
            let notify = entry
                .request
                .labels
                .get(crate::managed_calls::review::NOTIFY);
            Ok(json!({
                "admission_order": call.admission_order,
                "call_id": call.call_id,
                "parent_session_id": call.parent_session_id,
                "request_id": call.request_id,
                "request_document": call.request_document,
                "child_session_id": call.child_session_id,
                "state": call.state,
                "revision": call.revision,
                "document": call.document,
                "document_sha256": call.document_sha256,
                "dismissed": call.dismissed,
                "notice_finished_at_ms": finished,
                "notice_parent": finished.is_some(),
                "owner_turn": call.owner_turn,
                "request_notify_parent": notify.is_some_and(|value| value == "parent"),
            }))
        });
        let inputs = rows.inputs.iter().map(|(parent, identity, call)| {
            json!({"parent_session_id": parent, "input_identity": identity, "call_id": call})
        });
        let sources = rows.sources.iter().map(|(call, parent, source)| {
            json!({"call_id": call, "parent_session_id": parent, "source_call_id": source})
        });
        let prompts = rows.prompts.iter().map(
            |(parent, revision)| json!({"parent_session_id": parent, "prompt_revision": revision}),
        );
        let approvals = rows.approvals.iter().map(serde_json::to_value);
        let table = |name, key, rows| Table {
            name,
            key,
            kept: &[],
            rows,
        };
        Ok(vec![
            Table {
                name: "managed_agent_calls",
                key: &["call_id"],
                // Those of a call from before the move are as its release wrote them.
                kept: &[
                    "notice_finished_at_ms",
                    "notice_parent",
                    "request_notify_parent",
                ],
                rows: calls.collect::<Result<_>>()?,
            },
            table(
                "managed_review_inputs",
                &["parent_session_id", "input_identity"],
                inputs.collect(),
            ),
            table(
                "managed_review_sources",
                &["parent_session_id", "call_id"],
                sources.collect(),
            ),
            table(
                "managed_call_approvals",
                &["approval_id"],
                approvals.collect::<Result<_, _>>()?,
            ),
            table(
                "managed_call_approval_revisions",
                &["parent_session_id"],
                prompts.collect(),
            ),
        ])
    }
}

/// From the mark on, these rows of the main Store do not change any more. They
/// can still be deleted with their session.
pub(in crate::store) const FENCED: [&str; 5] = [
    "managed_agent_calls",
    "managed_review_inputs",
    "managed_review_sources",
    "managed_call_approvals",
    "managed_call_approval_revisions",
];

#[cfg(test)]
mod tests;
