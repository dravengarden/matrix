//! Owner-only per-session opt-in storage for `session-supervisor`, persisted
//! inside `user_preferences` (`scope = "session_supervisor"`) so no Hub state
//! or schema migration is touched.
use super::super::{StorageBackend, Store};
use super::{Preferences, defaults};
use crate::store::observed_sql as sql;
use anyhow::Result;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

pub const SESSION_SUPERVISOR_SCOPE: &str = "session_supervisor";
const MAX_OPTED_IN_SESSIONS: usize = 512;

pub fn default_values() -> Value {
    json!({"sessions": {}})
}

pub fn schema_entry() -> Value {
    json!({
        "storage": "database",
        "ownership": "current_user",
        "write": "person_only",
        "fields": {
            "sessions": {
                "type": "session_bool_map",
                "default": {},
                "meaning": "Per-session opt-in map (<session_id> -> true). Off by default; forked sessions never inherit."
            }
        },
        "semantics": "Owner-only per-session opt-in for optional observation-only session supervision. Agents cannot edit this scope."
    })
}

pub fn valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

pub fn valid_field(key: &str, value: &Value) -> bool {
    key == "sessions"
        && value.as_object().is_some_and(|map| {
            map.len() <= MAX_OPTED_IN_SESSIONS
                && map
                    .iter()
                    .all(|(id, flag)| valid_session_id(id) && flag.is_boolean())
        })
}

pub fn opted_in_sessions_from_value(values: &Value) -> BTreeSet<String> {
    values
        .get("sessions")
        .and_then(Value::as_object)
        .map_or_default(|map| {
            map.iter()
                .filter(|(id, flag)| valid_session_id(id) && flag.as_bool() == Some(true))
                .map(|(id, _)| id.clone())
                .collect()
        })
}

impl Store {
    /// Whether `owner` has opted `session_id` into optional supervision.
    pub async fn session_supervisor_opt_in(&self, owner: &str, session_id: &str) -> Result<bool> {
        let Some(prefs) = self.preferences(owner, SESSION_SUPERVISOR_SCOPE).await? else {
            return Ok(false);
        };
        Ok(opted_in_sessions_from_value(&prefs.values).contains(session_id))
    }

    /// All owners and their opted-in session IDs, read-only from `user_preferences`.
    pub async fn all_session_supervisor_opt_ins(&self) -> Result<Vec<(String, BTreeSet<String>)>> {
        macro_rules! read_all {
            ($db:expr) => {
                sql::query_as::<_, (String, String)>(
                    "SELECT owner_user_id, value FROM user_preferences WHERE scope = $1",
                )
                .bind(SESSION_SUPERVISOR_SCOPE)
                .fetch_all(&$db.pool)
                .await?
            };
        }
        let rows = match &self.backend {
            StorageBackend::Postgres(db) => read_all!(db),
            StorageBackend::Sqlite(db) => read_all!(db),
        };
        let mut out = Vec::new();
        for (owner, raw) in rows {
            if let Ok(prefs) = serde_json::from_str::<Preferences>(&raw) {
                let sessions = opted_in_sessions_from_value(&prefs.values);
                if !sessions.is_empty() {
                    out.push((owner, sessions));
                }
            }
        }
        Ok(out)
    }

    /// Persist `enabled` for one owned `session_id` atomically without touching Hub.
    pub async fn set_session_supervisor_opt_in(
        &self,
        owner: &str,
        session_id: &str,
        enabled: bool,
    ) -> Result<bool> {
        anyhow::ensure!(valid_session_id(session_id), "invalid_session_id");
        macro_rules! write_opt_in {
            ($db:expr, $begin:literal) => {{
                let mut tx =
                    sql::labeled_begin(&$db.pool, $begin, "preferences::session_supervisor")
                        .await?;
                sql::query(
                    "INSERT INTO user_preference_owners (owner_user_id, revision) VALUES ($1, 1) \
                     ON CONFLICT (owner_user_id) DO UPDATE SET revision = user_preference_owners.revision + 1",
                )
                .bind(owner)
                .execute(&mut *tx)
                .await?;
                let existing: Option<String> = sql::query_scalar(
                    "SELECT value FROM user_preferences WHERE owner_user_id = $1 AND scope = $2",
                )
                .bind(owner)
                .bind(SESSION_SUPERVISOR_SCOPE)
                .fetch_optional(&mut *tx)
                .await?;
                let mut prefs: Preferences = existing
                    .map(|raw| serde_json::from_str(&raw))
                    .transpose()?
                    .unwrap_or_else(|| defaults(SESSION_SUPERVISOR_SCOPE).expect("default exists"));
                let mut sessions = Map::new();
                for id in opted_in_sessions_from_value(&prefs.values) {
                    sessions.insert(id, Value::Bool(true));
                }
                if enabled {
                    anyhow::ensure!(
                        sessions.contains_key(session_id) || sessions.len() < MAX_OPTED_IN_SESSIONS,
                        "session_supervisor_opt_in_limit"
                    );
                    sessions.insert(session_id.to_owned(), Value::Bool(true));
                } else {
                    sessions.remove(session_id);
                }
                prefs.values = json!({"sessions": Value::Object(sessions)});
                prefs.revision = prefs.revision.saturating_add(1);
                let encoded = serde_json::to_string(&prefs)?;
                sql::query(
                    "INSERT INTO user_preferences (owner_user_id, scope, value) VALUES ($1, $2, $3) \
                     ON CONFLICT (owner_user_id, scope) DO UPDATE SET value = excluded.value",
                )
                .bind(owner)
                .bind(SESSION_SUPERVISOR_SCOPE)
                .bind(&encoded)
                .execute(&mut *tx)
                .await?;
                sql::commit(tx).await?;
                enabled
            }};
        }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => write_opt_in!(db, "BEGIN"),
            StorageBackend::Sqlite(db) => write_opt_in!(db, "BEGIN IMMEDIATE"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::preferences::person_only_scope;

    #[test]
    fn scope_is_person_only_and_validates_session_ids() {
        assert!(person_only_scope(SESSION_SUPERVISOR_SCOPE));
        assert!(valid_field(
            "sessions",
            &json!({"sess-1": true, "sess-2": false})
        ));
        assert!(!valid_field("sessions", &json!({"bad/id": true})));
        assert!(!valid_field("other", &json!({})));
    }
}
