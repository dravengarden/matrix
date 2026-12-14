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
    pub async fn revise_defaults(
        &self,
        edit: Defaults<'_>,
        publish: impl FnOnce([(String, Value); 3]),
    ) -> Result<()> {
        let guard = self.portolan.admit().await?;
        ensure!(
            guard.enabled && !edit.owner.is_empty() && !edit.agent.is_empty(),
            "inactive defaults writer"
        );
        let projection = document(edit.agent, &edit.values);
        let digest = crate::digest::hex_sha256(projection.as_bytes());
        let keys = keys(edit.agent);
        macro_rules! persist {
            ($db:expr,$sql:literal,$timestamp:expr) => {{
                let mut tx = sql::begin(&$db.pool).await?;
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
                $db.append_portolan(
                    &mut tx,
                    Edit {
                        owner: edit.owner,
                        operation: edit.operation,
                        digest: edit.commit.map_or(digest.as_str(), |c| c.digest),
                        agent_session: None,
                        base: edit.commit.map(|c| c.base),
                        projection,
                        privileged: false,
                    },
                )
                .await?;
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
