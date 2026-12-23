//! Evals takes what a domain keeps from that domain.
use serde_json::json;

use crate::store::Store;
use crate::store::eval_facts::EvalsMode;
use crate::store::fixtures::session;

/// SQL here may name only the tables of Evals itself. A table of another domain
/// would still answer after that domain has moved, only with old rows.
#[test]
fn evals_reads_no_table_of_another_domain() {
    let sources = [
        ("account_windows.rs", include_str!("account_windows.rs")),
        ("context.rs", include_str!("context.rs")),
        ("mod.rs", include_str!("mod.rs")),
        ("prices.rs", include_str!("prices.rs")),
        ("requests.rs", include_str!("requests.rs")),
    ];
    for (file, source) in sources {
        let words: Vec<&str> = source.split_whitespace().collect();
        for part in words.windows(3) {
            let (before, pair) = (part[0], &part[1..]);
            if before.ends_with("extract(epoch") {
                continue;
            }
            let table = pair[1].trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_');
            if ["FROM", "JOIN"].contains(&pair[0].trim_start_matches(['(', '"'])) {
                assert!(table.starts_with("eval_"), "{file} reads {table}");
            }
        }
    }
}

async fn origin(store: &Store, id: &str) -> Option<String> {
    let envelope = store.eval_session_envelope(id, None).await.unwrap();
    envelope.session_origin
}

#[tokio::test]
async fn every_way_to_start_a_session_has_its_origin() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    store.set_evals_mode(EvalsMode::Monitor);
    for id in ["alone", "called", "worker", "phase", "created"] {
        store.insert_session(&session(id)).await.unwrap();
    }
    let mut system = session("system");
    system.system = true;
    store.insert_session(&system).await.unwrap();
    let statements = [
        "PRAGMA foreign_keys=OFF",
        "INSERT INTO managed_agent_calls (call_id, parent_session_id, request_id, \
         request_document, child_session_id, state, revision, document, document_sha256) \
         VALUES ('c', 'alone', 'r', '{}', 'called', 'completed', 1, '{}', 's')",
        "INSERT INTO subagent_sessions (subagent_id, parent_session_id, child_session_id, \
         operation_id, args_hash, owner_user_id, provider_account_id, runtime_machine_id, \
         target_machine_id, type_name, role, workspace_mode, state, cleanup_state, created_at_ms, \
         updated_at_ms) VALUES ('s', 'alone', 'worker', 'op', 'h', 'o', 'a', 'hawk', 'hawk', 't', \
         'r', 'share', 'running', 'unconfirmed', 1, 1)",
    ];
    for statement in statements {
        store.execute_for_test(statement).await.unwrap();
    }
    let key = "session_created_by:created";
    store.put_setting(key, &json!("alone")).await.unwrap();
    for (id, expected) in [
        ("alone", "interactive"),
        ("called", "managed_child"),
        ("worker", "managed_child"),
        ("created", "managed_child"),
        ("system", "system"),
    ] {
        assert_eq!(origin(&store, id).await.as_deref(), Some(expected), "{id}");
    }
    assert_eq!(origin(&store, "missing").await, None);
    assert!(!store.session_is_workflow_agent("phase").await.unwrap());
    let calls = store.ended_calls(0, i64::MAX, 10).await.unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        store.last_call_admission().await.unwrap(),
        calls[0].admission_order
    );
}
