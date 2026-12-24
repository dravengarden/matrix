//! Incidents in the Home ledger. Core writes them itself: an incident is a
//! record, and no actor decides anything about it.
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{OptionalExtension as _, params};

use super::{ReceivedIncident, merge_jsonb_values, with_rows};
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger},
    ledger_format,
    store::{
        DomainPlace, RuntimeIncident, RuntimeIncidentWrite, StorageBackend, Store,
        ledger_place::{Condition, Domain, Home, Place, Return},
        observed_sql as sql, strip_nul, strip_nul_str,
    },
};

pub(in crate::store) struct SignalTables;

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
#[derive(Clone, Debug, PartialEq, sqlx::FromRow)]
pub(in crate::store) struct Row {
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

fn sqlite(store: &Store) -> Result<&sqlx::SqlitePool> {
    match &store.backend {
        StorageBackend::Sqlite(db) => Ok(&db.pool),
        StorageBackend::Postgres(_) => bail!("the ledger takes incidents only from SQLite"),
    }
}

fn main_rows() -> String {
    format!("SELECT {COLUMNS} FROM runtime_incidents ORDER BY id")
}

impl Domain for SignalTables {
    const FORMAT: u32 = ledger_format::INCIDENTS;
    type Rows = Vec<Row>;

    fn place(store: &Store) -> &Place<Self> {
        &store.incidents.place
    }

    async fn read_main(store: &Store) -> Result<Vec<Row>> {
        Ok(sql::query_as(&main_rows())
            .fetch_all(sqlite(store)?)
            .await?)
    }

    async fn condition(store: &Store) -> Result<Condition> {
        Ok(Box::new(with_rows::all_applied(store).await?))
    }

    fn read(db: &Connection) -> Result<Vec<Row>> {
        rows(db, "ORDER BY id", [])
    }

