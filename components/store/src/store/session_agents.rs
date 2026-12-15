//! Session-agent projection maintenance. The sessions row remains authoritative
//! until a later release switches authority to the agent table.
use super::{StorageBackend, Store, observed_sql as sql};
use anyhow::Result;

// The projection is copied under the same lock and transaction as its writer.
// Startup uses the same statements without the session filter.
macro_rules! projection_queries {
    ($mirror:ident, $reconcile:ident, $db:ty, $created:literal, $diff:literal) => {
        pub(super) async fn $mirror(
            tx: &mut sqlx::Transaction<'_, $db>,
            session: &str,
        ) -> Result<()> {
            Box::pin(async {
            let intent = sql::query_as::<_,super::policy_profiles::fence::Intent>(concat!(
                "SELECT i.owner_user_id AS owner,i.agent_id AS agent,i.agent_revision AS revision,i.inputs,s.provider,s.provider_account_id AS account,s.machine_id AS placement,r.payload,",$created,
                " AS incarnation FROM session_policy_intents i JOIN sessions s ON s.id=i.session_id AND COALESCE(s.owner_user_id,'local')=i.owner_user_id JOIN agent_revisions r ON r.owner_user_id=i.owner_user_id AND r.agent_id=i.agent_id AND r.revision=i.agent_revision WHERE i.session_id=$1 AND s.required_policy_schema=1 AND r.schema_version=1"
            )).bind(session).fetch_optional(&mut **tx).await?;
            super::policy_profiles::Reservation::verify(session,intent.as_ref())?;
            if intent.is_none(){
                use super::policy_profiles::fence::{Evidence,evidence};
                if let Some(row)=sql::query_as::<_,Evidence>(evidence!($created)).bind(session).fetch_optional(&mut **tx).await?{
                    row.verify()?;
                }
            }
            $reconcile(tx, Some(session)).await?;
            if let Some(intent)=intent {
                let (agent,revision,backend,digest,json)=intent.binding(session)?;
                let changed=sql::query("UPDATE session_agents SET agent_id=$2,agent_revision=$3,backend_id=$4,policy_digest=$5,policy_snapshot=$6 WHERE session_id=$1 AND agent_no=1 AND agent_id IS NULL AND policy_snapshot IS NULL AND policy_digest IS NULL")
                .bind(session).bind(agent).bind(revision).bind(backend).bind(digest).bind(json).execute(&mut **tx).await?;
                anyhow::ensure!(changed.rows_affected()==1,"policy binding conflict");
                sql::query("DELETE FROM session_policy_intents WHERE session_id=$1").bind(session).execute(&mut **tx).await?;
            }
            Ok(())
            }).await
        }

        async fn $reconcile(
            tx: &mut sqlx::Transaction<'_, $db>,
            session: Option<&str>,
        ) -> Result<u64> {
            if session.is_none() {
                use super::policy_profiles::fence::{Evidence,evidence};
                let pending:bool=sql::query_scalar("SELECT EXISTS(SELECT 1 FROM session_policy_intents)").fetch_one(&mut **tx).await?;
                anyhow::ensure!(!pending,"pending_policy_intent");
                for row in sql::query_as::<_,Evidence>(evidence!($created)).bind(session).fetch_all(&mut **tx).await? {
                    row.verify()?;
                }
            }
            let inserted = sql::query(concat!(
                "INSERT INTO session_agents(session_id, agent_no, state, provider, provider_account_id, provider_version, provider_generation_digest, provider_auth_generation, provider_behavior, config_preferences, execution_binding, agent_session_id, created_at_ms) ",
                "SELECT s.id, 1, 'active', s.provider, s.provider_account_id, s.provider_version, s.provider_generation_digest, s.provider_auth_generation, s.provider_behavior, s.config_preferences, s.execution_binding, s.agent_session_id, ", $created,
                " FROM sessions s WHERE (s.required_policy_schema IS NULL OR EXISTS(SELECT 1 FROM session_policy_intents i WHERE i.session_id=s.id AND i.owner_user_id=COALESCE(s.owner_user_id,'local'))) AND (CAST($1 AS TEXT) IS NULL OR s.id = $1) AND NOT EXISTS (SELECT 1 FROM session_agents a WHERE a.session_id = s.id) ON CONFLICT DO NOTHING"
            )).bind(session).execute(&mut **tx).await?.rows_affected();
            let segments = sql::query(
                "INSERT INTO session_agent_segments(session_id, start_seq, agent_no) SELECT a.session_id, 0, 1 FROM session_agents a WHERE a.agent_no=1 AND (CAST($1 AS TEXT) IS NULL OR a.session_id=$1) ON CONFLICT DO NOTHING"
            ).bind(session).execute(&mut **tx).await?.rows_affected();
            let repaired = sql::query(concat!(
                "UPDATE session_agents AS a SET provider=s.provider, provider_account_id=s.provider_account_id, provider_version=s.provider_version, provider_generation_digest=s.provider_generation_digest, provider_auth_generation=s.provider_auth_generation, provider_behavior=s.provider_behavior, config_preferences=s.config_preferences, execution_binding=s.execution_binding, agent_session_id=s.agent_session_id ",
                "FROM sessions s WHERE a.session_id=s.id AND a.state='active' AND (CAST($1 AS TEXT) IS NULL OR s.id=$1) AND (", $diff, ")"
            )).bind(session).execute(&mut **tx).await?.rows_affected();
            Ok(inserted + segments + repaired)
        }
    };
}

