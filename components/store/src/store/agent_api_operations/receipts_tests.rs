//! The answers of every statement on the receipts, from both backends.
use std::path::Path;

use serde_json::{Value, json};

use super::Admission;
use crate::store::{StorageBackend, Store};

const START: (i64, String, String) = (i64::MAX, String::new(), String::new());

async fn admit(store: &Store, key: [&str; 3], hash: &str) -> Admission {
    let [owner, session, operation] = key;
    store
        .admit_agent_operation(owner, session, operation, hash)
        .await
        .unwrap()
}

async fn finish(store: &Store, key: [&str; 3], result: &Value) -> Result<(), String> {
    let [owner, session, operation] = key;
    store
        .finish_agent_operation(owner, session, operation, result)
        .await
        .map_err(|error| error.to_string())
}

async fn receipt(store: &Store, key: [&str; 3]) -> Option<Option<Value>> {
    let [owner, session, operation] = key;
    store
        .agent_operation_receipt(owner, session, operation)
        .await
        .unwrap()
}

async fn reopen(
    store: &Store,
    key: [&str; 3],
    previous: &Value,
    hash: &str,
) -> Result<bool, String> {
    let [owner, session, operation] = key;
    store
        .retry_unsent_superagent_operation(owner, session, operation, previous, hash)
        .await
        .map_err(|error| error.to_string())
}

async fn activity(store: &Store, owner: &str, before: &(i64, String, String)) -> Vec<Value> {
    store.superagent_activity(owner, before).await.unwrap()
}

async fn contract(url: &str) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect(url, root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let sqlite = matches!(store.backend, StorageBackend::Sqlite(_));

    // The session does not have to exist, and each part of the key counts.
    let key = ["owner", "no-such-session", "send:1"];
    assert_eq!(admit(&store, key, "h").await, Admission::New);
    assert_eq!(admit(&store, key, "h").await, Admission::Existing(None));
    assert_eq!(admit(&store, key, "other").await, Admission::Conflict);
    for other in [
        ["else", key[1], key[2]],
        ["owner", "else", key[2]],
        ["owner", key[1], "send:2"],
    ] {
        assert_eq!(receipt(&store, other).await, None);
        let refused = finish(&store, other, &json!({})).await;
        assert_eq!(refused.unwrap_err(), "Agent operation was not pending");
    }

    // The first answer stays, also a null, which is not the same as no answer.
    assert_eq!(receipt(&store, key).await, Some(None));
    finish(&store, key, &json!({"z": 1, "a": "ä\u{0}"}))
        .await
        .unwrap();
    let refused = finish(&store, key, &json!({"late": true})).await;
    assert_eq!(refused.unwrap_err(), "Agent operation was not pending");
    let saved = json!({"a": "ä\u{0}", "z": 1});
    assert_eq!(receipt(&store, key).await, Some(Some(saved.clone())));
    assert_eq!(
        admit(&store, key, "h").await,
        Admission::Existing(Some(saved))
    );
    assert_eq!(admit(&store, key, "other").await, Admission::Conflict);
    let null = ["owner", "s", "null"];
    admit(&store, null, "h").await;
    finish(&store, null, &Value::Null).await.unwrap();
    assert_eq!(receipt(&store, null).await, Some(Some(Value::Null)));

    reservations(&store).await;
    supervisions(&store, sqlite).await;
}

/// Only a supervision that is proven unsent is reopened, and only once.
async fn reservations(store: &Store) {
    let unsent = json!({"status": "not_dispatched", "turn_seq": 1});
    let not_unsent = "not an unsent supervision reservation";
    let key = ["owner", "worker", "sa-follow-0"];
    for (wrong, previous) in [
        (["owner", "worker", "send:1"], &unsent),
        (key, &json!({"status": "accepted"})),
        (key, &json!({})),
        (key, &Value::Null),
    ] {
        let refused = reopen(store, wrong, previous, "new").await;
        assert_eq!(refused.unwrap_err(), not_unsent);
    }
    // Unknown, pending, answered in another way, or of somebody else.
    assert_eq!(reopen(store, key, &unsent, "new").await, Ok(false));
    admit(store, key, "old").await;
    assert_eq!(reopen(store, key, &unsent, "new").await, Ok(false));
    finish(store, key, &unsent).await.unwrap();
    let other_turn = json!({"status": "not_dispatched", "turn_seq": 2});
    assert_eq!(reopen(store, key, &other_turn, "new").await, Ok(false));
    let foreign = ["else", "worker", "sa-follow-0"];
    assert_eq!(reopen(store, foreign, &unsent, "new").await, Ok(false));
    assert_eq!(receipt(store, key).await, Some(Some(unsent.clone())));

    assert_eq!(reopen(store, key, &unsent, "new").await, Ok(true));
    assert_eq!(reopen(store, key, &unsent, "new").await, Ok(false));
    assert_eq!(receipt(store, key).await, Some(None));
    assert_eq!(admit(store, key, "old").await, Admission::Conflict);
    assert_eq!(admit(store, key, "new").await, Admission::Existing(None));
    finish(store, key, &json!({"status": "accepted"}))
        .await
        .unwrap();
}

