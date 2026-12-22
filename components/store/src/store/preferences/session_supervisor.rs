//! Owner-only per-session opt-in storage for `session-supervisor`, persisted
//! inside `user_preferences` (`scope = "session_supervisor"`) so no Hub state
//! or schema migration is touched.
use super::super::{StorageBackend, Store};
use super::{
    Preferences, defaults,
    rows::{Command, Reply},
    source::{MARK, Part, Source, main, unmoved},
};
use crate::store::observed_sql as sql;
use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::{Postgres, Sqlite, Transaction};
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

fn encode_sessions_map(opted: &BTreeSet<String>) -> Value {
    let mut sessions = Map::new();
    for id in opted {
        sessions.insert(id.clone(), Value::Bool(true));
    }
    json!({"sessions": Value::Object(sessions)})
}

/// One change of an owner's choices. It has no receipt: repeating it gives the
/// same choices.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "opt_in", rename_all = "snake_case", deny_unknown_fields)]
pub enum OptIn {
    Set {
        session: String,
        enabled: bool,
    },
    /// These sessions no longer exist for this owner.
    Forget {
        sessions: BTreeSet<String>,
    },
}

/// The document after `edit`, or `None` if there is nothing to store.
///
/// # Errors
/// When the stored document cannot be read, or has no room for the choice.
pub fn edited(stored: Option<&str>, edit: &OptIn) -> Result<Option<Preferences>> {
    let (mut prefs, opted) = match edit {
        OptIn::Set { session, enabled } => {
            anyhow::ensure!(valid_session_id(session), "invalid_session_id");
            let prefs: Preferences = match stored {
                Some(raw) => serde_json::from_str(raw)?,
                None => defaults(SESSION_SUPERVISOR_SCOPE).context("missing defaults")?,
            };
            let mut opted = opted_in_sessions_from_value(&prefs.values);
            if *enabled {
                anyhow::ensure!(
                    opted.contains(session) || opted.len() < MAX_OPTED_IN_SESSIONS,
                    "session_supervisor_opt_in_limit"
                );
                opted.insert(session.clone());
            } else {
                opted.remove(session);
            }
            (prefs, opted)
        }
        OptIn::Forget { sessions } => {
            let Some(prefs) = stored.and_then(decoded) else {
                return Ok(None);
            };
            let opted = opted_in_sessions_from_value(&prefs.values);
            let kept: BTreeSet<_> = opted.difference(sessions).cloned().collect();
            if kept.len() == opted.len() {
                return Ok(None);
            }
            (prefs, kept)
        }
    };
    prefs.values = encode_sessions_map(&opted);
    prefs.revision = prefs.revision.saturating_add(1);
    Ok(Some(prefs))
}

/// Cleaning up passes over a damaged document and leaves it as it is.
fn decoded(raw: &str) -> Option<Preferences> {
    serde_json::from_str(raw)
        .inspect_err(|error| tracing::warn!(%error, "unreadable session supervisor choices"))
        .ok()
}

macro_rules! stored_in_tx {
    ($tx:expr, $owner:expr) => {
        sql::query_scalar::<_, String>(
            "SELECT value FROM user_preferences WHERE owner_user_id = $1 AND scope = $2",
        )
        .bind($owner)
        .bind(SESSION_SUPERVISOR_SCOPE)
        .fetch_optional(&mut *$tx)
        .await?
    };
}

/// Edit the document in the main Store. The caller has checked the mark.
macro_rules! edit_in_tx {
    ($tx:expr, $owner:expr, $edit:expr) => {{
        sql::query(
            "INSERT INTO user_preference_owners (owner_user_id, revision) VALUES ($1, 1) \
             ON CONFLICT (owner_user_id) DO UPDATE SET revision = user_preference_owners.revision + 1",
        )
        .bind($owner)
        .execute(&mut *$tx)
        .await?;
        let next = edited(stored_in_tx!($tx, $owner).as_deref(), $edit)?;
        if let Some(next) = &next {
            sql::query(
                "INSERT INTO user_preferences (owner_user_id, scope, value) VALUES ($1, $2, $3) \
                 ON CONFLICT (owner_user_id, scope) DO UPDATE SET value = excluded.value",
            )
            .bind($owner)
            .bind(SESSION_SUPERVISOR_SCOPE)
            .bind(serde_json::to_string(next)?)
            .execute(&mut *$tx)
            .await?;
        }
        next
    }};
}

macro_rules! mark_in_tx {
    ($tx:expr) => {
        sql::query_scalar::<_, i64>(
            "SELECT revision FROM user_preference_owners WHERE owner_user_id = $1",
        )
        .bind(MARK)
        .fetch_optional(&mut *$tx)
        .await?
    };
}