projection_queries!(
    mirror_pg,
    reconcile_pg,
    sqlx::Postgres,
    "round(extract(epoch FROM s.created_at) * 1000)::bigint",
    "(a.provider,a.provider_account_id,a.provider_version,a.provider_generation_digest,a.provider_auth_generation,a.provider_behavior,a.config_preferences,a.execution_binding,a.agent_session_id) IS DISTINCT FROM (s.provider,s.provider_account_id,s.provider_version,s.provider_generation_digest,s.provider_auth_generation,s.provider_behavior,s.config_preferences,s.execution_binding,s.agent_session_id)"
);
projection_queries!(
    mirror_sqlite,
    reconcile_sqlite,
    sqlx::Sqlite,
    "s.created_at_ms",
    "(a.provider,a.provider_account_id,a.provider_version,a.provider_generation_digest,a.provider_auth_generation,a.provider_behavior,a.config_preferences,a.execution_binding,a.agent_session_id) IS NOT (s.provider,s.provider_account_id,s.provider_version,s.provider_generation_digest,s.provider_auth_generation,s.provider_behavior,s.config_preferences,s.execution_binding,s.agent_session_id)"
);

impl Store {
    pub(super) async fn reconcile_session_agents(&self) -> Result<()> {
        self.recover_creations().await?;
        self.discard_abandoned_intents().await?;
        let repaired = match &self.backend {
            StorageBackend::Postgres(db) => {
                let mut tx = sql::begin(&db.pool).await?;
                let repaired = reconcile_pg(&mut tx, None).await?;
                sql::commit(tx).await?;
                repaired
            }
            StorageBackend::Sqlite(db) => {
                let mut tx = sql::immediate(&db.pool, "session_agents::reconcile").await?;
                let repaired = reconcile_sqlite(&mut tx, None).await?;
                sql::commit(tx).await?;
                repaired
            }
        };
        if repaired != 0 {
            tracing::warn!(repaired, "reconciled session agent projection");
        }
        Ok(())
    }
}

