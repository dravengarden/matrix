//! Transactional Provider usage batch ingestion with optional durable Machine
//! connection-epoch verification.

use crate::store::observed_sql as sql;
use anyhow::{Context, Result};

use super::super::{Store, valid_machine_id};
use super::event::validate_provider_usage_event;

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
        self.sqlite()
            .ingest_provider_usage(machine_id, None, producer_id, events)
            .await?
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
        self.sqlite()
            .ingest_provider_usage(machine_id, Some(connection_epoch), producer_id, events)
            .await
    }
}
