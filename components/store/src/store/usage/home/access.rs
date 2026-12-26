//! Existing summaries, diagnostics and Evals queries read the same columns
//! through connection-local views. Only the ledger writer changes Home.
use std::sync::Arc;

use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};

use super::*;
use crate::{
    machine_protocol::ProviderUsageEvent,
    store::{SqliteStorage, sqlite::now_ms},
};

#[derive(Default)]
pub(in crate::store) enum Access {
    #[default]
    Main,
    Closed,
    Home(SqlitePool, Arc<ledger_place::Home>),
}

fn projection(columns: &str) -> String {
    columns
        .split(',')
        .map(str::trim)
        .map(|name| format!("json_extract(body,'$.{name}') AS {name}"))
        .collect::<Vec<_>>()
        .join(",")
}

impl Access {
    pub(super) async fn open(
        home: &Path,
        ledger: Arc<ledger_place::Home>,
        generation: String,
    ) -> Result<Self> {
        ledger
            .read::<Usage, _>(|db| require_machines(db).map(drop))
            .await?;
        let views = Arc::new(format!(
            "CREATE TEMP VIEW {EVENTS} AS SELECT {} FROM core_usage_events;
             CREATE TEMP VIEW {PRODUCERS} AS SELECT {} FROM core_usage_producers;
             CREATE TEMP VIEW {EXECUTION} AS SELECT account,machine_id FROM core_usage_execution;",
            projection(PROVIDER_USAGE_COLUMNS),
            projection(PRODUCER_COLUMNS)
        ));
        let options = SqliteConnectOptions::new()
            .filename(home.join("home.sqlite3"))
            .read_only(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(2)
            .after_connect(move |db, _| {
                let views = Arc::clone(&views);
                let generation = generation.clone();
                Box::pin(async move {
                    let found: String =
                        sql::query_scalar("SELECT generation FROM core_usage_moved")
                            .fetch_one(&mut *db)
                            .await?;
                    if found != generation {
                        return Err(sqlx::Error::Protocol("wrong usage generation".into()));
                    }
                    for view in views.split_terminator(';') {
                        sql::query(view).execute(&mut *db).await?;
                    }
                    Ok(())
                })
            })
            .connect_with(options)
            .await?;
        Ok(Self::Home(pool, ledger))
    }
}

impl SqliteStorage {
    pub(in crate::store) fn usage_pool(&self) -> Result<SqlitePool> {
        match &*self.usage.read() {
            Access::Main => Ok(self.pool.clone()),
            Access::Closed => bail!("usage unavailable"),
            Access::Home(pool, _) => Ok(pool.clone()),
        }
    }

    pub(in crate::store) fn usage_writer(&self) -> Result<Option<Arc<ledger_place::Home>>> {
        match &*self.usage.read() {
            Access::Main => Ok(None),
            Access::Closed => bail!("usage unavailable"),
            Access::Home(_, ledger) => Ok(Some(ledger.clone())),
        }
    }
}

fn machine_exists(db: &Connection, machine: &str) -> Result<()> {
    ensure!(
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM core_machines_rows WHERE id=?)",
            [machine],
            |row| row.get::<_, bool>(0)
        )?,
        "unknown Machine"
    );
    Ok(())
}

pub(in crate::store) async fn ingest(
    ledger: Arc<ledger_place::Home>,
    machine: &str,
    epoch: Option<&str>,
    producer: &str,
    events: &[ProviderUsageEvent],
) -> Result<Option<u64>> {
    let newest = events
        .iter()
        .max_by_key(|event| event.occurred_at_ms)
        .context("empty usage batch")?;
    let last = events
        .iter()
        .map(|event| event.sequence)
        .max()
        .context("empty usage batch")?;
    let sequence = i64::try_from(last)?;
    let occurred = newest.occurred_at_ms;
    let mut watermark = json!({"machine_id":machine,"producer_id":producer,"provider":newest.provider,
        "account_fingerprint":newest.account_fingerprint,"agent":newest.agent,
        "last_sequence":sequence,"last_occurred_at_ms":newest.occurred_at_ms});
    let (machine, epoch, producer) = (
        machine.to_owned(),
        epoch.map(str::to_owned),
        producer.to_owned(),
    );
    let bytes = serde_json::to_vec(events)?.len();
    let events = events.to_vec();
    ledger
        .write_with_admission::<Usage, _>(WriteClass::Stream { bytes }, move |db| {
            ensure!(ledger_place::has::<Usage>(db)?, "usage outside Home");
            require_machines(db)?;
            if let Some(epoch) = epoch {
                let current: bool = db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM core_machines_rows
                WHERE id=? AND connection_epoch=? AND revoked_at_ms IS NULL)",
                    params![machine, epoch],
                    |r| r.get(0),
                )?;
                if !current {
                    return Ok(None);
                }
            } else {
                machine_exists(db, &machine)?;
            }
            let now = now_ms();
            for event in events {
                super::super::event::validate_provider_usage_event(&producer, &event)?;
                let mut row = serde_json::to_value(&event)?;
                row["machine_id"] = json!(machine);
                row["received_at_ms"] = json!(now / 1000 * 1000);
                row["search_requests"] = json!(event.search_requests);
                row["fetch_requests"] = json!(event.fetch_requests);
                for value in row
                    .as_object_mut()
                    .context("invalid usage event")?
                    .values_mut()
                {
                    if let Some(flag) = value.as_bool() {
                        *value = json!(i64::from(flag));
                    }
                }
                insert_usage_event_row(db, &row)?;
            }
            let previous: Option<(i64,i64)> = db.query_row(
            "SELECT json_extract(body,'$.last_sequence'),json_extract(body,'$.last_occurred_at_ms')
             FROM core_usage_producers WHERE machine_id=? AND producer_id=?",
             params![machine,producer],|r| Ok((r.get(0)?,r.get(1)?))).optional()?;
            if let Some((seq, at)) = previous {
                watermark["last_sequence"] = json!(seq.max(sequence));
                watermark["last_occurred_at_ms"] = json!(at.max(occurred));
            }
            watermark["last_received_at_ms"] = json!(now);
            put_producer(db, &watermark)?;
            Ok(Some(last))
        })
        .await
}

pub(in crate::store) async fn set_execution(
    ledger: Arc<ledger_place::Home>,
    account: &str,
    machine: Option<&str>,
) -> Result<()> {
    let (account, machine) = (account.to_owned(), machine.map(str::to_owned));
    ledger
        .write::<Usage, _>(move |tx| {
            ensure!(ledger_place::has::<Usage>(tx)?, "usage outside Home");
            require_machines(tx)?;
            if let Some(machine) = machine {
                machine_exists(tx, &machine)?;
                tx.execute(
                    "INSERT INTO core_usage_execution VALUES (?,?)
                ON CONFLICT(account) DO UPDATE SET machine_id=excluded.machine_id",
                    params![account, machine],
                )?;
            } else {
                tx.execute(
                    "DELETE FROM core_usage_execution WHERE account=?",
                    [account],
                )?;
            }
            Ok(())
        })
        .await
}

pub(in crate::store) async fn purge(ledger: Arc<ledger_place::Home>, cutoff: i64) -> Result<u64> {
    ledger
        .write::<Usage, _>(move |tx| {
            ensure!(ledger_place::has::<Usage>(tx)?, "usage outside Home");
            Ok(u64::try_from(tx.execute(
                "DELETE FROM core_usage_events WHERE json_extract(body,'$.received_at_ms') < ?",
                [cutoff],
            )?)?)
        })
        .await
}