macro_rules! remove_opt_in_in_tx {
    ($tx:expr, $session_id:expr) => {{
        let tx = &mut **$tx;
        if mark_in_tx!(tx).is_some() {
            // `forget_deleted_session` tells the owner's actor afterwards.
            return Ok(());
        }
        let owner: Option<String> =
            sql::query_scalar("SELECT COALESCE(owner_user_id, '') FROM sessions WHERE id = $1")
                .bind($session_id)
                .fetch_optional(&mut *tx)
                .await?;
        let Some(owner) = owner.filter(|id| !id.is_empty()) else {
            return Ok(());
        };
        let forget = OptIn::Forget {
            sessions: BTreeSet::from([$session_id.to_owned()]),
        };
        if edited(stored_in_tx!(tx, &owner).as_deref(), &forget)?.is_some() {
            edit_in_tx!(tx, &owner, &forget);
        }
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
        let rows = self
            .preference_documents(Some(SESSION_SUPERVISOR_SCOPE))
            .await?;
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
        let edit = OptIn::Set {
            session: session_id.to_owned(),
            enabled,
        };
        let stored = self.edit_opt_ins(owner, edit).await?;
        let stored = stored.context("an explicit choice is always stored")?;
        Ok((enabled, stored.revision))
    }

    /// A move waits for an edit of the main tables. In the ledger, the
    /// owner's actor edits what it has at its commit.
    async fn edit_opt_ins(&self, owner: &str, edit: OptIn) -> Result<Option<Preferences>> {
        let place = self.place().stay().await;
        let home = match &*place {
            Source::Main => {
                let begin = match &self.backend {
                    StorageBackend::Postgres(_) => "BEGIN",
                    StorageBackend::Sqlite(_) => "BEGIN IMMEDIATE",
                };
                return Ok(main!(self, db, {
                    let label = "preferences::session_supervisor";
                    let mut tx = sql::labeled_begin(&db.pool, begin, label).await?;
                    unmoved(mark_in_tx!(tx))?;
                    let next = edit_in_tx!(tx, owner, &edit);
                    sql::commit(tx).await?;
                    next
                }));
            }
            Source::Home(home) => home.clone(),
            Source::Lost(reason) => anyhow::bail!("preferences unavailable: {reason}"),
        };
        drop(place);
        // Gives a refusal its own words, and saves a turn without effect.
        let stored = home
            .document(owner, SESSION_SUPERVISOR_SCOPE, Part::Value)
            .await?
            .flatten();
        if edited(stored.as_deref(), &edit)?.is_none() {
            return Ok(None);
        }
        match home.command(owner, Command::OptIn(edit)).await? {
            Reply::Stored(stored) => Ok(Some(stored)),
            Reply::Unchanged => Ok(None),
            _ => anyhow::bail!("unexpected answer of the preference actor"),
        }
    }

    /// After the deletion of `session_id`, for preferences in the ledger. If
    /// it does not get there, the next start prunes the entry.
    pub(in crate::store) async fn forget_deleted_session(&self, session_id: &str) {
        if !matches!(self.place().current().await, Source::Home(_)) {
            return;
        }
        let forgotten = async {
            let owner: Option<String> = main!(
                self,
                db,
                sql::query_scalar("SELECT COALESCE(owner_user_id, '') FROM sessions WHERE id = $1")
                    .bind(session_id)
                    .fetch_optional(&db.pool)
                    .await?
            );
            if let Some(owner) = owner.filter(|id| !id.is_empty()) {
                let sessions = BTreeSet::from([session_id.to_owned()]);
                self.edit_opt_ins(&owner, OptIn::Forget { sessions })
                    .await?;
            }
            anyhow::Ok(())
        };
        if let Err(error) = forgotten.await {
            tracing::warn!(session = %session_id, %error, "a deleted session stays opted in until the next start");
        }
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
        let rows = self
            .preference_documents(Some(SESSION_SUPERVISOR_SCOPE))
            .await?;
        let mut pruned = 0;
        for (owner, raw) in rows {
            let Some(prefs) = decoded(&raw) else {
                continue;
            };
            let opted = opted_in_sessions_from_value(&prefs.values);
            if opted.is_empty() {
                continue;
            }
            let live: Vec<String> = match &self.backend {
                StorageBackend::Postgres(db) => {
                    sql::query_scalar(
                        "SELECT id FROM sessions WHERE owner_user_id = $1 AND deleted_at IS NULL",
                    )
                    .bind(&owner)
                    .fetch_all(&db.pool)
                    .await?
                }
                StorageBackend::Sqlite(db) => sql::query_scalar(
                    "SELECT id FROM sessions WHERE owner_user_id = $1 AND deleted_at_ms IS NULL",
                )
                .bind(&owner)
                .fetch_all(&db.pool)
                .await?,
            };
            // Name what goes, so a choice made meanwhile stays.
            let sessions = &opted - &live.into_iter().collect();
            let count = sessions.len();
            if count > 0
                && self
                    .edit_opt_ins(&owner, OptIn::Forget { sessions })
                    .await?
                    .is_some()
            {
                pruned += count;
            }
        }
        Ok(pruned)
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