macro_rules! merge_fence {
    ($name:ident, $db:ty) => {
        pub(super) async fn $name(
            tx: &mut sqlx::Transaction<'_, $db>,
            session: &str,
            key: &str,
            proposed: &serde_json::Value,
            full_clear: bool,
        ) -> Result<serde_json::Value> {
            let old: Option<serde_json::Value> =
                sql::query_scalar("SELECT value FROM settings WHERE key=$1")
                    .bind(key)
                    .fetch_optional(&mut **tx)
                    .await?;
            let mut ids: Vec<String> = old
                .and_then(|value| serde_json::from_value(value).ok())
                .unwrap_or_default();
            let roots: Vec<(String, Option<String>)> = sql::query_as(
                "SELECT state, agent_session_id FROM session_agents WHERE session_id=$1 ORDER BY agent_no",
            )
            .bind(session)
            .fetch_all(&mut **tx)
            .await?;
            let capacity = 8.max(2 * roots.len());
            let proposed: Vec<String> = serde_json::from_value(proposed.clone())?;
            for id in proposed.into_iter().chain(roots.into_iter().filter_map(|(state,id)| (full_clear || state=="active").then_some(id).flatten())) {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            let excess = ids.len().saturating_sub(capacity);
            ids.drain(..excess);
            Ok(serde_json::json!(ids))
        }
    };
}
merge_fence!(merge_clear_fence_pg, sqlx::Postgres);
merge_fence!(merge_clear_fence_sqlite, sqlx::Sqlite);

pub mod advance;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::fixtures::{advance_agent, session};
    use serde_json::json;

    async fn fixture(url: &str) -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect(url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        (dir, store)
    }

    async fn mirror_contract(url: &str) {
        let (_dir, store) = fixture(url).await;
        store.insert_session(&session("mirror")).await.unwrap();
        store
            .update_agent_session_id("mirror", Some("native"))
            .await
            .unwrap();
        store
            .update_config_preferences("mirror", &json!({"model":"fixture"}))
            .await
            .unwrap();
        let count: i64=match &store.backend {
            StorageBackend::Postgres(db)=>sql::query_scalar("SELECT COUNT(*) FROM session_agents WHERE session_id='mirror' AND agent_session_id='native' AND config_preferences->>'model'='fixture'").fetch_one(&db.pool).await.unwrap(),
            StorageBackend::Sqlite(db)=>sql::query_scalar("SELECT COUNT(*) FROM session_agents WHERE session_id='mirror' AND agent_session_id='native' AND json_extract(config_preferences,'$.model')='fixture'").fetch_one(&db.pool).await.unwrap(),
        };
        assert_eq!(count, 1);
        assert_eq!(
            store.load_restore_index().await.unwrap()[0]
                .meta
                .active_agent_no,
            1
        );
    }

    #[tokio::test]
    async fn agent_one_is_backfilled_and_mirrors_every_projection_writer() {
        mirror_contract("sqlite::memory:").await;
    }
    #[tokio::test]
    #[ignore = "requires isolated PostgreSQL fixture; just test-postgres"]
    async fn postgres_agent_projection_mirrors() {
        mirror_contract(&std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap()).await;
    }

    async fn reconcile_contract(url: &str) {
        let (_dir, store) = fixture(url).await;
        store.insert_session(&session("missing")).await.unwrap();
        store.insert_session(&session("drift")).await.unwrap();
        store
            .execute_for_test("DELETE FROM session_agents WHERE session_id='missing'")
            .await
            .unwrap();
        store
            .execute_for_test("UPDATE sessions SET agent_session_id='predecessor' WHERE id='drift'")
            .await
            .unwrap();
        store.reconcile_session_agents().await.unwrap();
        let count:i64=match &store.backend {
            StorageBackend::Postgres(db)=>sql::query_scalar("SELECT COUNT(*) FROM session_agents WHERE session_id='missing' OR agent_session_id='predecessor'").fetch_one(&db.pool).await.unwrap(),
            StorageBackend::Sqlite(db)=>sql::query_scalar("SELECT COUNT(*) FROM session_agents WHERE session_id='missing' OR agent_session_id='predecessor'").fetch_one(&db.pool).await.unwrap(),
        };
        assert_eq!(count, 2);
        store.reconcile_session_agents().await.unwrap();
    }

    #[tokio::test]
    async fn reconciler_repairs_rows_written_by_a_rolled_back_controller() {
        reconcile_contract("sqlite::memory:").await;
    }
    #[tokio::test]
    #[ignore = "requires isolated PostgreSQL fixture; just test-postgres"]
    async fn postgres_reconciler_repairs_predecessor_rows() {
        reconcile_contract(&std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap()).await;
    }

    async fn advance_contract(url: &str) {
        use super::advance::{AgentRef, ExitProof, Target};
        use crate::session_agent_key::SessionAgentKey;
        let (_dir, store) = fixture(url).await;
        store.insert_session(&session("advance")).await.unwrap();
        store
            .update_agent_session_id("advance", Some("native-one"))
            .await
            .unwrap();
        advance_agent(&store, "advance", 2, "claude-code", "default", None).await;
        let meta = &store.load_restore_index().await.unwrap()[0].meta;
        assert_eq!(meta.active_agent_no, 2);
        assert_eq!(meta.provider, "claude-code");
        assert!(meta.agent_session_id.is_none());
        advance_agent(&store, "advance", 1, "codex", "default", Some("native-one")).await;
        let meta = &store.load_restore_index().await.unwrap()[0].meta;
        assert_eq!(meta.active_agent_no, 1);
        assert_eq!(meta.agent_session_id.as_deref(), Some("native-one"));
        let count: i64 = match &store.backend {
            StorageBackend::Postgres(db) => sql::query_scalar(
                "SELECT COUNT(*) FROM session_agent_segments WHERE session_id='advance'",
            )
            .fetch_one(&db.pool)
            .await
            .unwrap(),
            StorageBackend::Sqlite(db) => sql::query_scalar(
                "SELECT COUNT(*) FROM session_agent_segments WHERE session_id='advance'",
            )
            .fetch_one(&db.pool)
            .await
            .unwrap(),
        };
        assert_eq!(count, 3);

        // Force a marker collision after the transaction has retired the
        // current agent and activated the target. Neither projection nor
        // advance phase may leak past the failed commit.
        store
            .execute_for_test("UPDATE sessions SET next_seq=2 WHERE id='advance'")
            .await
            .unwrap();
        let key = SessionAgentKey::new("advance", 1);
        let from = AgentRef {
            agent_no: 1,
            provider: "codex".into(),
            provider_account_id: "default".into(),
        };
        let to = AgentRef {
            agent_no: 2,
            provider: "claude-code".into(),
            provider_account_id: "default".into(),
        };
        store
            .plan_agent_advance(&key, "collision", &from, &to)
            .await
            .unwrap();
        store
            .phase_agent_advance(&key, "collision", "planned", "stop_requested", None)
            .await
            .unwrap();
        store
            .phase_agent_advance(
                &key,
                "collision",
                "stop_requested",
                "machine_advanced",
                Some(&ExitProof {
                    tree_exited: true,
                    stops_settled: true,
                    admission_released: true,
                }),
            )
            .await
            .unwrap();
        assert!(
            store
                .commit_agent_advance(
                    &key,
                    "collision",
                    &Target {
                        identity: to,
                        version: "fixture".into(),
                        digest: "fixture-digest".into(),
                        auth_generation: Some(2),
                        behavior: None,
                        preferences: json!({}),
                        binding: None,
                        native: None
                    }
                )
                .await
                .is_err()
        );
        let restored = store.load_restore_index().await.unwrap();
        assert_eq!(restored[0].meta.active_agent_no, 1);
        assert_eq!(
            restored[0].meta.agent_session_id.as_deref(),
            Some("native-one")
        );
    }

    #[tokio::test]
    async fn advance_commit_is_atomic_on_both_backends() {
        advance_contract("sqlite::memory:").await;
    }
    #[tokio::test]
    #[ignore = "requires isolated PostgreSQL fixture; just test-postgres"]
    async fn postgres_advance_commit_is_atomic() {
        advance_contract(&std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap()).await;
    }
    #[tokio::test]
    async fn restore_projects_the_active_agent_number() {
        advance_contract("sqlite::memory:").await;
    }
}

