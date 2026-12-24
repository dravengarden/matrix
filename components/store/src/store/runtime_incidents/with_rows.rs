//! Incidents of the rows of moved sessions.
//!
//! A start applies the last rows of such a session to the main Store before the
//! Home is open. So with the incidents in the ledger too, an incident is stored
//! in the commit of its row, and nothing has to add it later.

use anyhow::{Context as _, Result, ensure};
use rusqlite::Connection;

use super::ledger::{self, SignalTables};
use crate::actor_ledger::{CoreTables, CoreTx};
use crate::store::ledger_place::{LedgerUnavailable, has};
use crate::store::{RuntimeIncidentWrite, StorageBackend, Store, observed_sql as sql};

/// How long the rows of all moved sessions wait for names of Machines.
const NAMING: std::time::Duration = std::time::Duration::from_secs(1);

/// What a row says about the incidents of its session.
#[derive(Debug, Clone, PartialEq)]
pub enum IncidentChange {
    Opened(Box<RuntimeIncidentWrite>),
    /// The active ones from before this row are over.
    Recovered {
        at_ms: i64,
        outcome: &'static str,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct RowIncident {
    pub session_id: String,
    /// Of the row.
    pub seq: u64,
    pub change: IncidentChange,
}

impl RowIncident {
    fn write(&self, tx: &CoreTx<'_, SignalTables>) -> Result<()> {
        match &self.change {
            // Its Machine was looked up before the commit.
            IncidentChange::Opened(incident) => ledger::upsert_in(tx, incident, None),
            IncidentChange::Recovered { at_ms, outcome } => {
                let seq = i64::try_from(self.seq)?;
                let ended = ledger::recover_in(tx, &self.session_id, seq, *at_ms, outcome)?;
                if ended > 0 {
                    let session_id = &self.session_id;
                    tracing::info!(session_id, outcome, "runtime incident recovered");
                }
                Ok(())
            }
        }
    }
}

/// Store the incidents of rows that this transaction adds, oldest first. Without
/// effect while the main Store has the incidents. Returns how many were given
/// up: one that cannot be stored does not cost its row.
///
/// # Errors
/// When the transaction itself cannot go on.
pub(crate) fn store<D: CoreTables>(
    tx: &CoreTx<'_, D>,
    incidents: &[&RowIncident],
) -> Result<usize> {
    let tx = &tx.of::<SignalTables>();
    if incidents.is_empty() || !has::<SignalTables>(tx)? {
        return Ok(0);
    }
    let mut lost = 0;
    for incident in incidents {
        tx.execute_batch("SAVEPOINT incident")?;
        let written = incident.write(tx);
        if let Err(error) = written {
            tx.execute_batch("ROLLBACK TO incident")
                .context("undo an incident")?;
            lost += 1;
            let session_id = incident.session_id.as_str();
            let error = format!("{error:#}");
            tracing::error!(%error, session_id, seq = incident.seq, "an incident was given up");
        }
        tx.execute_batch("RELEASE incident")?;
    }
    Ok(lost)
}

/// Checks in the commit of the move that every row in the ledger has its effects
/// in the main Store. The incident of another one would be in neither place.
pub(super) async fn all_applied(
    store: &Store,
) -> Result<impl FnOnce(&Connection) -> Result<()> + Send + use<>> {
    let StorageBackend::Sqlite(db) = &store.backend else {
        anyhow::bail!("the ledger takes incidents only from SQLite");
    };
    let applied: Vec<(String, Option<i64>, bool)> =
        sql::query_as("SELECT id, next_seq, deleted_at_ms IS NOT NULL FROM sessions")
            .fetch_all(&db.pool)
            .await
            .context("read the positions of the sessions")?;
    let applied: std::collections::HashMap<_, _> = applied
        .into_iter()
        .map(|(id, next, deleted)| (id, (next, deleted)))
        .collect();
    Ok(move |ledger: &Connection| {
        let kept: bool = ledger.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema
                 WHERE type='table' AND name='core_transcript_sessions')",
            [],
            |row| row.get(0),
        )?;
        if !kept {
            return Ok(());
        }
        let mut query = ledger.prepare(
            "SELECT session_id,next_seq FROM core_transcript_sessions
             WHERE importing=0 AND deleted_at_ms IS NULL ORDER BY session_id",
        )?;
        let kept = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let mut behind = Vec::new();
        for one in kept {
            let (id, next): (String, i64) = one?;
            // Nothing is applied for a deleted one any more.
            if !matches!(applied.get(&id), Some((_, true)))
                && applied.get(&id) != Some(&(Some(next), false))
            {
                behind.push(id);
            }
        }
        ensure!(
            behind.is_empty(),
            "the last events of {} sessions are not applied yet, try again: {}",
            behind.len(),
            behind[..behind.len().min(5)].join(", ")
        );
        Ok(())
    })
}

impl Store {
    /// Name the Machine of each new incident, as the main Store does itself.
    /// The rows wait for this, so a slow main Store costs the names.
    pub async fn name_machines(&self, incidents: &mut [RowIncident]) {
        let named = tokio::time::timeout(NAMING, self.name_all(incidents)).await;
        if named.is_err() {
            tracing::warn!("the main Store did not name the Machines of incidents in time");
        }
    }

    async fn name_all(&self, incidents: &mut [RowIncident]) {
        for incident in incidents {
            let IncidentChange::Opened(write) = &mut incident.change else {
                continue;
            };
            if write.machine_id.is_some() {
                continue;
            }
            match self.machine_of_session(&incident.session_id).await {
                Ok(machine) => write.machine_id = machine,
                Err(error) => {
                    let (error, session_id) = (format!("{error:#}"), incident.session_id.as_str());
                    tracing::warn!(%error, session_id, "an incident does not name its Machine");
                }
            }
        }
    }

    /// Whether the rows of moved sessions bring their incidents with them. A
    /// move waits until every row before it is applied, so this answers for the
    /// rows that are not.
    ///
    /// # Errors
    /// While the ledger cannot be read, which would tell.
    pub async fn rows_bring_incidents(&self) -> Result<bool> {
        match self.stay::<SignalTables>().await {
            Ok(place) => Ok(place.home().is_some()),
            Err(error) if error.is::<LedgerUnavailable>() => Err(error),
            // They are lost, and so will this one be, which is counted.
            Err(_) => Ok(false),
        }
    }

    /// Count incidents that a commit gave up.
    pub fn count_lost_incidents(&self, count: usize) {
        self.incidents.count_lost(count);
    }
}

#[cfg(test)]
#[path = "with_rows_tests.rs"]
mod tests;