/// The list goes over all sessions, newest first, and pages without a gap.
async fn supervisions(store: &Store, sqlite: bool) {
    assert_eq!(activity(store, "lister", &START).await, Vec::<Value>::new());
    for (session, operation, at) in [
        ("b", "sa-1", 10),
        ("a", "sa-1", 10),
        ("a", "sa-2", 10),
        ("a", "sa-0", 20),
        ("a", "send:1", 30),
        ("a", "sax", 30),
        ("a", "SA-upper", 5),
    ] {
        admit(store, ["lister", session, operation], "h").await;
        store
            .execute_for_test(&format!(
                "UPDATE agent_api_operations SET created_at_ms={at} \
                 WHERE owner_user_id='lister' AND parent_session_id='{session}' \
                 AND operation_id='{operation}'"
            ))
            .await
            .unwrap();
    }
    let done = json!({"status": "accepted"});
    finish(store, ["lister", "a", "sa-2"], &done).await.unwrap();

    let row = |session: &str, operation: &str, at: i64, result: Value| {
        json!({
            "session_id": session, "operation": operation, "created_at_ms": at, "result": result,
        })
    };
    let mut expected = vec![
        row("a", "sa-0", 20, Value::Null),
        row("a", "sa-2", 10, done),
        row("b", "sa-1", 10, Value::Null),
        row("a", "sa-1", 10, Value::Null),
    ];
    if sqlite {
        // LIKE ignores case there. No code of Matrix makes such an ID.
        expected.push(row("a", "SA-upper", 5, Value::Null));
    }
    assert_eq!(activity(store, "lister", &START).await, expected);
    for (index, last) in expected.iter().enumerate() {
        let cursor = (
            last["created_at_ms"].as_i64().unwrap(),
            last["operation"].as_str().unwrap().to_owned(),
            last["session_id"].as_str().unwrap().to_owned(),
        );
        assert_eq!(
            activity(store, "lister", &cursor).await,
            expected[index + 1..]
        );
    }
}

#[tokio::test]
async fn sqlite_answers() {
    contract("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_answers() {
    let (_, url) = std::env::vars()
        .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
        .expect("the PostgreSQL gate names an isolated empty database");
    contract(&url).await;
}

fn files_with(directory: &Path, statements: &[String], found: &mut Vec<String>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files_with(&path, statements, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let text = std::fs::read_to_string(&path).unwrap();
            if statements.iter().any(|statement| text.contains(statement)) {
                found.push(path.file_name().unwrap().to_string_lossy().into_owned());
            }
        }
    }
}

/// A move closes the table. Whatever reads it elsewhere would then see an old
/// state without an error.
#[test]
fn the_statements_on_receipts_are_in_known_files() {
    let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
    let statements = ["FROM", "INTO", "UPDATE", "JOIN", "TABLE"]
        .map(|verb| format!("{verb} agent_api_{}", "operations"));
    let mut found = Vec::new();
    for directory in ["components", "src"] {
        files_with(&root.join(directory), &statements, &mut found);
    }
    found.sort();
    assert_eq!(
        found,
        [
            // Asks for the mark of the holds in its own statements.
            "account_controls.rs",
            // A test in which the receipt of an open interrupt is gone.
            "actor_tests.rs",
            // The mark of the sign-ins, which a move of the receipts leaves alone.
            "admin.rs",
            "agent_api_operations.rs",
            // Reads the mark of the approvals.
            "approvals.rs",
            "auth_start_tests.rs",
            // A mark for each session that moved by itself.
            "by_session.rs",
            // Reads the mark of the notices.
            "conversation.rs",
            // The catalog's own marks, which a move of the receipts leaves alone.
            "copy.rs",
            // The guards of moved rows look at the marks.
            "fences.rs",
            "file.rs",
            "file_tests.rs",
            "ledger.rs",
            "ledger_place.rs",
            // Tests that read or write the marks of the holds and of the Machines.
            "ledger_tests.rs",
            "ledger_tests.rs",
            "lost_sign_ins.rs",
            "model_audit_tests.rs",
            // Reads the marks of moved work.
            "moved.rs",
            // The catalog's tests, which read and break its own marks.
            "orders.rs",
            "place_tests.rs",
            // Reads the mark of the notices, like the catalog its own.
            "projection.rs",
            // Writes the mark of moved tasks, to see that their session stays.
            "reads_tests.rs",
            "receipts_tests.rs",
            "rehearsal_tests.rs",
            // A test of those marks.
            "restored.rs",
            // The way back of the creation receipts reads the mark of their own move.
            "settle.rs",
            // A start of the server that finds the mark of an open move.
            "startup.rs",
            // A test that changes the note of the library's move.
            "switch.rs",
            // Takes the mark of the holds out, as in an older copy.
            "test_home.rs",
            // The library's tests with the mark of an open move, and the tests of the local
            // operator and of the alarm with the mark of lost holds.
            "tests.rs",
            "tests.rs",
            "tests.rs",
        ]
    );
}
