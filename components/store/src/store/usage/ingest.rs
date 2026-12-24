//! Transactional Provider usage batch ingestion with optional durable Machine
//! connection-epoch verification.

use crate::store::observed_sql as sql;
use anyhow::{Context, Result};

use super::super::{PostgresStorage, Store, valid_machine_id};
use super::event::validate_provider_usage_event;
use super::postgres::insert_provider_usage_event;

impl Store {
    /// Newest usage event format this build reads.
    pub const USAGE_SCHEMA_VERSION: u16 = 4;

    /// Why `event` can never be stored. An event of a newer format is not
    /// judged: a newer Controller may read it.
    #[must_use]
    pub fn invalid_provider_usage_event(
        producer_id: &str,
        event: &crate::machine_protocol::ProviderUsageEvent,
    ) -> Option<String> {
        if event.schema_version > Self::USAGE_SCHEMA_VERSION {
            return None;
        }
        validate_provider_usage_event(producer_id, event)
            .err()
            .map(|error| format!("{error:#}"))
    }

    pub async fn ingest_provider_usage(
        &self,
        machine_id: &str,
        producer_id: &str,
        events: &[crate::machine_protocol::ProviderUsageEvent],
    ) -> Result<u64> {
        match &self.backend {
            super::super::StorageBackend::Postgres(storage) => {
                storage
                    .ingest_provider_usage(machine_id, None, producer_id, events)
                    .await
            }
            super::super::StorageBackend::Sqlite(storage) => {
                storage
                    .ingest_provider_usage(machine_id, None, producer_id, events)
                    .await
            }
        }?
        .context("provider usage ingestion unexpectedly skipped")
    }

    /// Ingest a Provider usage batch only if `(machine_id, connection_epoch)`
    /// is still current and unrevoked inside the same database transaction.
    /// Returns `Ok(None)` without committing when the epoch is stale/revoked.
    pub async fn ingest_provider_usage_for_epoch(
        &self,
        machine_id: &str,
        connection_epoch: &str,
        producer_id: &str,
        events: &[crate::machine_protocol::ProviderUsageEvent],
    ) -> Result<Option<u64>> {
        match &self.backend {
            super::super::StorageBackend::Postgres(storage) => {
                storage
                    .ingest_provider_usage(machine_id, Some(connection_epoch), producer_id, events)
                    .await
            }
            super::super::StorageBackend::Sqlite(storage) => {
                storage
                    .ingest_provider_usage(machine_id, Some(connection_epoch), producer_id, events)
                    .await
            }
        }
    }
}

impl PostgresStorage {
    pub async fn ingest_provider_usage(
        &self,
        machine_id: &str,
        connection_epoch: Option<&str>,
        producer_id: &str,
        events: &[crate::machine_protocol::ProviderUsageEvent],
    ) -> Result<Option<u64>> {
        if !valid_machine_id(machine_id)
            || producer_id.is_empty()
            || producer_id.len() > 128
            || events.is_empty()
            || events.len() > 200
        {
            anyhow::bail!("invalid provider usage batch");
        }
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("begin provider usage batch")?;
        if let Some(epoch) = connection_epoch {
            // Lock the active Machine row FOR SHARE until transaction commit so
            // concurrent revocation or reconnect cannot supersede this epoch
            // before usage rows and the producer watermark commit.
            let current = sql::query_scalar::<_, i32>(
                "SELECT 1 FROM machines WHERE id = $1 AND connection_epoch = $2 AND revoked_at IS NULL FOR SHARE",
            )
            .bind(machine_id)
            .bind(epoch)
            .fetch_optional(&mut *transaction)
            .await
            .context("check provider usage epoch")?
            .is_some();
            if !current {
                return Ok(None);
            }
        }
        for event in events {
            validate_provider_usage_event(producer_id, event)?;
            insert_provider_usage_event(&mut transaction, machine_id, producer_id, event).await?;
        }
        let last = events.iter().map(|event| event.sequence).max().unwrap_or(0);
        let newest = events
            .iter()
            .max_by_key(|event| event.occurred_at_ms)
            .context("empty provider usage batch")?;
        sql::query(
            "INSERT INTO provider_usage_producers (machine_id, producer_id, provider,              account_fingerprint, agent, last_sequence, last_occurred_at) VALUES              ($1, $2, $3, $4, $5, $6, to_timestamp($7::double precision / 1000))              ON CONFLICT (machine_id, producer_id)              DO UPDATE SET provider = EXCLUDED.provider,              account_fingerprint = EXCLUDED.account_fingerprint, agent = EXCLUDED.agent,              last_sequence = GREATEST(provider_usage_producers.last_sequence,              EXCLUDED.last_sequence), last_occurred_at = GREATEST(              provider_usage_producers.last_occurred_at, EXCLUDED.last_occurred_at),              last_received_at = now()",
        )
        .bind(machine_id)
        .bind(producer_id)
        .bind(&newest.provider)
        .bind(&newest.account_fingerprint)
        .bind(&newest.agent)
        .bind(i64::try_from(last).context("usage watermark overflow")?)
        .bind(newest.occurred_at_ms)
        .execute(&mut *transaction)
        .await
        .context("upsert provider usage producer")?;
        sql::commit(transaction)
            .await
            .context("commit provider usage batch")?;
        Ok(Some(last))
    }
}
