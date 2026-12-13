//! Read-only probes: does this durable child-start operation already exist?
//!
//! A retry of an accepted operation replays its receipt (or conflicts); it
//! never admits a new child, so it must not be re-judged by policy that
//! changed after the original admission.
use super::{StorageBackend, Store, observed_sql as sql};
use anyhow::Result;

macro_rules! both {
    ($store:expr, $db:ident, $body:block) => {
        match &$store.backend {
            StorageBackend::Postgres($db) => $body,
            StorageBackend::Sqlite($db) => $body,
        }
    };
}

impl Store {
    pub async fn subagent_operation_exists(&self, parent: &str, operation: &str) -> Result<bool> {
        let found: Option<String> = both!(self, db, {
            sql::query_scalar(
                "SELECT subagent_id FROM subagent_sessions WHERE parent_session_id = $1 AND operation_id = $2",
            )
            .bind(parent)
            .bind(operation)
            .fetch_optional(&db.pool)
            .await?
        });
        Ok(found.is_some())
    }

    pub async fn swarm_member_operation_exists(
        &self,
        swarm: &str,
        operation: &str,
    ) -> Result<bool> {
        let found: Option<String> = both!(self, db, {
            sql::query_scalar(
                "SELECT member_id FROM swarm_members WHERE swarm_id = $1 AND operation_id = $2 LIMIT 1",
            )
            .bind(swarm)
            .bind(operation)
            .fetch_optional(&db.pool)
            .await?
        });
        Ok(found.is_some())
    }
}
