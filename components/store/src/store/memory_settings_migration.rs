//! Startup data migration to the canonical Tools document key `memory`.
//! Both the document and its digest-bound turn limit are rewritten in one
//! transaction, before Hub settings are loaded. No legacy key is read by the
//! running Controller.

use std::collections::HashMap;

use anyhow::Result;
use serde_json::Value;

use super::{StorageBackend, Store, observed_sql as sql};
use crate::model::settings_keys::{
    AGENT_TOOLS_PREFIX, AGENT_TURN_BUDGET_PREFIX, SESSION_TOOLS_PREFIX, SESSION_TURN_BUDGET_PREFIX,
};
use matrix_wire::managed_calls::canonical_digest;

const SELECT: &str = "SELECT key, value FROM settings WHERE key LIKE 'agent_tools:%' \
    OR key LIKE 'session_tools:%' OR key LIKE 'agent_turn_budget:%' \
    OR key LIKE 'session_turn_budget:%'";

fn budget_key(key: &str) -> Option<String> {
    [
        (AGENT_TOOLS_PREFIX, AGENT_TURN_BUDGET_PREFIX),
        (SESSION_TOOLS_PREFIX, SESSION_TURN_BUDGET_PREFIX),
    ]
    .into_iter()
    .find_map(|(tools, budget)| key.strip_prefix(tools).map(|id| format!("{budget}{id}")))
}

fn updates(rows: Vec<(String, Value)>) -> Vec<(String, Value)> {
    let rows: HashMap<_, _> = rows.into_iter().collect();
    let mut updates = Vec::new();
    for (key, previous) in &rows {
        let Some(budget_key) = budget_key(key) else {
            continue;
        };
        if previous["schema"] != 1 || previous.get("matrix").is_none() {
            continue;
        }
        let mut document = previous.clone();
        let Some(fields) = document.as_object_mut() else {
            continue;
        };
        let Some(memory) = fields.shift_remove("matrix") else {
            continue;
        };
        // An already present canonical key is never overwritten.
        fields.entry("memory").or_insert(memory);
        if let Some(budget) = rows.get(&budget_key).filter(|value| !value.is_null()) {
            let mut migrated = Value::Null;
            if budget["document"] == canonical_digest(previous) {
                migrated = budget.clone();
                migrated["document"] = canonical_digest(&document).into();
            }
            // An orphaned limit must not spring back to life because its
            // digest happens to match the newly renamed document.
            updates.push((budget_key, migrated));
        }
        updates.push((key.clone(), document));
    }
    updates
}

/// Idempotent data-only migration; `SQLx` schema migrations run first. Use the
/// same canonical JSON digest as the Tools policy owner on both databases.
pub(super) async fn run(store: &Store) -> Result<()> {
    match &store.backend {
        StorageBackend::Postgres(storage) => {
            let mut tx = sql::begin(&storage.pool).await?;
            let rows = sql::query_as(&format!("{SELECT} FOR UPDATE"))
                .fetch_all(&mut *tx)
                .await?;
            for (key, value) in updates(rows) {
                sql::query("UPDATE settings SET value = $2 WHERE key = $1")
                    .bind(key)
                    .bind(value)
                    .execute(&mut *tx)
                    .await?;
            }
            sql::commit(tx).await?;
        }
        StorageBackend::Sqlite(storage) => {
            let mut tx = sql::immediate(&storage.pool, "memory_settings_migration").await?;
            let rows = sql::query_as(SELECT).fetch_all(&mut *tx).await?;
            for (key, value) in updates(rows) {
                sql::query("UPDATE settings SET value = ?2 WHERE key = ?1")
                    .bind(key)
                    .bind(value)
                    .execute(&mut *tx)
                    .await?;
            }
            sql::commit(tx).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    async fn contract(url: &str) {
        let root = tempfile::tempdir().unwrap();
        let store = Store::connect_without_template(url, root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let old =
            json!({"schema":1,"matrix":{"tools":false,"recall":false},"calls":{"enabled":false}});
        let current =
            json!({"schema":1,"memory":{"tools":false,"recall":false},"calls":{"enabled":false}});
        let bound = json!({"max_per_turn":8,"document":canonical_digest(&old)});
        let rebound = json!({"max_per_turn":8,"document":canonical_digest(&current)});
        let stale = json!({"max_per_turn":64,"document":canonical_digest(&current)});
        let effort = json!({"gpt_effort":"standard"});
        let cases = [
            ("agent_tools:zion-test", &old, &current),
            ("agent_turn_budget:zion-test", &bound, &rebound),
            ("agent_review_effort:zion-test", &effort, &effort),
            ("session_tools:sess-zion-test", &old, &current),
            ("session_turn_budget:sess-zion-test", &stale, &Value::Null),
            ("session_tools:sess-zion-current", &current, &current),
            ("session_turn_budget:sess-zion-current", &rebound, &rebound),
        ];
        for (key, before, _) in cases {
            store.put_setting(key, before).await.unwrap();
        }
        for _ in 0..2 {
            store.migrate().await.unwrap();
            for (key, _, after) in cases {
                assert_eq!(
                    store.get_setting(key).await.unwrap().unwrap_or(Value::Null),
                    *after,
                    "{key}"
                );
            }
        }
    }

    #[tokio::test]
    async fn sqlite_memory_tools_migrate_without_widening_or_losing_settings() {
        contract("sqlite::memory:").await;
    }

    #[tokio::test]
    #[ignore = "run with just test-postgres in a disposable database"]
    async fn postgres_memory_tools_migrate_without_widening_or_losing_settings() {
        contract(&std::env::var("COWBOY_TEST_POSTGRES_URL").expect("isolated database URL")).await;
    }
}
