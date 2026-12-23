//! What Evals groups by: a session, its agents and their Machine.
use anyhow::Result;
use serde_json::Value;

use super::eval_sources::{millis, read_source};
use super::{Store, observed_sql as sql};

#[derive(sqlx::FromRow)]
pub struct SessionDimensions {
    pub id: String,
    pub created_ms: i64,
    pub owner_user_id: Option<String>,
    pub machine_id: String,
    pub workspace_id: Option<String>,
    pub system: bool,
    pub inventory: Value,
    pub config_options: Option<Value>,
    pub last_usage: Option<Value>,
}

#[derive(sqlx::FromRow)]
pub struct AgentDimensions {
    pub agent_no: i32,
    pub provider: String,
    pub provider_account_id: String,
    pub provider_version: String,
    pub provider_generation_digest: String,
    pub config_preferences: Value,
    pub execution_binding: Option<Value>,
    pub active: bool,
}

impl Store {
    pub async fn session_dimensions(&self, session_id: &str) -> Result<Option<SessionDimensions>> {
        Ok(read_source!(self, |pool, postgres| {
            let created = millis("s.created_at", postgres);
            let query = format!(
                "SELECT s.id, {created} AS created_ms, s.owner_user_id, s.machine_id, s.workspace_id,
                        s.config_options, s.last_usage, m.inventory, s.system
                 FROM sessions s JOIN machines m ON m.id = s.machine_id WHERE s.id = $1",
            );
            sql::query_as(&query)
                .bind(session_id)
                .fetch_optional(pool)
                .await
        })?)
    }

    /// The active agent, the one that is named, or all of them.
    pub async fn agent_dimensions(
        &self,
        session_id: &str,
        agent_no: Option<i32>,
        all: bool,
    ) -> Result<Vec<AgentDimensions>> {
        Ok(read_source!(self, |pool, _postgres| {
            sql::query_as(
                "SELECT a.agent_no, a.provider, a.provider_account_id, a.provider_version,
                        a.provider_generation_digest, a.config_preferences, a.execution_binding,
                        a.state = 'active' AS active
                 FROM session_agents a WHERE a.session_id = $1
                   AND (CAST($2 AS BOOLEAN) OR (CAST($3 AS INTEGER) IS NULL AND a.state = 'active') OR a.agent_no = $3)",
            )
            .bind(session_id)
            .bind(all)
            .bind(agent_no)
            .fetch_all(pool)
            .await
        })?)
    }

    /// Whether another session created this one.
    pub async fn session_has_creator(&self, session_id: &str) -> Result<bool> {
        Ok(read_source!(self, |pool, _postgres| {
            sql::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM settings WHERE key = 'session_created_by:' || $1)",
            )
            .bind(session_id)
            .fetch_one(pool)
            .await
        })?)
    }

    /// The last reported inventory, or null for an unknown Machine.
    pub async fn machine_inventory(&self, machine_id: &str) -> Result<Value> {
        Ok(read_source!(self, |pool, _postgres| {
            sql::query_scalar::<_, Value>("SELECT inventory FROM machines WHERE id = $1")
                .bind(machine_id)
                .fetch_optional(pool)
                .await
        })?
        .unwrap_or(Value::Null))
    }
}