#[cfg(test)]
#[test]
fn projection_agent_column_writers_are_in_the_mirror_inventory() {
    use std::path::Path;
    fn inspect(root: &Path, path: &Path, violations: &mut Vec<String>) {
        let relative = path.strip_prefix(root).unwrap().to_string_lossy();
        let source = std::fs::read_to_string(path).unwrap();
        let production = source.split("#[cfg(test)]\nmod tests").next().unwrap();
        let normalized = production.split_whitespace().collect::<Vec<_>>().join(" ");
        let fields = [
            "provider",
            "provider_account_id",
            "provider_version",
            "provider_generation_digest",
            "provider_auth_generation",
            "provider_behavior",
            "config_preferences",
            "execution_binding",
            "agent_session_id",
        ];
        let inserts = normalized.matches("INSERT INTO sessions").count();
        let updates = normalized
            .split("UPDATE sessions")
            .skip(1)
            .filter(|statement| {
                let sql = statement.split('"').next().unwrap_or_default();
                let sets = sql.split(" WHERE ").next().unwrap_or_default();
                fields.iter().any(|field| {
                    sets.contains(&format!("{field}=")) || sets.contains(&format!("{field} ="))
                })
            })
            .count();
        let expected = match relative.as_ref() {
            "store.rs" | "store/sqlite.rs" => (0, 3),
            "store/colocated_binding.rs" => (0, 1),
            "store/provider_reload.rs" => (0, 4),
            "store/session_metadata.rs" | "store/sqlite/session_metadata.rs" => (1, 2),
            "store/provider_accounts/portable.rs" => (1, 0),
            "store/provider_accounts/logins/native_admission.rs" => (1, 1),
            _ => (0, 0),
        };
        if (inserts, updates) != expected
            || expected != (0, 0)
                && !(production.contains("mirror_") || production.contains("$mirror"))
        {
            violations.push(format!(
                "{relative}: found {inserts} inserts, {updates} updates; expected {expected:?}"
            ));
        }
    }
    fn scan(root: &Path, dir: &Path, violations: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let p = entry.unwrap().path();
            let name = p.file_name().unwrap().to_string_lossy();
            if p.is_dir() {
                if !name.contains("test") {
                    scan(root, &p, violations);
                }
            } else if p.extension().is_some_and(|ext| ext == "rs")
                && !name.contains("test")
                && !p.ends_with("session_agents/advance.rs")
            {
                inspect(root, &p, violations);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut violations = Vec::new();
    inspect(&root, &root.join("store.rs"), &mut violations);
    scan(&root, &root.join("store"), &mut violations);
    assert!(violations.is_empty(), "{violations:?}");
}

#[cfg(test)]
async fn advance_cannot_resurrect_cleared_native_contract(url: &str) {
    use crate::store::fixtures::{advance_agent, session, try_advance_agent};
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect(url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    for id in ["cleared-reentry", "duplicate-root"] {
        store.insert_session(&session(id)).await.unwrap();
        store
            .update_agent_session_id(id, Some("root-one"))
            .await
            .unwrap();
    }
    assert!(
        try_advance_agent(
            &store,
            "duplicate-root",
            2,
            "claude-code",
            "default",
            Some("root-one")
        )
        .await
        .is_err()
    );
    advance_agent(&store, "cleared-reentry", 2, "claude-code", "default", None).await;
    store
        .clear_conversation(
            "cleared-reentry",
            i64::MAX,
            Some((
                "session_cleared_native:cleared-reentry",
                &serde_json::json!([]),
            )),
            None,
            None,
        )
        .await
        .unwrap();
    assert!(
        try_advance_agent(
            &store,
            "cleared-reentry",
            1,
            "codex",
            "default",
            Some("root-one")
        )
        .await
        .is_err()
    );
    let rows = store.load_restore_index().await.unwrap();
    assert_eq!(
        rows.iter()
            .find(|r| r.meta.id == "cleared-reentry")
            .unwrap()
            .meta
            .active_agent_no,
        2
    );
    assert_eq!(
        rows.iter()
            .find(|r| r.meta.id == "duplicate-root")
            .unwrap()
            .meta
            .active_agent_no,
        1
    );
}
#[cfg(test)]
#[tokio::test]
async fn advance_cannot_resurrect_cleared_or_duplicate_native() {
    advance_cannot_resurrect_cleared_native_contract("sqlite::memory:").await;
}
#[cfg(test)]
#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture; just test-postgres"]
async fn postgres_advance_cannot_resurrect_cleared_or_duplicate_native() {
    advance_cannot_resurrect_cleared_native_contract(
        &std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap(),
    )
    .await;
}

#[cfg(test)]
async fn durable_fence_capacity_contract(url: &str) {
    use crate::store::fixtures::{advance_agent, session};
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect(url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let id = "capacity";
    let key = "session_cleared_native:capacity";
    store.insert_session(&session(id)).await.unwrap();
    store
        .update_agent_session_id(id, Some("retired-root"))
        .await
        .unwrap();
    for n in 2..=5 {
        advance_agent(&store, id, n, "codex", "default", None).await;
    }
    for n in 0..12 {
        let native = format!("root-{n}");
        store
            .update_agent_session_id(id, Some(&native))
            .await
            .unwrap();
        store
            .clear_agent_session_id(id, key, &serde_json::json!([native]))
            .await
            .unwrap();
    }
    let ids: Vec<String> =
        serde_json::from_value(store.get_setting(key).await.unwrap().unwrap()).unwrap();
    assert_eq!(
        ids,
        (2..12).map(|n| format!("root-{n}")).collect::<Vec<_>>()
    );
    assert_eq!(
        store.load_restore_index().await.unwrap()[0]
            .meta
            .agent_count,
        5
    );
    // Rollover did not discard the retired agent's retained native root.
    advance_agent(&store, id, 1, "codex", "default", Some("retired-root")).await;
}
#[cfg(test)]
#[tokio::test]
async fn rollover_fence_uses_durable_agent_count() {
    durable_fence_capacity_contract("sqlite::memory:").await;
}
#[cfg(test)]
#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture; just test-postgres"]
async fn postgres_rollover_fence_uses_durable_agent_count() {
    durable_fence_capacity_contract(&std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap()).await;
}
