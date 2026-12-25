//! Commit the three schema-one Hub keys as one revision-checked change.
//! Session overrides never enter the group.
use super::{Edit, StorageBackend, Store, sql};
use crate::model::settings_keys::{
    AGENT_REVIEW_EFFORT_PREFIX, AGENT_TOOLS_PREFIX, AGENT_TURN_BUDGET_PREFIX,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};

pub struct Defaults<'a> {
    pub agent: &'a str,
    pub commit: Option<super::BlueprintCommit<'a>>,
    pub owner: &'a str,
    pub operation: &'a str,
    pub expected: [i64; 3],
    pub values: [Value; 3],
}
impl Defaults<'_> {
    fn check_writer(&self, guard: &super::Admission, legacy: bool) -> Result<()> {
        ensure!(
            (guard.enabled || (legacy && self.commit.is_none()))
                && !self.owner.is_empty()
                && !self.agent.is_empty(),
            "inactive defaults writer"
        );
        ensure!(
            !guard.enabled || guard.defaults_owner.as_deref() == Some(self.owner),
            "defaults owner mismatch"
        );
        Ok(())
    }
}

pub fn keys(agent: &str) -> [String; 3] {
    [
        AGENT_TOOLS_PREFIX,
        AGENT_REVIEW_EFFORT_PREFIX,
        AGENT_TURN_BUDGET_PREFIX,
    ]
    .map(|prefix| format!("{prefix}{agent}"))
}
pub fn document(agent: &str, values: &[Value; 3]) -> String {
    let [tools, effort, budget] = values;
    let switches = if tools.is_null() {
        Value::Null
    } else {
        json!({
        "memory_tools":tools["memory"]["tools"],"memory_recall":tools["memory"]["recall"],
        "enabled":tools["calls"]["enabled"],"images":tools["calls"]["images"],"self_images":tools["calls"]["self_images"],
        "max_concurrent":tools["calls"]["max_concurrent"]
        })
    };
    json!({"kind":"defaults","version":1,"id":agent,"fields":{
    "agent_tools":switches,"review_effort":effort,"turn_budget":budget["max_per_turn"]
    }})
    .to_string()
}
impl Store {
    pub async fn capture_active(&self) -> bool {
        self.portolan.state.lock().await.enabled
    }
    pub async fn defaults_revisions(&self, agent: &str) -> Result<[i64; 3]> {
        let mut revisions = [0; 3];
        for (slot, key) in revisions.iter_mut().zip(keys(agent)) {
            *slot = both!(self, db, {
                sql::query_scalar("SELECT revision FROM settings WHERE key=$1")
                    .bind(key)
                    .fetch_optional(&db.pool)
                    .await?
            })
            .unwrap_or_default();
        }
        Ok(revisions)
    }
    /// What `start_capture` does in the main Store.
    pub(in crate::store) async fn follow_all_defaults(&self) -> Result<()> {
        let Some(owner) = self.portolan.state.lock().await.defaults_owner.clone() else {
            return Ok(());
        };
        let keys: Vec<String> = both!(self, db, {
            sql::query_scalar("SELECT key FROM settings WHERE substr(key,1,12)='agent_tools:' OR substr(key,1,20)='agent_review_effort:' OR substr(key,1,18)='agent_turn_budget:'")
                .fetch_all(&db.pool)
                .await?
        });
        let providers: std::collections::BTreeSet<_> = keys
            .iter()
            .filter_map(|key| key.split_once(':'))
            .map(|(_, provider)| provider)
            .collect();
        for provider in providers {
            self.follow_defaults(&owner, provider).await?;
        }
        Ok(())
    }
    /// After a failure the next change of the defaults does it, or the next
    /// start.
    async fn try_follow_defaults(&self, owner: &str, agent: &str) {
        if let Err(error) = self.follow_defaults(owner, agent).await {
            tracing::error!(
                error = format!("{error:#}"),
                "the policy profile in the ledger does not follow the defaults"
            );
        }
    }
    pub async fn revise_defaults(
        &self,
        edit: Defaults<'_>,
        publish: impl FnOnce([(String, Value); 3]),
    ) -> Result<()> {
        self.persist_defaults(edit, publish, None).await
    }
    pub async fn persist_defaults(
        &self,
        edit: Defaults<'_>,
        publish: impl FnOnce([(String, Value); 3]),
        legacy: Option<Resolver>,
    ) -> Result<()> {
        let guard = self.portolan.admit().await?;
        if let Some(reader) = legacy {
            RESOLVER.get_or_init(|| reader);
        }
        edit.check_writer(&guard, legacy.is_some())?;
        let after = resolve(
            effective(edit.agent, std::array::from_fn(|_| Value::Null))?,
            edit.values.clone(),
        )?;
        let projection = document(edit.agent, &after);
        let digest = crate::digest::hex_sha256(projection.as_bytes());
        let keys = keys(edit.agent);
        let catalog = self.catalog_place().await?;
        let shadow = catalog.home().is_none();
        macro_rules! persist {
            ($db:expr,$sql:literal,$timestamp:expr) => {{
                // Only a separate sign-in file can make the three keyed reads
                // precede a wait for another database.
                let confirmed = edit.commit.and_then(|c| c.confirmation).is_some();
                let reserve = !confirmed || self.confirmation_reads_main();
                let mut tx = $db
                    .portolan_tx("portolan::persist_defaults", reserve)
                    .await?;
                let mut previous = [Value::Null, Value::Null, Value::Null];
                for (slot, key) in previous.iter_mut().zip(&keys) {
                    *slot = sql::query_scalar("SELECT value FROM settings WHERE key=$1")
                        .bind(key)
                        .fetch_optional(&mut *tx)
                        .await?
                        .unwrap_or_default();
                }
                let before = effective(edit.agent, previous)?;
                let privileged = !narrowing(&before, &after);
                if privileged {
                    let built = effective(edit.agent, std::array::from_fn(|_| Value::Null))?;
                    ensure!(narrowing(&built, &after), "outside builtin policy");
                    let commit = edit
                        .commit
                        .ok_or_else(|| anyhow::anyhow!("defaults step-up required"))?;
                    $db.confirm_step_up(&mut tx, edit.owner, edit.operation, commit)
                        .await?;
                }
                for ((key, value), expected) in keys.iter().zip(&edit.values).zip(edit.expected) {
                    let changed = sql::query($sql)
                        .bind(key)
                        .bind(value)
                        .bind($timestamp)
                        .bind(expected)
                        .execute(&mut *tx)
                        .await?;
                    ensure!(changed.rows_affected() == 1, "defaults_conflict");
                }
                if shadow {
                    $db.shadow_defaults(&mut tx, edit.owner, edit.agent).await?;
                }
                if guard.enabled {
                    $db.append_portolan(
                        &mut tx,
                        Edit {
                            owner: edit.owner,
                            operation: edit.operation,
                            digest: edit.commit.map_or(digest.as_str(), |c| c.digest),
                            agent_session: None,
                            base: edit.commit.map(|c| c.base),
                            projection,
                            privileged,
                        },
                    )
                    .await?;
                }
                sql::commit(tx).await?;
            }};
        }
        match &self.backend{
 StorageBackend::Postgres(db)=>persist!(db,"INSERT INTO settings(key,value,updated_at)
 SELECT $1,$2,$3 WHERE $4::bigint=0 OR EXISTS(SELECT 1 FROM settings WHERE key=$1)
 ON CONFLICT(key) DO UPDATE SET revision=settings.revision+1,value=excluded.value,updated_at=excluded.updated_at WHERE settings.revision=$4",chrono::Utc::now()),
 StorageBackend::Sqlite(db)=>persist!(db,"INSERT INTO settings(key,value,updated_at_ms)
 SELECT $1,$2,$3 WHERE $4=0 OR EXISTS(SELECT 1 FROM settings WHERE key=$1)
 ON CONFLICT(key) DO UPDATE SET revision=settings.revision+1,value=excluded.value,updated_at_ms=excluded.updated_at_ms WHERE settings.revision=$4",chrono::Utc::now().timestamp_millis()),
 }
        drop(catalog);
        if !shadow {
            self.try_follow_defaults(edit.owner, edit.agent).await;
        }
        let [tools_key, effort_key, budget_key] = keys;
        let [tools, effort, budget] = edit.values;
        publish([
            (tools_key, tools),
            (effort_key, effort),
            (budget_key, budget),
        ]);
        self.portolan.notify.notify_one();
        Ok(())
    }
}

pub type Resolver = fn(&str, [Value; 3]) -> [Value; 3];
pub(super) static RESOLVER: std::sync::OnceLock<Resolver> = std::sync::OnceLock::new();
pub fn effective(agent: &str, values: [Value; 3]) -> Result<[Value; 3]> {
    let resolver = RESOLVER
        .get()
        .ok_or_else(|| anyhow::anyhow!("missing defaults resolver"))?;
    Ok(resolver(agent, values))
}
pub fn resolve(built: [Value; 3], values: [Value; 3]) -> Result<[Value; 3]> {
    if values[0].is_null() {
        ensure!(values.iter().all(Value::is_null), "partial reset");
        return Ok(built);
    }
    ensure!(
        values[1].is_object()
            && values[2]["max_per_turn"]
                .as_u64()
                .is_some_and(|limit| (1..=256).contains(&limit)),
        "partial defaults"
    );
    ensure!(
        values[2]["document"] == crate::managed_calls::canonical_digest(&values[0]),
        "unbound turn budget"
    );
    Ok(values)
}
pub fn narrowing(before: &[Value; 3], after: &[Value; 3]) -> bool {
    let mut approved = before.clone();
    for path in [
        "/memory/tools",
        "/memory/recall",
        "/calls/enabled",
        "/calls/images",
        "/calls/self_images",
        "/calls/max_concurrent",
    ] {
        let Some(old) = approved[0].pointer_mut(path) else {
            return false;
        };
        let Some(next) = after[0].pointer(path) else {
            return false;
        };
        if path.ends_with("max_concurrent") {
            if !next
                .as_u64()
                .zip(old.as_u64())
                .is_some_and(|(n, o)| n > 0 && n <= o)
            {
                return false;
            }
        } else if next != old && !(next == false && old == true) {
            return false;
        }
        *old = next.clone();
    }
    for key in ["claude_effort", "gpt_effort"] {
        if approved[1][key] == "max" && after[1][key] == "standard" {
            approved[1][key] = "standard".into();
        }
    }
    approved[0] == after[0]
        && approved[1] == after[1]
        && after[2]["max_per_turn"]
            .as_u64()
            .zip(before[2]["max_per_turn"].as_u64())
            .is_some_and(|(n, o)| n > 0 && n <= o)
}
