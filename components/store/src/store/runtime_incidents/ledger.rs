//! Incidents in the Home ledger. Core writes them itself: an incident is a
//! record, and no actor decides anything about it.
use std::path::Path;

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{OptionalExtension as _, params};
use tokio::task::spawn_blocking;

use super::{ReceivedIncident, merge_jsonb_values};
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger, WriteClass},
    ledger_format,
    store::{
        RuntimeIncident, RuntimeIncidentWrite, StorageBackend, Store,
        ledger_place::{self, Domain, Switch},
        observed_sql as sql, strip_nul, strip_nul_str,
    },
};

pub(in crate::store) type Place = ledger_place::Place<Ledger>;

struct SignalTables;

impl CoreTables for SignalTables {
    const NAME: &'static str = "signal";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_signal_incidents(
            id TEXT PRIMARY KEY,
            occurred_at_ms INTEGER NOT NULL,
            received_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            source TEXT NOT NULL,
            classification TEXT NOT NULL,
            severity TEXT NOT NULL,
            state TEXT NOT NULL,
            summary TEXT NOT NULL,
            fingerprint TEXT NOT NULL,
            session_id TEXT,
            client_id TEXT,
            machine_id TEXT,
            trace_id TEXT,
            build TEXT,
            evidence_start_ms INTEGER NOT NULL,
            evidence_end_ms INTEGER NOT NULL,
            detail TEXT NOT NULL CHECK(json_valid(detail)),
            recovered_at_ms INTEGER,
            recovery_outcome TEXT
        ) STRICT;
        CREATE INDEX core_signal_occurred ON core_signal_incidents(occurred_at_ms);
        CREATE INDEX core_signal_received ON core_signal_incidents(received_at_ms,id);
        CREATE INDEX core_signal_open ON core_signal_incidents(session_id)
            WHERE state='active';
        -- Present once this ledger, and not the main Store, has them.
        CREATE TABLE core_signal_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            entries INTEGER NOT NULL,
            at_ms INTEGER NOT NULL
        ) STRICT;
    "];
}

const COLUMNS: &str = "id,occurred_at_ms,received_at_ms,updated_at_ms,source,classification,\
     severity,state,summary,fingerprint,session_id,client_id,machine_id,trace_id,build,\
     evidence_start_ms,evidence_end_ms,detail,recovered_at_ms,recovery_outcome";

/// A row as it is stored, with its detail as text.
#[derive(Debug, PartialEq, sqlx::FromRow)]
pub(super) struct Row {
    id: String,
    occurred_at_ms: i64,
    received_at_ms: i64,
    updated_at_ms: i64,
    source: String,
    classification: String,
    severity: String,
    state: String,
    summary: String,
    fingerprint: String,
    session_id: Option<String>,
    client_id: Option<String>,
    machine_id: Option<String>,
    trace_id: Option<String>,
    build: Option<String>,
    evidence_start_ms: i64,
    evidence_end_ms: i64,
    detail: String,
    recovered_at_ms: Option<i64>,
    recovery_outcome: Option<String>,
}