    fn write(tx: &CoreTx<'_, Self>, rows: &Vec<Row>, at_ms: i64) -> Result<()> {
        for row in rows {
            put(tx, row)?;
        }
        tx.execute(
            "INSERT INTO core_signal_moved VALUES(1,?,?)",
            params![rows.len(), at_ms],
        )?;
        Ok(())
    }
}

impl Return for SignalTables {
    async fn write_main(store: &Store, rows: Vec<Row>) -> Result<()> {
        let insert = format!(
            "INSERT INTO runtime_incidents ({COLUMNS})
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20)"
        );
        let mut tx = sql::immediate(sqlite(store)?, "runtime_incidents::return").await?;
        // The rows from before the move are older states of these.
        sql::query("DELETE FROM runtime_incidents")
            .execute(&mut *tx)
            .await?;
        for row in &rows {
            sql::query(&insert)
                .bind(&row.id)
                .bind(row.occurred_at_ms)
                .bind(row.received_at_ms)
                .bind(row.updated_at_ms)
                .bind(&row.source)
                .bind(&row.classification)
                .bind(&row.severity)
                .bind(&row.state)
                .bind(&row.summary)
                .bind(&row.fingerprint)
                .bind(&row.session_id)
                .bind(&row.client_id)
                .bind(&row.machine_id)
                .bind(&row.trace_id)
                .bind(&row.build)
                .bind(row.evidence_start_ms)
                .bind(row.evidence_end_ms)
                .bind(&row.detail)
                .bind(row.recovered_at_ms)
                .bind(&row.recovery_outcome)
                .execute(&mut *tx)
                .await?;
        }
        let stored: Vec<Row> = sql::query_as(&main_rows()).fetch_all(&mut *tx).await?;
        ensure!(stored == rows, "the returned incidents differ");
        sql::commit(tx).await?;
        Ok(())
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        tx.execute_batch("DELETE FROM core_signal_incidents; DELETE FROM core_signal_moved;")?;
        Ok(())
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

fn incidents(rows: Vec<Row>) -> Result<Vec<RuntimeIncident>> {
    rows.into_iter().map(TryInto::try_into).collect()
}

/// `machine` is what the session says, for an incident that names none.
pub(super) async fn upsert(
    home: &Arc<Home>,
    incident: &RuntimeIncidentWrite,
    machine: Option<String>,
) -> Result<()> {
    let incident = incident.clone();
    home.write::<SignalTables, _>(move |tx| upsert_in(tx, &incident, machine))
        .await
}

pub(super) fn upsert_in(
    tx: &CoreTx<'_, SignalTables>,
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
}

pub(super) async fn recover(
    home: &Arc<Home>,
    session: &str,
    seq: i64,
    at_ms: i64,
    outcome: &str,
) -> Result<u64> {
    let (session, outcome) = (session.to_owned(), outcome.to_owned());
    home.write::<SignalTables, _>(move |tx| recover_in(tx, &session, seq, at_ms, &outcome))
        .await
}

pub(super) fn recover_in(
    tx: &CoreTx<'_, SignalTables>,
    session: &str,
    seq: i64,
    at_ms: i64,
    outcome: &str,
) -> Result<u64> {
    let now = chrono::Utc::now().timestamp_millis();
    let recovered = tx.execute(
        "UPDATE core_signal_incidents SET state='recovered',recovered_at_ms=?,
                    recovery_outcome=?,updated_at_ms=?
                 WHERE session_id=? AND source='controller' AND state='active'
                     AND coalesce(json_extract(detail,'$.lifecycle_seq'),-1)<?",
        params![at_ms, outcome, now, session, seq],
    )?;
    Ok(u64::try_from(recovered)?)
}

pub(super) async fn newest(home: &Arc<Home>, limit: i64) -> Result<Vec<RuntimeIncident>> {
    let rows = home.read::<SignalTables, _>(move |db| {
        rows(db, "ORDER BY occurred_at_ms DESC LIMIT ?", [limit])
    });
    incidents(rows.await?)
}

pub(super) async fn between(
    home: &Arc<Home>,
    since_ms: i64,
    until_ms: i64,
) -> Result<Vec<RuntimeIncident>> {
    let rows = home.read::<SignalTables, _>(move |db| {
        let range = [since_ms, until_ms];
        rows(db, "WHERE occurred_at_ms BETWEEN ? AND ?", range)
    });
    incidents(rows.await?)
}

pub(super) async fn one(home: &Arc<Home>, id: &str) -> Result<Option<RuntimeIncident>> {
    let id = id.to_owned();
    let rows = home
        .read::<SignalTables, _>(move |db| rows(db, "WHERE id=?", [id]))
        .await?;
    Ok(incidents(rows)?.pop())
}

pub(super) async fn received(
    home: &Arc<Home>,
    since: i64,
    through: i64,
    after: (i64, &str),
    limit: i64,
) -> Result<Vec<ReceivedIncident>> {
    let (at, id) = (after.0, after.1.to_owned());
    let rows = home.read::<SignalTables, _>(move |db| {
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
    /// Find out where the incidents are, before anything writes one. `home` is
    /// the state directory of the configured Home.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn locate_incidents(&self, home: Option<PathBuf>) -> Result<()> {
        self.locate_domain::<SignalTables>(home).await
    }

    /// Give incidents that are in the ledger the open Home.
    ///
    /// # Errors
    /// When they are lost.
    pub async fn connect_incidents(&self, ledger: &Ledger) -> Result<()> {
        self.connect_domain::<SignalTables>(ledger).await
    }

    pub async fn incidents_place(&self) -> DomainPlace {
        self.place_of::<SignalTables>().await
    }

    /// Move the incidents into the ledger.
    ///
    /// # Errors
    /// `rollback_release_unverified` until this release and this host allow
    /// it, and while a row of a moved session is not applied. A failure leaves them in
    /// the main Store.
    pub async fn move_incidents(&self, home: &Path, ledger: &Ledger, floor: &Path) -> Result<()> {
        self.move_incidents_as(home, ledger, floor, ledger_format::WRITES)
            .await
    }

    async fn move_incidents_as(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<()> {
        self.move_domain::<SignalTables>(home, ledger, floor, writes)
            .await
    }

    /// Move the incidents back into the main Store, with all changes since.
    ///
    /// # Errors
    /// A failure leaves them where the next start finds them.
    pub async fn return_incidents(&self, ledger: &Ledger) -> Result<()> {
        self.return_domain::<SignalTables>(ledger).await
    }

    /// The move of a later release, which writes the format.
    ///
    /// # Errors
    /// Like `move_incidents`.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn move_incidents_for_test(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<()> {
        self.move_incidents_as(home, ledger, floor, &[ledger_format::INCIDENTS])
            .await
    }
}
