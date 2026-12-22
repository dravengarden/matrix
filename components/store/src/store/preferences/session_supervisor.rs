//! Owner-only per-session opt-in storage for `session-supervisor`, persisted
//! inside `user_preferences` (`scope = "session_supervisor"`) so no Hub state
//! or schema migration is touched.
use super::super::{StorageBackend, Store};
use super::{Preferences, defaults};
use crate::store::observed_sql as sql;
use anyhow::Result;
use serde_json::{Map, Value, json};
use sqlx::{Postgres, Sqlite, Transaction};
use std::collections::{BTreeSet, HashSet};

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

fn encode_sessions_map(opted: &BTreeSet<String>) -> Value {
    let mut sessions = Map::new();
    for id in opted {
        sessions.insert(id.clone(), Value::Bool(true));
    }
    json!({"sessions": Value::Object(sessions)})
}

macro_rules! remove_opt_in_in_tx {
    ($tx:expr, $session_id:expr) => {{
        let owner: Option<String> =
            sql::query_scalar("SELECT COALESCE(owner_user_id, '') FROM sessions WHERE id = $1")
                .bind($session_id)
                .fetch_optional(&mut **$tx)
                .await?;
        let Some(owner) = owner.filter(|id| !id.is_empty()) else {
            return Ok(());
        };
        let existing: Option<String> = sql::query_scalar(
            "SELECT value FROM user_preferences WHERE owner_user_id = $1 AND scope = $2",
        )
        .bind(&owner)
        .bind(SESSION_SUPERVISOR_SCOPE)
        .fetch_optional(&mut **$tx)
        .await?;
        let Some(raw) = existing else {
            return Ok(());
        };
        let Ok(mut prefs) = serde_json::from_str::<Preferences>(&raw) else {
            return Ok(());
        };
        let mut opted = opted_in_sessions_from_value(&prefs.values);
        if !opted.remove($session_id) {
            return Ok(());
        }
        sql::query(
            "INSERT INTO user_preference_owners (owner_user_id, revision) VALUES ($1, 1) \
             ON CONFLICT (owner_user_id) DO UPDATE SET revision = user_preference_owners.revision + 1",
        )
        .bind(&owner)
        .execute(&mut **$tx)
        .await?;
        prefs.values = encode_sessions_map(&opted);
        prefs.revision = prefs.revision.saturating_add(1);
        let encoded = serde_json::to_string(&prefs)?;
        sql::query(
            "UPDATE user_preferences SET value = $3 WHERE owner_user_id = $1 AND scope = $2",
        )
        .bind(&owner)
        .bind(SESSION_SUPERVISOR_SCOPE)
        .bind(&encoded)
        .execute(&mut **$tx)
        .await?;
        Ok(())
    }};
}

/// Remove `session_id` from its owner's `session_supervisor` preferences inside
/// an existing SQLite session-deletion transaction.
pub(in crate::store) async fn remove_session_opt_in_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    session_id: &str,
) -> Result<()> {
    remove_opt_in_in_tx!(tx, session_id)
}

/// Remove `session_id` from its owner's `session_supervisor` preferences inside
/// an existing PostgreSQL session-deletion transaction.
pub(in crate::store) async fn remove_session_opt_in_pg(
    tx: &mut Transaction<'_, Postgres>,
    session_id: &str,
) -> Result<()> {
    remove_opt_in_in_tx!(tx, session_id)
}

impl Store {
    /// Whether `owner` has opted `session_id` into optional supervision, plus
    /// the preference scope revision that produced that answer.
    pub async fn session_supervisor_opt_in_with_revision(
        &self,
        owner: &str,
        session_id: &str,
    ) -> Result<(bool, i64)> {
        let Some(prefs) = self.preferences(owner, SESSION_SUPERVISOR_SCOPE).await? else {
            return Ok((false, 0));
        };
        Ok((
            opted_in_sessions_from_value(&prefs.values).contains(session_id),
            prefs.revision,
        ))
    }

    /// Whether `owner` has opted `session_id` into optional supervision.
    pub async fn session_supervisor_opt_in(&self, owner: &str, session_id: &str) -> Result<bool> {
        Ok(self
            .session_supervisor_opt_in_with_revision(owner, session_id)
            .await?
            .0)
    }