fn rows(db: &Connection, rest: &str, values: impl rusqlite::Params) -> Result<Vec<Row>> {
    let mut query = db.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM core_signal_incidents {rest}"
    ))?;
    let rows = query.query_map(values, |row| {
        Ok(Row {
            id: row.get(0)?,
            occurred_at_ms: row.get(1)?,
            received_at_ms: row.get(2)?,
            updated_at_ms: row.get(3)?,
            source: row.get(4)?,
            classification: row.get(5)?,
            severity: row.get(6)?,
            state: row.get(7)?,
            summary: row.get(8)?,
            fingerprint: row.get(9)?,
            session_id: row.get(10)?,
            client_id: row.get(11)?,
            machine_id: row.get(12)?,
            trace_id: row.get(13)?,
            build: row.get(14)?,
            evidence_start_ms: row.get(15)?,
            evidence_end_ms: row.get(16)?,
            detail: row.get(17)?,
            recovered_at_ms: row.get(18)?,
            recovery_outcome: row.get(19)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Insert a row. One with the same ID gets the later end and the new detail.
fn put(tx: &CoreTx<'_, SignalTables>, row: &Row) -> Result<()> {
    tx.prepare_cached(&format!(
        "INSERT INTO core_signal_incidents({COLUMNS})
         VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
         ON CONFLICT(id) DO UPDATE SET updated_at_ms=excluded.updated_at_ms,
            evidence_end_ms=max(evidence_end_ms,excluded.evidence_end_ms),
            detail=excluded.detail"
    ))?
    .execute(params![
        row.id,
        row.occurred_at_ms,
        row.received_at_ms,
        row.updated_at_ms,
        row.source,
        row.classification,
        row.severity,
        row.state,
        row.summary,
        row.fingerprint,
        row.session_id,
        row.client_id,
        row.machine_id,
        row.trace_id,
        row.build,
        row.evidence_start_ms,
        row.evidence_end_ms,
        row.detail,
        row.recovered_at_ms,
        row.recovery_outcome
    ])?;
    Ok(())
}

impl Domain for SignalTables {
    const WHAT: &'static str = "incidents";
    const NOTE: &'static str = "signal_ledger:in_use";
    const FORMAT: u32 = ledger_format::INCIDENTS;
    type Rows = Vec<Row>;

    async fn read(store: &Store) -> Result<Vec<Row>> {
        let StorageBackend::Sqlite(db) = &store.backend else {
            bail!("the ledger takes incidents only from SQLite");
        };
        let query = format!("SELECT {COLUMNS} FROM runtime_incidents ORDER BY id");
        Ok(sql::query_as(&query).fetch_all(&db.pool).await?)
    }

    fn copy(tx: &CoreTx<'_, Self>, read: Vec<Row>) -> Result<usize> {
        for row in &read {
            put(tx, row)?;
        }
        ensure!(
            read == rows(tx, "ORDER BY id", [])?,
            "the ledger has other incidents"
        );
        Ok(read.len())
    }
}

impl TryFrom<Row> for RuntimeIncident {
    type Error = anyhow::Error;

    fn try_from(row: Row) -> Result<Self> {
        Ok(Self {
            id: row.id,
            occurred_at_ms: row.occurred_at_ms,
            updated_at_ms: row.updated_at_ms,
            source: row.source,
            classification: row.classification,
            severity: row.severity,
            state: row.state,
            summary: row.summary,
            fingerprint: row.fingerprint,
            session_id: row.session_id,
            client_id: row.client_id,
            machine_id: row.machine_id,
            trace_id: row.trace_id,
            build: row.build,
            evidence_start_ms: row.evidence_start_ms,
            evidence_end_ms: row.evidence_end_ms,
            detail: serde_json::from_str(&row.detail).context("incident detail")?,
            recovered_at_ms: row.recovered_at_ms,
            recovery_outcome: row.recovery_outcome,
        })
    }
}

async fn read<T: Send + 'static>(
    ledger: &Ledger,
    read: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
) -> Result<T> {
    let ledger = ledger.clone();
    spawn_blocking(move || ledger.read(read)).await?
}

fn incidents(rows: Vec<Row>) -> Result<Vec<RuntimeIncident>> {
    rows.into_iter().map(TryInto::try_into).collect()
}

/// `machine` is what the session says, for an incident that names none.
pub(super) async fn upsert(
    ledger: &Ledger,
    incident: &RuntimeIncidentWrite,
    machine: Option<String>,
) -> Result<()> {
    let clean = |text: &str| strip_nul_str(text).into_owned();
    let now = chrono::Utc::now().timestamp_millis();
    let mut update = incident.detail.clone();
    strip_nul(&mut update);
    let mut row = Row {
        id: clean(&incident.id),
        occurred_at_ms: incident.occurred_at_ms,
        received_at_ms: now,
        updated_at_ms: now,
        source: clean(&incident.source),
        classification: clean(&incident.classification),
        severity: clean(&incident.severity),
        state: clean(&incident.state),
        summary: clean(&incident.summary),
        fingerprint: clean(&incident.fingerprint),
        session_id: incident.session_id.clone(),
        client_id: incident.client_id.clone(),
        machine_id: incident.machine_id.clone().or(machine),
        trace_id: incident.trace_id.clone(),
        build: incident.build.clone(),
        evidence_start_ms: incident.evidence_start_ms,
        evidence_end_ms: incident.evidence_end_ms,
        detail: String::new(),
        recovered_at_ms: None,
        recovery_outcome: None,
    };
    ledger
        .core::<SignalTables, _>(WriteClass::Control, move |tx| {
            let stored: Option<String> = tx
                .query_row(
                    "SELECT detail FROM core_signal_incidents WHERE id=?",
                    [&row.id],
                    |row| row.get(0),
                )
                .optional()?;
            let stored = stored.map(|text| serde_json::from_str(&text)).transpose()?;
            row.detail = merge_jsonb_values(stored, update).to_string();
            put(tx, &row)
        })
        .await
}

pub(super) async fn recover(
    ledger: &Ledger,
    session: &str,
    at_ms: i64,
    outcome: &str,
) -> Result<u64> {
    let (session, outcome) = (session.to_owned(), outcome.to_owned());
    let now = chrono::Utc::now().timestamp_millis();
    ledger
        .core::<SignalTables, _>(WriteClass::Control, move |tx| {
            let recovered = tx.execute(
                "UPDATE core_signal_incidents SET state='recovered',recovered_at_ms=?,
                    recovery_outcome=?,updated_at_ms=?
                 WHERE session_id=? AND source='controller' AND state='active'",
                params![at_ms, outcome, now, session],
            )?;
            Ok(u64::try_from(recovered)?)
        })
        .await
}

pub(super) async fn newest(ledger: &Ledger, limit: i64) -> Result<Vec<RuntimeIncident>> {
    let rows = read(ledger, move |db| {
        rows(db, "ORDER BY occurred_at_ms DESC LIMIT ?", [limit])
    });
    incidents(rows.await?)
}

pub(super) async fn between(
    ledger: &Ledger,
    since_ms: i64,
    until_ms: i64,
) -> Result<Vec<RuntimeIncident>> {
    let rows = read(ledger, move |db| {
        let range = [since_ms, until_ms];
        rows(db, "WHERE occurred_at_ms BETWEEN ? AND ?", range)
    });
    incidents(rows.await?)
}

pub(super) async fn one(ledger: &Ledger, id: &str) -> Result<Option<RuntimeIncident>> {
    let id = id.to_owned();
    let rows = read(ledger, move |db| rows(db, "WHERE id=?", [id])).await?;
    Ok(incidents(rows)?.pop())
}

pub(super) async fn received(
    ledger: &Ledger,
    since: i64,
    through: i64,
    after: (i64, &str),
    limit: i64,
) -> Result<Vec<ReceivedIncident>> {
    let (at, id) = (after.0, after.1.to_owned());
    let rows = read(ledger, move |db| {
        rows(
            db,
            "WHERE received_at_ms BETWEEN ? AND ? AND (received_at_ms,id)>(?,?)
             ORDER BY received_at_ms,id LIMIT ?",
            params![since, through, at, id, limit],
        )
    });
    let rows = rows.await?;
    Ok(rows
        .into_iter()
        .map(|row| ReceivedIncident {
            id: row.id,
            received_ms: row.received_at_ms,
            occurred_ms: row.occurred_at_ms,
            classification: row.classification,
            session_id: row.session_id,
            machine_id: row.machine_id,
        })
        .collect())
}

impl Store {
    /// Find out where the incidents are, and move them if this release and
    /// this host allow it. Call it once at a start, also without a Home.
    ///
    /// # Errors
    /// When either place cannot be read, or the move fails. A failed move
    /// leaves them where they were.
    pub async fn connect_incidents(&self, home: Option<&Ledger>) -> Result<()> {
        self.connect_incidents_as(home, self.switch::<SignalTables>())
            .await
    }

    /// The start of a later release, which puts the format in use.
    ///
    /// # Errors
    /// Like a start of this one.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn connect_incidents_for_test(&self, home: &Ledger, floor: &Path) -> Result<()> {
        let switch = Some((floor, &[ledger_format::INCIDENTS] as &[u32]));
        self.connect_incidents_as(Some(home), switch).await
    }

    async fn connect_incidents_as(&self, home: Option<&Ledger>, switch: Switch<'_>) -> Result<()> {
        let home = home.map(|ledger| (ledger, ledger.clone()));
        self.connect_domain::<SignalTables, _>(&self.incidents, home, switch)
            .await
    }
}
