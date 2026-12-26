//! Notification intents, deliveries, subscriptions and acknowledgements
//! (docs/task-notifications.md).

pub mod acknowledgements;
pub mod ledger;
pub mod outbox;
use outbox::{Outbox, access};

pub use super::push_subscriptions::StoredSubscription;
use super::{PostgresStorage, SqliteStorage, StorageBackend, Store};
use crate::store::observed_sql as sql;
use crate::task_notifications::{Category, Occurrence};
use anyhow::{Context as _, Result};

macro_rules! dispatch {
    ($store:expr, $method:ident($($arg:expr),* $(,)?)) => {
        match &$store.backend {
            StorageBackend::Postgres(db) => db.$method($($arg),*).await,
            StorageBackend::Sqlite(db) => db.$method($($arg),*).await,
        }
    };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intent {
    pub dedupe_key: String,
    pub owner_user_id: String,
    pub session_id: String,
    pub category: Category,
    pub destination: String,
    pub marker: String,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivery {
    pub intent: Intent,
    pub endpoint_sha256: String,
    pub attempts: i64,
}

type IntentRow = (String, String, String, String, String, String, i64);

fn intent(row: IntentRow) -> Option<Intent> {
    let (dedupe_key, owner_user_id, session_id, category, destination, marker, expires_at_ms) = row;
    Some(Intent {
        dedupe_key,
        owner_user_id,
        session_id,
        category: Category::parse(&category)?,
        destination,
        marker,
        expires_at_ms,
    })
}

pub(super) const INSERT_INTENT: &str = "INSERT INTO notification_intents(dedupe_key, owner_user_id, session_id, \
     category, destination, marker, due_at_ms, expires_at_ms, created_at_ms) \
     SELECT $1, s.owner_user_id, s.id, $2, $3, $4, $5, $6, $7 FROM sessions s \
     WHERE s.id = $8 AND s.owner_user_id IS NOT NULL AND s.system = FALSE \
     ON CONFLICT(dedupe_key) DO NOTHING";

impl Store {
    /// Record an occurrence once. A system or unowned session writes nothing.
    pub async fn record_occurrence(&self, occurrence: &Occurrence, now_ms: i64) -> Result<()> {
        let _ = self.record_occurrence_inserted(occurrence, now_ms).await?;
        Ok(())
    }

    /// Record an occurrence idempotently and return `true` iff a new intent
    /// row was inserted (`false` when already recorded or session ineligible).
    pub async fn record_occurrence_inserted(
        &self,
        occurrence: &Occurrence,
        now_ms: i64,
    ) -> Result<bool> {
        let place = self.stay::<Outbox>().await?;
        if let Some(home) = place.home() {
            return access::record(self, home, occurrence, now_ms).await;
        }
        dispatch!(self, record_occurrence_inserted(occurrence, now_ms))
    }

    pub async fn due_intents(&self, now_ms: i64, limit: i64) -> Result<Vec<Intent>> {
        let place = self.stay::<Outbox>().await?;
        if let Some(home) = place.home() {
            return access::due(home, now_ms, limit).await;
        }
        dispatch!(self, due_intents(now_ms, limit))
    }

    pub async fn finish_intent(&self, dedupe_key: &str, state: &str) -> Result<()> {
        let place = self.stay::<Outbox>().await?;
        if let Some(home) = place.home() {
            return access::finish(home, dedupe_key, state).await;
        }
        dispatch!(self, finish_intent(dedupe_key, state))
    }

    /// Freeze an intent's audience, even an empty one, in one transaction.
    pub async fn freeze_audience(
        &self,
        dedupe_key: &str,
        endpoints: &[String],
        now_ms: i64,
    ) -> Result<()> {
        let place = self.stay::<Outbox>().await?;
        if let Some(home) = place.home() {
            anyhow::ensure!(endpoints.is_empty(), "the delivery actor owns the audience");
            return access::taken(home, dedupe_key, now_ms).await;
        }
        dispatch!(self, freeze_audience(dedupe_key, endpoints, now_ms))
    }

    pub async fn due_deliveries(&self, now_ms: i64, limit: i64) -> Result<Vec<Delivery>> {
        let _here = self.change_in_main::<Outbox>().await?;
        dispatch!(self, due_deliveries(now_ms, limit))
    }

    pub async fn finish_delivery(
        &self,
        dedupe_key: &str,
        endpoint_sha256: &str,
        state: &str,
    ) -> Result<()> {
        let _here = self.change_in_main::<Outbox>().await?;
        dispatch!(self, finish_delivery(dedupe_key, endpoint_sha256, state))
    }

    pub async fn retry_delivery(
        &self,
        dedupe_key: &str,
        endpoint_sha256: &str,
        attempts: i64,
        next_attempt_at_ms: i64,
    ) -> Result<()> {
        let _here = self.change_in_main::<Outbox>().await?;
        dispatch!(
            self,
            retry_delivery(dedupe_key, endpoint_sha256, attempts, next_attempt_at_ms)
        )
    }

    /// When the oldest occurrence that still waits was due, and with
    /// `deliveries` also the oldest delivery that is kept here.
    pub async fn oldest_due_notification(&self, deliveries: bool) -> Result<Option<i64>> {
        let place = self.stay::<Outbox>().await?;
        if let Some(home) = place.home() {
            anyhow::ensure!(!deliveries, "the delivery actor owns deliveries");
            return access::oldest(home).await;
        }
        dispatch!(self, oldest_due_notification(deliveries))
    }

    pub async fn prune_notifications(&self, created_before_ms: i64) -> Result<()> {
        if self.stay::<Outbox>().await?.home().is_some() {
            // Keep dedupe evidence until the shared purge knows the delivery outcome.
            return Ok(());
        }
        dispatch!(self, prune_notifications(created_before_ms))
    }

    pub async fn acknowledge_task(
        &self,
        owner: &str,
        session_id: &str,
        task_key: &str,
        marker: &str,
        now_ms: i64,
    ) -> Result<()> {
        let place = self
            .stay::<acknowledgements::AcknowledgementTables>()
            .await?;
        if place.home().is_some() {
            let command = acknowledgements::Command::Acknowledge {
                session: session_id.into(),
                task_key: task_key.into(),
                marker: marker.into(),
                at_ms: now_ms,
            };
            return self.acknowledgements.command(owner, command).await;
        }
        dispatch!(
            self,
            acknowledge_task(owner, session_id, task_key, marker, now_ms)
        )
    }

    pub async fn task_acknowledged(
        &self,
        owner: &str,
        session_id: &str,
        task_key: &str,
        marker: &str,
    ) -> Result<bool> {
        let place = self
            .stay::<acknowledgements::AcknowledgementTables>()
            .await?;
        if let Some(home) = place.home() {
            let key = [owner, session_id, task_key, marker];
            return acknowledgements::acknowledged(home, key).await;
        }
        dispatch!(self, task_acknowledged(owner, session_id, task_key, marker))
    }

    /// The account's acknowledgements in a session as `(task_key, marker)`.
    pub async fn task_acknowledgements(
        &self,
        owner: &str,
        session_id: &str,
    ) -> Result<Vec<(String, String)>> {
        let place = self
            .stay::<acknowledgements::AcknowledgementTables>()
            .await?;
        if let Some(home) = place.home() {
            return acknowledgements::of_session(home, owner, session_id).await;
        }
        dispatch!(self, task_acknowledgements(owner, session_id))
    }
}

macro_rules! implementation {
    ($backend:ty) => {
        impl $backend {
            async fn record_occurrence_inserted(
                &self,
                occurrence: &Occurrence,
                now_ms: i64,
            ) -> Result<bool> {
                let category = occurrence.category;
                let res = sql::query(INSERT_INTENT)
                    .bind(&occurrence.dedupe_key)
                    .bind(category.code())
                    .bind(&occurrence.destination)
                    .bind(&occurrence.marker)
                    .bind(now_ms.saturating_add(category.delay_ms()))
                    .bind(now_ms.saturating_add(category.ttl_ms()))
                    .bind(now_ms)
                    .bind(&occurrence.session_id)
                    .execute(&self.pool)
                    .await
                    .context("INSERT notification intent")?;
                Ok(res.rows_affected() > 0)
            }

            async fn due_intents(&self, now_ms: i64, limit: i64) -> Result<Vec<Intent>> {
                let rows: Vec<IntentRow> = sql::query_as(
                    "SELECT dedupe_key, owner_user_id, session_id, category, destination, marker, \
                     expires_at_ms FROM notification_intents \
                     WHERE state = 'pending' AND expanded_at_ms IS NULL AND due_at_ms <= $1 \
                     ORDER BY due_at_ms LIMIT $2",
                )
                .bind(now_ms)
                .bind(limit)
                .fetch_all(&self.pool)
                .await
                .context("SELECT due notification intents")?;
                Ok(rows.into_iter().filter_map(intent).collect())
            }

            async fn finish_intent(&self, dedupe_key: &str, state: &str) -> Result<()> {
                sql::query("UPDATE notification_intents SET state = $1 WHERE dedupe_key = $2")
                    .bind(state)
                    .bind(dedupe_key)
                    .execute(&self.pool)
                    .await
                    .context("UPDATE notification intent state")?;
                Ok(())
            }

            async fn freeze_audience(
                &self,
                dedupe_key: &str,
                endpoints: &[String],
                now_ms: i64,
            ) -> Result<()> {
                let mut tx = sql::begin(&self.pool).await.context("begin audience freeze")?;
                for endpoint in endpoints {
                    sql::query(
                        "INSERT INTO notification_deliveries(dedupe_key, endpoint_sha256, next_attempt_at_ms) \
                         VALUES ($1, $2, $3) ON CONFLICT(dedupe_key, endpoint_sha256) DO NOTHING",
                    )
                    .bind(dedupe_key)
                    .bind(endpoint)
                    .bind(now_ms)
                    .execute(&mut *tx)
                    .await
                    .context("INSERT notification delivery")?;
                }
                sql::query("UPDATE notification_intents SET expanded_at_ms = $1 WHERE dedupe_key = $2")
                    .bind(now_ms)
                    .bind(dedupe_key)
                    .execute(&mut *tx)
                    .await
                    .context("UPDATE notification intent expansion")?;
                sql::commit(tx).await.context("commit audience freeze")
            }

            async fn due_deliveries(&self, now_ms: i64, limit: i64) -> Result<Vec<Delivery>> {
                let rows: Vec<(String, String, String, String, String, String, i64, String, i64)> =
                    sql::query_as(
                        "SELECT i.dedupe_key, i.owner_user_id, i.session_id, i.category, i.destination, \
                         i.marker, i.expires_at_ms, d.endpoint_sha256, d.attempts \
                         FROM notification_deliveries d \
                         JOIN notification_intents i ON i.dedupe_key = d.dedupe_key \
                         WHERE d.state = 'pending' AND d.next_attempt_at_ms <= $1 \
                         ORDER BY d.next_attempt_at_ms LIMIT $2",
                    )
                    .bind(now_ms)
                    .bind(limit)
                    .fetch_all(&self.pool)
                    .await
                    .context("SELECT due notification deliveries")?;
                Ok(rows
                    .into_iter()
                    .filter_map(|(key, owner, session, category, destination, marker, expires, endpoint, attempts)| {
                        Some(Delivery {
                            intent: intent((key, owner, session, category, destination, marker, expires))?,
                            endpoint_sha256: endpoint,
                            attempts,
                        })
                    })
                    .collect())
            }

            async fn finish_delivery(
                &self,
                dedupe_key: &str,
                endpoint_sha256: &str,
                state: &str,
            ) -> Result<()> {
                sql::query(
                    "UPDATE notification_deliveries SET state = $1 \
                     WHERE dedupe_key = $2 AND endpoint_sha256 = $3",
                )
                .bind(state)
                .bind(dedupe_key)
                .bind(endpoint_sha256)
                .execute(&self.pool)
                .await
                .context("UPDATE notification delivery state")?;
                Ok(())
            }

            async fn retry_delivery(
                &self,
                dedupe_key: &str,
                endpoint_sha256: &str,
                attempts: i64,
                next_attempt_at_ms: i64,
            ) -> Result<()> {
                sql::query(
                    "UPDATE notification_deliveries SET attempts = $1, next_attempt_at_ms = $2 \
                     WHERE dedupe_key = $3 AND endpoint_sha256 = $4",
                )
                .bind(attempts)
                .bind(next_attempt_at_ms)
                .bind(dedupe_key)
                .bind(endpoint_sha256)
                .execute(&self.pool)
                .await
                .context("UPDATE notification delivery retry")?;
                Ok(())
            }

            async fn oldest_due_notification(&self, deliveries: bool) -> Result<Option<i64>> {
                sql::query_scalar(
                    "SELECT MIN(at) FROM (SELECT due_at_ms AS at FROM notification_intents \
                     WHERE state = 'pending' AND expanded_at_ms IS NULL \
                     UNION ALL SELECT next_attempt_at_ms FROM notification_deliveries \
                     WHERE state = 'pending' AND $1) AS waiting",
                )
                .bind(deliveries)
                .fetch_one(&self.pool)
                .await
                .context("SELECT oldest waiting notification")
            }

            async fn prune_notifications(&self, created_before_ms: i64) -> Result<()> {
                sql::query("DELETE FROM notification_intents WHERE created_at_ms < $1 AND (expanded_at_ms IS NULL OR expanded_at_ms <> -1)")
                    .bind(created_before_ms)
                    .execute(&self.pool)
                    .await
                    .context("DELETE old notification intents")?;
                Ok(())
            }

            async fn acknowledge_task(
                &self,
                owner: &str,
                session_id: &str,
                task_key: &str,
                marker: &str,
                now_ms: i64,
            ) -> Result<()> {
                sql::query(
                    "INSERT INTO task_acknowledgements(owner_user_id, session_id, task_key, marker, \
                     acknowledged_at_ms) VALUES ($1, $2, $3, $4, $5) \
                     ON CONFLICT(owner_user_id, session_id, task_key, marker) DO NOTHING",
                )
                .bind(owner)
                .bind(session_id)
                .bind(task_key)
                .bind(marker)
                .bind(now_ms)
                .execute(&self.pool)
                .await
                .context("INSERT task acknowledgement")?;
                Ok(())
            }

            async fn task_acknowledged(
                &self,
                owner: &str,
                session_id: &str,
                task_key: &str,
                marker: &str,
            ) -> Result<bool> {
                sql::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM task_acknowledgements WHERE owner_user_id = $1 \
                     AND session_id = $2 AND task_key = $3 AND marker = $4)",
                )
                .bind(owner)
                .bind(session_id)
                .bind(task_key)
                .bind(marker)
                .fetch_one(&self.pool)
                .await
                .context("SELECT task acknowledgement")
            }

            async fn task_acknowledgements(
                &self,
                owner: &str,
                session_id: &str,
            ) -> Result<Vec<(String, String)>> {
                sql::query_as(
                    "SELECT task_key, marker FROM task_acknowledgements \
                     WHERE owner_user_id = $1 AND session_id = $2",
                )
                .bind(owner)
                .bind(session_id)
                .fetch_all(&self.pool)
                .await
                .context("SELECT task acknowledgements")
            }
        }
    };
}

implementation!(PostgresStorage);
implementation!(SqliteStorage);
