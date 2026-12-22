//! Typed user preferences. A scope revision and its replay receipt commit together.
use super::{StorageBackend, Store};
use crate::store::observed_sql as sql;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
#[cfg(any(test, feature = "test-support"))]
mod approval_fixture;
pub mod doc_translation;
pub mod portable;
pub mod session_supervisor;
pub mod skills;
mod superagent;
pub use doc_translation::{DOC_TRANSLATION_SCOPE, DocTranslationPreferences};
pub use session_supervisor::SESSION_SUPERVISOR_SCOPE;
pub use skills::SKILLS_SCOPE;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Preferences {
    pub scope: String,
    pub revision: i64,
    pub values: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreferenceChange {
    pub scope: String,
    pub expected_revision: i64,
    pub changes: Value,
}

#[derive(Debug, PartialEq)]
pub enum PreferenceResult {
    Applied(Preferences),
    Conflict(Preferences),
    Invalid(&'static str),
}

/// Days a trashed session or folder is kept before permanent deletion.
pub const TRASH_RETENTION_DEFAULT_DAYS: i64 = 30;
pub const TRASH_RETENTION_MAX_DAYS: i64 = 365;

pub const DELEGATION_SCOPE: &str = "delegation";
pub const PREFER_SOL_FOR_NEW_SESSIONS: &str = "prefer_sol_for_new_sessions";

/// The owner's Trash retention in days, or the default for a missing or
/// malformed value.
pub fn trash_retention_days(preferences: Option<&Preferences>) -> i64 {
    preferences
        .and_then(|prefs| prefs.values.get("retention_days"))
        .and_then(Value::as_i64)
        .filter(|days| (1..=TRASH_RETENTION_MAX_DAYS).contains(days))
        .unwrap_or(TRASH_RETENTION_DEFAULT_DAYS)
}

fn retired_delegation_values() -> Value {
    json!({PREFER_SOL_FOR_NEW_SESSIONS: false, "retired": true})
}

pub fn defaults(scope: &str) -> Option<Preferences> {
    let values = match scope {
        "about" => {
            json!({"usage_order":[],"machine_order":[],"usage_top_bar_hidden":[],"usage_windows":[]})
        }
        DELEGATION_SCOPE => retired_delegation_values(),
        SKILLS_SCOPE => json!({}),
        "trash" => json!({"retention_days": TRASH_RETENTION_DEFAULT_DAYS}),
        DOC_TRANSLATION_SCOPE => doc_translation::default_values(),
        SESSION_SUPERVISOR_SCOPE => session_supervisor::default_values(),
        crate::superagent::SCOPE => json!({"configuration":crate::superagent::Settings::default()}),
        crate::context_rollover::PREFERENCE_SCOPE => crate::context_rollover::default_preferences(),
        _ => return None,
    };
    Some(Preferences {
        scope: scope.into(),
        revision: 0,
        values,
    })
}

pub fn schema() -> Value {
    json!({"scopes":{"code":{"meaning":"Review directory defaults: the code context Review opens for a session","storage":"database via existing folder/mobile-review sync","ownership":"calling session or its owner's folder",
        "read":"cowboy.preferences.get('code')",
        "update":{"action":"preferences.update","arguments":{"scope":"code","folder_id":"optional owned folder ID; omit for this session","expected":"exact override object from get: {} or {directory: value}","change":"{inherit:true} or {directory:null|'project'|'workspace::<machine>::<workspace>'|'session::<id>'}"}},
        "receipts":"preferences domain; accepted means queued, not committed. The 4096 most recently used receipts expire on eviction or Controller restart. On unknown, read current state before retry; retain expected/input/operation.",
        "activation":"Next code-context entry or Open default directory; never moves Agent workspace or starts a worker."},
        "superagent":{"storage":"database","ownership":"current_user","default":{"configuration":crate::superagent::Settings::default()},
        "update":"preferences.update with expected_revision and changes:{configuration}; supplied sources/projects/sessions replace their field, omitted fields are retained; atomic validation and durable receipt",
        "discovery":"matrix_read({help:'superagent'})","semantics":"Explicit project coordinator bindings and session enrollment; immutable Markdown knowledge grants no external-action permission. Coordinators cannot edit settings."},
        "context_rollover":{"storage":"database","ownership":"current_user",
        "fields":{"enabled":{"type":"boolean","default":true},
                  "min_context_tokens":{"type":"integer","min":8_000,"max":2_000_000,"default":crate::context_rollover::DEFAULT_MIN_CONTEXT_TOKENS},
                  "idle_minutes":{"type":"provider_minutes_map","default":{},"values":"integer 1..10080, or null to never renew that Provider (host-policy-restricted Providers such as antigravity only accept null)","builtin":{"claude-code":60},"recommended":{"claude-code":60,"codex":240,"claude-deepseek":360,"codex-deepseek":360,"deepseek-harness":360}}},
        "semantics":"Default for renewing a session's agent context when its next message arrives after the Provider prompt cache expired: same session, worktree and settings; a fresh native context reads the earlier history on demand. Applies only when idle >= idle_minutes for the session's Provider and the context holds >= min_context_tokens. idle_minutes replaces the complete map; omitted Providers use the built-in preset (only claude-code renews by default; codex and DeepSeek Providers offer opt-in canary recommendations; antigravity is disabled by host policy). Per-session override: sessions.context_rollover_set."},
        "skills":{"storage":"database","ownership":"current_user","write":"person_only",
        "fields":{"review":{"type":"review_skill_config","default":"legacy_tools until present; null writes canonical skill defaults"},"delegation":{"type":"delegation_skill_config","default":"built-in workflow defaults; null removes override"}},
        "discovery":"cowboy.api.help('skills'); cowboy.skills.config(group); GET /api/cowboy-integration/skills for choices/defaults",
        "semantics":"Whole supplied groups replace atomically with a dataset-bound expected_revision; omitted groups stay unchanged. Owner UI only. Priorities never grant admission, and Agents cannot write this scope."},
        "delegation":{"storage":"database","ownership":"current_user","write":"retired",
        "fields":{"prefer_sol_for_new_sessions":{"type":"boolean","default":false},"retired":{"type":"boolean","default":true}},
        "semantics":"Retired read-only compatibility view. No new session opts in. Matching legacy owner operation receipts remain replayable; new writes are retired. Agents cannot write this scope (owner_only_preference)."},
        "trash":{"storage":"database","ownership":"current_user",
        "fields":{"retention_days":{"type":"integer","min":1,"max":365,"default":30}},
        "semantics":"Days a session or folder stays in Trash before the Controller deletes it permanently. Applies to items already in Trash: each deadline is trashed_at + retention_days. Move items with sessions.trash, bring them back with sessions.restore."},
        "doc_translation":doc_translation::schema_entry(),
        "session_supervisor":session_supervisor::schema_entry(),
        "about":{"storage":"database","ownership":"current_user",
        "fields":{"usage_order":{"type":"unique_id_array","default":[]},
                  "machine_order":{"type":"unique_id_array","default":[]},
                  "usage_windows":{"type":"unique_id_array","default":[],"meaning":"Per Identity, identity_id::meter::5h::W or identity_id::meter::W::5h. Use auto for default meter. W means weekly. Hide identity_id in usage_top_bar_hidden."},
                  "usage_top_bar_hidden":{"type":"unique_id_array","default":[],"meaning":"Usage choice IDs hidden from the Desktop top-bar usage strip; every other account is shown in usage_order"}},
        "unique_id_array":{"max_items":256,"id_pattern":"^[A-Za-z0-9_.:-]{1,128}$"},
        "semantics":"Order fields: listed IDs first; unlisted items retain default order. usage_top_bar_hidden: listed IDs are hidden; new accounts are shown. Empty arrays restore defaults. Omitted fields are unchanged. A stored value written before a field existed reads without it; treat it as the default."}}})
}

/// Scopes only the owner edits: agents cannot rebind them over MCP (the
/// document translation scope selects a Provider account and Machine).
pub fn person_only_scope(scope: &str) -> bool {
    matches!(
        scope,
        DELEGATION_SCOPE | SKILLS_SCOPE | DOC_TRANSLATION_SCOPE | SESSION_SUPERVISOR_SCOPE
    )
}

pub fn valid(change: &PreferenceChange) -> bool {
    if change.scope == SKILLS_SCOPE {
        return change.expected_revision >= 0 && skills::valid_patch(&change.changes);
    }
    if change.scope == crate::superagent::SCOPE {
        return change.expected_revision >= 0 && crate::superagent::patch_shape(&change.changes);
    }
    change.scope != DELEGATION_SCOPE
        && defaults(&change.scope).is_some()
        && change.expected_revision >= 0
        && change.changes.as_object().is_some_and(|fields| {
            !fields.is_empty()
                && fields.iter().all(|(key, value)| {
                    if change.scope == crate::context_rollover::PREFERENCE_SCOPE {
                        return crate::context_rollover::valid_preference(
                            key,
                            value,
                            super::provider_accounts::provider_id_valid,
                        );
                    }
                    if change.scope == "trash" {
                        return key == "retention_days"
                            && value.as_i64().is_some_and(|days| {
                                (1..=TRASH_RETENTION_MAX_DAYS).contains(&days)
                            });
                    }
                    if change.scope == DOC_TRANSLATION_SCOPE {
                        return doc_translation::valid_field(key, value);
                    }
                    if change.scope == SESSION_SUPERVISOR_SCOPE {
                        return session_supervisor::valid_field(key, value);
                    }
                    if key == "usage_windows" && !valid_windows(value) {
                        return false;
                    }
                    matches!(
                        key.as_str(),
                        "usage_order" | "machine_order" | "usage_top_bar_hidden" | "usage_windows"
                    ) && value.as_array().is_some_and(|ids| {
                        let mut unique = std::collections::HashSet::new();
                        ids.len() <= 256
                            && ids.iter().all(|id| {
                                id.as_str().is_some_and(|id| {
                                    !id.is_empty()
                                        && id.len() <= 128
                                        && id.bytes().all(|c| {
                                            c.is_ascii_alphanumeric() || b"-_.:".contains(&c)
                                        })
                                        && unique.insert(id)
                                })
                            })
                    })
                })
        })
}

fn valid_windows(value: &Value) -> bool {
    let mut seen = std::collections::HashSet::new();
    value.as_array().is_some_and(|rows| {
        rows.iter().all(|item| {
            let Some(item) = item.as_str() else {
                return false;
            };
            let mut fields = item.split("::");
            let (Some(identity), Some(meter), Some(first), Some(second), None) = (
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
            ) else {
                return false;
            };
            crate::model::short_id::is_prefixed_crockford(
                identity,
                "idn",
                crate::model::short_id::TIER_M,
            ) && seen.insert(identity)
                && !meter.is_empty()
                && !meter.contains(':')
                && matches!((first, second), ("5h", "W") | ("W", "5h"))
        })
    })
}

/// Domain separation prevents a Card assertion from being used for Git apply
/// (or login). The scope revision is part of the serialized change.
pub fn approval_digest(
    owner: &str,
    session: &str,
    operation: &str,
    change: &PreferenceChange,
) -> Result<String> {
    Ok(crate::digest::hex_sha256(&serde_json::to_vec(&(
        "preferences.update/v1",
        owner,
        session,
        operation,
        change,
    ))?))
}

/// Run after receipt lookup and revision CAS under the owner's write lock.
/// A proof can confirm a permitted widening, never supply missing authority.
fn check_authority(
    current: &Preferences,
    change: &PreferenceChange,
    agent_session: Option<&str>,
    commit: Option<super::portolan::BlueprintCommit<'_>>,
    card: bool,
    capture: bool,
) -> Result<bool, &'static str> {
    let scope = change.scope.as_str();
    let execution = matches!(
        scope,
        "context_rollover" | SKILLS_SCOPE | DOC_TRANSLATION_SCOPE
    );
    let privileged =
        (execution || scope == "trash") && !portable::narrowing(current, &change.changes);
    if privileged && (agent_session.is_some() || commit.is_none_or(|c| c.confirmation.is_none())) {
        return Err("step_up_required");
    }
    if agent_session.is_some() && person_only_scope(scope) {
        return Err("owner_only_preference");
    }
    if card {
        if !privileged {
            return Err("step_up_not_applicable");
        }
    } else if commit.is_some() {
        if !capture || !(execution || matches!(scope, "about" | "trash")) {
            return Err("blueprint_unavailable");
        }
        if execution && portable::blueprint_limits(current, &change.changes).is_none() {
            return Err("unresolved_preference_authority");
        }
    }
    Ok(privileged)
}

impl Store {
    pub async fn preferences(&self, owner: &str, scope: &str) -> Result<Option<Preferences>> {
        let Some(default) = defaults(scope) else {
            return Ok(None);
        };
        macro_rules! read {
            ($db:expr) => {
                sql::query_scalar::<_, String>(
                    "SELECT value FROM user_preferences WHERE owner_user_id=$1 AND scope=$2",
                )
                .bind(owner)
                .bind(scope)
                .fetch_optional(&$db.pool)
                .await?
            };
        }
        let value = match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        };
        let mut preferences: Preferences = value
            .map(|v| serde_json::from_str(&v))
            .transpose()?
            .unwrap_or(default);
        if scope == DELEGATION_SCOPE {
            // Preserve the stored revision and document for old clients and
            // rollback, but do not expose a new-session opt-in any more.
            preferences.values = retired_delegation_values();
        } else if scope == SKILLS_SCOPE {
            skills::SkillsPreferences::decode(&preferences)?;
        }
        Ok(Some(preferences))
    }

    /// The retired `subscriptions` scope (legacy card labels) as it was last
    /// stored, read-only: a Web release from before the legacy card
    /// retirement compares its revision. A revision-zero empty value when the
    /// owner never wrote one. Nothing writes this scope any more.
    pub async fn retired_subscriptions_preferences(&self, owner: &str) -> Result<Preferences> {
        macro_rules! read {
            ($db:expr) => {
                sql::query_scalar::<_, String>(
                    "SELECT value FROM user_preferences WHERE owner_user_id=$1 AND scope='subscriptions'",
                )
                .bind(owner)
                .fetch_optional(&$db.pool)
                .await?
            };
        }
        let value = match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        };
        Ok(match value {
            Some(value) => serde_json::from_str(&value)?,
            None => Preferences {
                scope: "subscriptions".into(),
                revision: 0,
                values: json!({"legacy_labels":{}}),
            },
        })
    }

    pub async fn preference_receipt(
        &self,
        owner: &str,
        operation: &str,
    ) -> Result<Option<Preferences>> {
        macro_rules! read { ($db:expr) => {
            sql::query_scalar::<_, String>("SELECT result FROM user_preference_operations WHERE owner_user_id=$1 AND operation_id=$2")
                .bind(owner).bind(operation).fetch_optional(&$db.pool).await?
        }; }
        let value = match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        };
        Ok(value.map(|v| serde_json::from_str(&v)).transpose()?)
    }

    pub async fn update_preferences(
        &self,
        owner: &str,
        operation: &str,
        change: &PreferenceChange,
    ) -> Result<PreferenceResult> {
        self.update_preferences_as(owner, operation, change, None, None)
            .await
    }
    pub async fn update_preferences_as(
        &self,
        owner: &str,
        operation: &str,
        change: &PreferenceChange,
        agent_session: Option<&str>,
        commit: Option<super::portolan::BlueprintCommit<'_>>,
    ) -> Result<PreferenceResult> {
        use super::portolan::authorization::{Purpose, request};
        let card = request().is_some_and(|r| r.purpose == Purpose::Preference);
        if card {
            let Some(proof) = commit.and_then(|c| c.confirmation) else {
                return Ok(PreferenceResult::Invalid("step_up_required"));
            };
            if proof.digest != approval_digest(owner, &proof.session.session_id, operation, change)?
            {
                return Ok(PreferenceResult::Invalid("confirmation_mismatch"));
            }
        }
        let base = commit.filter(|_| !card).map(|c| c.base);
        let barrier = self.portolan.admit().await?;
        if !crate::managed_calls::valid_id(operation) {
            return Ok(PreferenceResult::Invalid("invalid_preferences"));
        }
        let hash = crate::digest::hex_sha256(&serde_json::to_vec(change)?);
        macro_rules! write { ($db:expr) => {{
            let mut tx = sql::begin(&$db.pool).await?;
            // Acquire the owner's writer lock before reading, including on SQLite.
            sql::query("INSERT INTO user_preference_owners (owner_user_id, revision) VALUES ($1, 1) ON CONFLICT (owner_user_id) DO UPDATE SET revision=user_preference_owners.revision+1")
                .bind(owner).execute(&mut *tx).await?;
            let receipt: Option<(String,String)> = sql::query_as("SELECT request_hash,result FROM user_preference_operations WHERE owner_user_id=$1 AND operation_id=$2")
                .bind(owner).bind(operation).fetch_optional(&mut *tx).await?;
            if let Some((old_hash, result)) = receipt {
                if agent_session.is_some() && person_only_scope(&change.scope) {return Ok(PreferenceResult::Invalid("owner_only_preference"));}
                if let Some(c)=commit {
                    let prior:Option<(String,String)>=sql::query_as("SELECT digest,actor FROM portolan_audit WHERE owner_id=$1 AND operation_id=$2")
                        .bind(owner).bind(operation).fetch_optional(&mut *tx).await?;
                    let actor=crate::digest::hex_sha256(&serde_json::to_vec(&(owner,agent_session))?);
                    if prior!=Some((c.digest.into(),actor)){
                        let approved:Option<String>=sql::query_scalar("SELECT digest FROM portolan_approvals WHERE owner_id=$1 AND operation_id=$2")
                            .bind(owner).bind(operation).fetch_optional(&mut *tx).await?;
                        if agent_session.is_some() || approved.as_deref()!=Some(c.digest){return Ok(PreferenceResult::Invalid("operation_reused"));}
                    }
                }
                return Ok(if hash == old_hash { PreferenceResult::Applied(serde_json::from_str(&result)?) }
                    else { PreferenceResult::Invalid("operation_reused") });
            }
            // Receipt lookup (including the exact old request hash) must
            // precede retirement. The transaction rolls back on either
            // replay or refusal; no new delegation preference is committed.
            if change.scope == DELEGATION_SCOPE {
                return Ok(PreferenceResult::Invalid("operation_retired"));
            }
            if !valid(change) {
                return Ok(PreferenceResult::Invalid("invalid_preferences"));
            }
            let value: Option<String> = sql::query_scalar("SELECT value FROM user_preferences WHERE owner_user_id=$1 AND scope=$2")
                .bind(owner).bind(&change.scope).fetch_optional(&mut *tx).await?;
            let mut next: Preferences = value.map(|v| serde_json::from_str(&v)).transpose()?.unwrap_or_else(|| defaults(&change.scope).unwrap());
            if change.scope == SKILLS_SCOPE && skills::SkillsPreferences::decode(&next).is_err() {
                return Ok(PreferenceResult::Invalid("preferences_unavailable"));
            }
            if next.revision != change.expected_revision { return Ok(PreferenceResult::Conflict(next)); }
            let privileged=match check_authority(&next,change,agent_session,commit,card,barrier.enabled) {
                Ok(privileged)=>privileged,
                Err(code)=>return Ok(PreferenceResult::Invalid(code)),
            };
            if change.scope == SKILLS_SCOPE {
                match skills::patch(&next, &change.changes) {
                    Ok(values) => next.values = values,
                    Err(code) => return Ok(PreferenceResult::Invalid(code)),
                }
            } else if change.scope == crate::superagent::SCOPE {
                match crate::superagent::Settings::patch_value(&next.values["configuration"], &change.changes) {
                    Ok(configuration) => next.values["configuration"] = serde_json::to_value(configuration)?,
                    Err(code) => return Ok(PreferenceResult::Invalid(code)),
                }
            } else {
                for (key,value) in change.changes.as_object().unwrap() { next.values[key] = value.clone(); }
            }
            next.revision += 1;
            let encoded = serde_json::to_string(&next)?;
            sql::query("INSERT INTO user_preferences (owner_user_id,scope,value) VALUES ($1,$2,$3) ON CONFLICT (owner_user_id,scope) DO UPDATE SET value=excluded.value")
                .bind(owner).bind(&change.scope).bind(&encoded).execute(&mut *tx).await?;
            sql::query("INSERT INTO user_preference_operations (owner_user_id,operation_id,request_hash,result) VALUES ($1,$2,$3,$4)")
                .bind(owner).bind(operation).bind(&hash).bind(&encoded).execute(&mut *tx).await?;
            if privileged {
                $db.confirm_step_up(&mut tx,owner,operation,commit.ok_or_else(||anyhow::anyhow!("missing confirmation"))?).await?;
            }
            if barrier.enabled && let Some(projection)=super::portolan::project(&next)?.or_else(||(change.scope==SKILLS_SCOPE).then(||super::portolan::tombstone("preferences","skills"))){
                $db.append_portolan(&mut tx,super::portolan::Edit{owner,operation,digest:commit.map_or(hash.as_str(),|c|c.digest),agent_session,base,projection,privileged}).await?;
            }
            if privileged {
                super::portolan::authorization::request().ok_or_else(||anyhow::anyhow!("missing authorization"))?.check(owner,true)?;
            }
            sql::commit(tx).await?;
            if barrier.enabled { self.portolan.notify.notify_one(); }
            PreferenceResult::Applied(next)
        }}; }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => write!(db),
            StorageBackend::Sqlite(db) => write!(db),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sol_delegation_default_is_retired_and_new_writes_are_invalid() {
        assert_eq!(
            defaults(DELEGATION_SCOPE).unwrap().values,
            json!({"prefer_sol_for_new_sessions":false,"retired":true})
        );
        assert_eq!(schema()["scopes"][DELEGATION_SCOPE]["write"], "retired");
        for enabled in [true, false] {
            assert!(!valid(&PreferenceChange {
                scope: DELEGATION_SCOPE.into(),
                expected_revision: 0,
                changes: json!({"prefer_sol_for_new_sessions":enabled}),
            }));
        }
    }

    async fn retired_delegation_contract(store: &Store) {
        let owner = format!("delegation-test-{}", uuid::Uuid::new_v4());
        let change = PreferenceChange {
            scope: DELEGATION_SCOPE.into(),
            expected_revision: 0,
            changes: json!({"prefer_sol_for_new_sessions":true}),
        };
        let committed = Preferences {
            scope: DELEGATION_SCOPE.into(),
            revision: 1,
            values: json!({"prefer_sol_for_new_sessions":true}),
        };
        let hash = crate::digest::hex_sha256(&serde_json::to_vec(&change).unwrap());
        let encoded = serde_json::to_string(&committed).unwrap();
        macro_rules! seed_legacy {
            ($db:expr) => {{
                sql::query("INSERT INTO user_preferences (owner_user_id, scope, value) VALUES ($1, $2, $3)")
                    .bind(&owner).bind(DELEGATION_SCOPE).bind(&encoded)
                    .execute(&$db.pool).await.unwrap();
                sql::query("INSERT INTO user_preference_operations (owner_user_id, operation_id, request_hash, result) VALUES ($1, $2, $3, $4)")
                    .bind(&owner).bind("legacy").bind(&hash).bind(&encoded)
                    .execute(&$db.pool).await.unwrap();
            }};
        }
        match &store.backend {
            StorageBackend::Sqlite(db) => seed_legacy!(db),
            StorageBackend::Postgres(db) => seed_legacy!(db),
        }
        let retired = Preferences {
            values: retired_delegation_values(),
            ..committed.clone()
        };
        assert_eq!(
            store.preferences(&owner, DELEGATION_SCOPE).await.unwrap(),
            Some(retired.clone())
        );
        assert_eq!(
            store
                .update_preferences(&owner, "legacy", &change)
                .await
                .unwrap(),
            PreferenceResult::Applied(committed.clone())
        );
        for (operation, changes, code) in [
            ("fresh", change.changes.clone(), "operation_retired"),
            (
                "legacy",
                json!({"prefer_sol_for_new_sessions":false}),
                "operation_reused",
            ),
        ] {
            assert_eq!(
                store
                    .update_preferences(
                        &owner,
                        operation,
                        &PreferenceChange {
                            changes,
                            ..change.clone()
                        }
                    )
                    .await
                    .unwrap(),
                PreferenceResult::Invalid(code)
            );
        }
        assert_eq!(
            store.preference_receipt(&owner, "fresh").await.unwrap(),
            None
        );
        assert_eq!(
            store.preference_receipt(&owner, "legacy").await.unwrap(),
            Some(committed)
        );
        assert_eq!(
            store.preferences(&owner, DELEGATION_SCOPE).await.unwrap(),
            Some(retired)
        );
        // No owner-level writes have been committed: even the old stored
        // preference bytes remain available to a rollback.
        macro_rules! raw {
            ($db:expr) => {
                sql::query_scalar::<_, String>(
                    "SELECT value FROM user_preferences WHERE owner_user_id=$1 AND scope=$2",
                )
                .bind(&owner)
                .bind(DELEGATION_SCOPE)
                .fetch_one(&$db.pool)
                .await
                .unwrap()
            };
        }
        let raw = match &store.backend {
            StorageBackend::Sqlite(db) => raw!(db),
            StorageBackend::Postgres(db) => raw!(db),
        };
        assert_eq!(raw, encoded);
    }

    #[allow(clippy::too_many_lines)] // Shared end-to-end persistence/replay contract for both databases.
    async fn contract(store: &Store) {
        let owner = format!("preferences-test-{}", uuid::Uuid::new_v4());
        let other = format!("{owner}-other");
        let change = PreferenceChange {
            scope: "about".into(),
            expected_revision: 0,
            changes: json!({"usage_order":["openai","anthropic"]}),
        };
        assert_eq!(
            store
                .preferences(&owner, "about")
                .await
                .unwrap()
                .unwrap()
                .revision,
            0
        );
        let applied = store
            .update_preferences(&owner, "first", &change)
            .await
            .unwrap();
        let PreferenceResult::Applied(first) = &applied else {
            panic!("not applied");
        };
        assert_eq!(first.revision, 1);
        assert_eq!(first.values["machine_order"], json!([]));
        assert_eq!(
            store
                .update_preferences(&owner, "first", &change)
                .await
                .unwrap(),
            applied
        );
        let machine = PreferenceChange {
            expected_revision: 1,
            changes: json!({"machine_order":["hawk"]}),
            ..change.clone()
        };
        let competing = PreferenceChange {
            expected_revision: 1,
            changes: json!({"machine_order":["ovh"]}),
            ..change.clone()
        };
        let (a, b) = tokio::join!(
            store.update_preferences(&owner, "second", &machine),
            store.update_preferences(&owner, "third", &competing)
        );
        assert!(matches!(
            (&a.as_ref().unwrap(), &b.as_ref().unwrap()),
            (PreferenceResult::Applied(_), PreferenceResult::Conflict(_))
                | (PreferenceResult::Conflict(_), PreferenceResult::Applied(_))
        ));
        assert_eq!(
            store
                .preferences(&owner, "about")
                .await
                .unwrap()
                .unwrap()
                .revision,
            2
        );
        // Receipts preserve their exact committed result after later writes.
        assert_eq!(
            store
                .preference_receipt(&owner, "first")
                .await
                .unwrap()
                .as_ref(),
            Some(first)
        );
        assert_eq!(
            store
                .update_preferences(&owner, "first", &change)
                .await
                .unwrap(),
            applied
        );
        assert_eq!(
            store.preference_receipt(&other, "first").await.unwrap(),
            None
        );
        assert_eq!(
            store
                .preferences(&other, "about")
                .await
                .unwrap()
                .unwrap()
                .revision,
            0
        );
        assert_eq!(
            store
                .update_preferences(&owner, "first", &machine)
                .await
                .unwrap(),
            PreferenceResult::Invalid("operation_reused")
        );
        let reset = PreferenceChange {
            expected_revision: 2,
            changes: json!({"usage_order":[]}),
            ..change
        };
        assert!(matches!(
            store
                .update_preferences(&owner, "reset", &reset)
                .await
                .unwrap(),
            PreferenceResult::Applied(_)
        ));
        assert_eq!(
            store
                .preferences(&owner, "about")
                .await
                .unwrap()
                .unwrap()
                .values["usage_order"],
            json!([])
        );
    }

    #[tokio::test]
    async fn the_retired_subscriptions_scope_stays_readable_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let url = format!(
            "sqlite://{}?mode=rwc",
            dir.path().join("prefs.sqlite").display()
        );
        let store = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        // The general reader no longer knows the scope ...
        assert!(
            store
                .preferences("owner", "subscriptions")
                .await
                .unwrap()
                .is_none()
        );
        // ... the compatibility projection always answers.
        let empty = store
            .retired_subscriptions_preferences("owner")
            .await
            .unwrap();
        assert_eq!(
            (empty.revision, empty.values),
            (0, json!({"legacy_labels":{}}))
        );
        let StorageBackend::Sqlite(db) = &store.backend else {
            panic!("sqlite")
        };
        let stored = json!({"scope":"subscriptions","revision":4,"values":{"legacy_labels":{"codex":"OpenAI · Pika"}}});
        sql::query("INSERT INTO user_preferences (owner_user_id,scope,value) VALUES ('owner','subscriptions',$1)")
            .bind(stored.to_string())
            .execute(&db.pool)
            .await
            .unwrap();
        let kept = store
            .retired_subscriptions_preferences("owner")
            .await
            .unwrap();
        assert_eq!(kept.revision, 4);
        assert_eq!(kept.values["legacy_labels"]["codex"], "OpenAI · Pika");
    }

    #[tokio::test]
    async fn sqlite_preferences_survive_reopen_and_serialize_concurrent_writes() {
        let dir = tempfile::tempdir().unwrap();
        let url = format!(
            "sqlite://{}?mode=rwc",
            dir.path().join("prefs.sqlite").display()
        );
        let store = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        contract(&store).await;
        retired_delegation_contract(&store).await;
        let change = PreferenceChange {
            scope: "about".into(),
            expected_revision: 0,
            changes: json!({"machine_order":["persisted"]}),
        };
        store
            .update_preferences("restart-owner", "persist", &change)
            .await
            .unwrap();
        drop(store);
        let reopened = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        assert_eq!(
            reopened
                .preferences("restart-owner", "about")
                .await
                .unwrap()
                .unwrap()
                .values["machine_order"],
            json!(["persisted"])
        );
        assert!(
            reopened
                .preference_receipt("restart-owner", "persist")
                .await
                .unwrap()
                .is_some()
        );
    }

    #[tokio::test]
    #[ignore = "requires isolated PostgreSQL fixture; just test-postgres"]
    async fn postgres_preferences_contract() {
        let url = std::env::var("COWBOY_TEST_POSTGRES_URL").expect("isolated database URL");
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        contract(&store).await;
        retired_delegation_contract(&store).await;
        skills::tests::persistence_contract(&store).await;
    }

    #[tokio::test]
    async fn replaying_a_committed_legacy_operation_succeeds_under_stricter_validation() {
        let dir = tempfile::tempdir().unwrap();
        let url = format!(
            "sqlite://{}?mode=rwc",
            dir.path().join("legacy-replay.sqlite").display()
        );
        let store = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let legacy_change = PreferenceChange {
            scope: crate::context_rollover::PREFERENCE_SCOPE.into(),
            expected_revision: 0,
            changes: json!({"idle_minutes": {"Bad Id": 60}}),
        };
        let hash = crate::digest::hex_sha256(&serde_json::to_vec(&legacy_change).unwrap());
        let stored_result = Preferences {
            scope: crate::context_rollover::PREFERENCE_SCOPE.into(),
            revision: 1,
            values: json!({"enabled": true, "min_context_tokens": 80_000, "idle_minutes": {"Bad Id": 60}}),
        };
        let StorageBackend::Sqlite(db) = &store.backend else {
            panic!("sqlite")
        };
        sql::query(
            "INSERT INTO user_preference_operations (owner_user_id, operation_id, request_hash, result) VALUES ($1, $2, $3, $4)",
        )
        .bind("owner")
        .bind("legacy-op-1")
        .bind(&hash)
        .bind(serde_json::to_string(&stored_result).unwrap())
        .execute(&db.pool)
        .await
        .unwrap();

        // Exact replay of an already committed legacy operation returns its durable receipt.
        assert_eq!(
            store
                .update_preferences("owner", "legacy-op-1", &legacy_change)
                .await
                .unwrap(),
            PreferenceResult::Applied(stored_result)
        );
        // Reusing that operation ID with different payload still fails with operation_reused.
        let altered = PreferenceChange {
            scope: crate::context_rollover::PREFERENCE_SCOPE.into(),
            expected_revision: 0,
            changes: json!({"idle_minutes": {"Bad Id": 30}}),
        };
        assert_eq!(
            store
                .update_preferences("owner", "legacy-op-1", &altered)
                .await
                .unwrap(),
            PreferenceResult::Invalid("operation_reused")
        );
        // A fresh operation with the now-rejected Antigravity threshold fails validation.
        assert_eq!(
            store
                .update_preferences("owner", "new-op-2", &legacy_change)
                .await
                .unwrap(),
            PreferenceResult::Invalid("invalid_preferences")
        );
    }

    #[test]
    fn the_retired_legacy_label_preference_is_no_scope() {
        // The legacy cards are retired (docs/legacy-card-retirement.md).
        assert!(defaults("subscriptions").is_none());
        assert!(schema()["scopes"].get("subscriptions").is_none());
        assert!(!valid(&PreferenceChange {
            scope: "subscriptions".into(),
            expected_revision: 0,
            changes: json!({"legacy_labels":{"claude-code":"Claude · Lynx"}})
        }));
    }

    #[test]
    fn closed_schema_rejects_unknown_fields_duplicate_ids_and_unbounded_input() {
        for changes in [
            json!({}),
            json!({"machine_order":["a","a"]}),
            json!({"machine_order":null}),
            json!({"secret":"x"}),
            json!({"usage_order":["bad\n"]}),
            json!({"usage_order":["x".repeat(129)]}),
            json!({"usage_top_bar_hidden":["a","a"]}),
            json!({"usage_top_bar_hidden":"a"}),
        ] {
            assert!(!valid(&PreferenceChange {
                scope: "about".into(),
                expected_revision: 0,
                changes
            }));
        }
        assert!(valid(&PreferenceChange {
            scope: "about".into(),
            expected_revision: 0,
            changes: json!({"usage_top_bar_hidden":["acct-lark","acct.pika"]})
        }));
        assert_eq!(
            defaults("about").unwrap().values["usage_top_bar_hidden"],
            json!([])
        );
        assert!(defaults("service").is_none());
        assert!(serde_json::from_value::<PreferenceChange>(json!({"scope":"about","expected_revision":0,"changes":{"usage_order":[]},"owner":"other"})).is_err());
    }
}