    /// All owners, their preference revision, and their opted-in session IDs
    /// (including rows whose set is now empty so newer opt-outs propagate).
    pub async fn all_session_supervisor_opt_ins_with_revisions(
        &self,
    ) -> Result<Vec<(String, i64, BTreeSet<String>)>> {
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
                out.push((owner, prefs.revision, sessions));
            }
        }
        Ok(out)
    }

    /// All owners and their non-empty opted-in session IDs, read-only.
    pub async fn all_session_supervisor_opt_ins(&self) -> Result<Vec<(String, BTreeSet<String>)>> {
        Ok(self
            .all_session_supervisor_opt_ins_with_revisions()
            .await?
            .into_iter()
            .filter(|(_, _, sessions)| !sessions.is_empty())
            .map(|(owner, _, sessions)| (owner, sessions))
            .collect())
    }

    /// Persist `enabled` for one owned `session_id` atomically and return
    /// `(enabled, new_revision)`.
    pub async fn set_session_supervisor_opt_in_with_revision(
        &self,
        owner: &str,
        session_id: &str,
        enabled: bool,
    ) -> Result<(bool, i64)> {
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
                let mut opted = opted_in_sessions_from_value(&prefs.values);
                if enabled {
                    anyhow::ensure!(
                        opted.contains(session_id) || opted.len() < MAX_OPTED_IN_SESSIONS,
                        "session_supervisor_opt_in_limit"
                    );
                    opted.insert(session_id.to_owned());
                } else {
                    opted.remove(session_id);
                }
                prefs.values = encode_sessions_map(&opted);
                prefs.revision = prefs.revision.saturating_add(1);
                let revision = prefs.revision;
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
                (enabled, revision)
            }};
        }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => write_opt_in!(db, "BEGIN"),
            StorageBackend::Sqlite(db) => write_opt_in!(db, "BEGIN IMMEDIATE"),
        })
    }

    /// Persist `enabled` for one owned `session_id` atomically without touching Hub.
    pub async fn set_session_supervisor_opt_in(
        &self,
        owner: &str,
        session_id: &str,
        enabled: bool,
    ) -> Result<bool> {
        Ok(self
            .set_session_supervisor_opt_in_with_revision(owner, session_id, enabled)
            .await?
            .0)
    }

    /// Remove opt-in entries referencing missing, deleted, or differently owned
    /// sessions. Idempotent; returns the number of orphaned entries pruned.
    pub async fn prune_orphaned_session_supervisor_opt_ins(&self) -> Result<usize> {
        macro_rules! prune_orphans {
            ($db:expr, $begin:literal, $live_query:literal) => {{
                let mut tx = sql::labeled_begin(
                    &$db.pool,
                    $begin,
                    "preferences::session_supervisor_prune",
                )
                .await?;
                let rows: Vec<(String, String)> = sql::query_as(
                    "SELECT owner_user_id, value FROM user_preferences WHERE scope = $1",
                )
                .bind(SESSION_SUPERVISOR_SCOPE)
                .fetch_all(&mut *tx)
                .await?;
                let mut total_removed = 0usize;
                for (owner, raw) in rows {
                    let Ok(mut prefs) = serde_json::from_str::<Preferences>(&raw) else {
                        continue;
                    };
                    let existing = opted_in_sessions_from_value(&prefs.values);
                    if existing.is_empty() {
                        continue;
                    }
                    let live_ids: Vec<String> = sql::query_scalar($live_query)
                        .bind(&owner)
                        .fetch_all(&mut *tx)
                        .await?;
                    let live: HashSet<String> = live_ids.into_iter().collect();
                    let kept: BTreeSet<String> = existing
                        .iter()
                        .filter(|id| live.contains(id.as_str()))
                        .cloned()
                        .collect();
                    let removed = existing.len().saturating_sub(kept.len());
                    if removed == 0 {
                        continue;
                    }
                    sql::query(
                        "INSERT INTO user_preference_owners (owner_user_id, revision) VALUES ($1, 1) \
                         ON CONFLICT (owner_user_id) DO UPDATE SET revision = user_preference_owners.revision + 1",
                    )
                    .bind(&owner)
                    .execute(&mut *tx)
                    .await?;
                    prefs.values = encode_sessions_map(&kept);
                    prefs.revision = prefs.revision.saturating_add(1);
                    let encoded = serde_json::to_string(&prefs)?;
                    sql::query(
                        "UPDATE user_preferences SET value = $3 WHERE owner_user_id = $1 AND scope = $2",
                    )
                    .bind(&owner)
                    .bind(SESSION_SUPERVISOR_SCOPE)
                    .bind(&encoded)
                    .execute(&mut *tx)
                    .await?;
                    total_removed += removed;
                }
                sql::commit(tx).await?;
                total_removed
            }};
        }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => prune_orphans!(
                db,
                "BEGIN",
                "SELECT id FROM sessions WHERE owner_user_id = $1 AND deleted_at IS NULL"
            ),
            StorageBackend::Sqlite(db) => prune_orphans!(
                db,
                "BEGIN IMMEDIATE",
                "SELECT id FROM sessions WHERE owner_user_id = $1 AND deleted_at_ms IS NULL"
            ),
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
