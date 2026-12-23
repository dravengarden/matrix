//! What the purge of native conversations asks about observed children. One index
//! entry for each child of a session answers it as well as all of its rows do.
use std::collections::BTreeSet;

use super::ObservedRow;
use crate::model::SessionMeta;
use crate::store::native_conversation_purges::NativeConversationReferenceState as State;
use crate::store::{Store, fixtures};

const SESSIONS: usize = 5;
const ROUNDS: usize = 120;
const ACCOUNT: &str = "6f1c1b1e-6f0e-4c55-9d1c-1f6b8f0a7c11";

/// The same numbers on every machine.
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).unwrap() % limit
    }
}

/// Antigravity is the only Provider whose conversations are purged. The last
/// session belongs to another one.
fn provider(session: usize) -> &'static str {
    if session + 1 == SESSIONS {
        "codex"
    } else {
        "antigravity"
    }
}

/// Every fourth name is not a conversation ID.
fn child(number: usize) -> String {
    if number.is_multiple_of(4) {
        format!("task-{number}")
    } else {
        uuid::Uuid::from_u128(0x4000_8000_0000_0000_0000 + number as u128).to_string()
    }
}

async fn references(store: &Store, provider: &str, child: &str) -> bool {
    let state = store
        .check_native_conversation_references("hawk", provider, ACCOUNT, "no-session", child)
        .await
        .unwrap();
    match state {
        State::RetainedByLiveSession => true,
        State::Unreferenced => false,
        other => panic!("{other:?}"),
    }
}

async fn contract(store: &Store) {
    store.migrate().await.unwrap();
    for session in 0..SESSIONS {
        let id = format!("sess-c{session}");
        let meta = SessionMeta {
            provider: provider(session).into(),
            provider_account_id: ACCOUNT.to_owned().try_into().unwrap(),
            machine_id: "hawk".into(),
            ..fixtures::session(&id)
        };
        store.insert_session(&meta).await.unwrap();
    }
    let mut numbers = Numbers(20_261_225);
    let mut index: BTreeSet<(usize, String)> = BTreeSet::new();
    for round in 1..=ROUNDS {
        let session = numbers.below(SESSIONS);
        let session_id = format!("sess-c{session}");
        if numbers.below(12) == 0 {
            store.delete_subagent_events(&session_id).await.unwrap();
            index.retain(|(owner, _)| *owner != session);
        } else {
            let child_id = child(numbers.below(16));
            let row = |seq| ObservedRow {
                session_id: session_id.clone(),
                child_id: child_id.clone(),
                seq,
                ts_ms: 1,
                worker_epoch: "epoch".into(),
                runtime_seq: i64::try_from(round).unwrap(),
                payload: serde_json::json!({"sessionUpdate": "tool_call_update"}),
            };
            let first = i64::try_from(numbers.below(3)).unwrap() + 1;
            store
                .upsert_subagent_events(&[row(first), row(first + 1)])
                .await
                .unwrap();
            index.insert((session, child_id));
        }
        let asked = child(numbers.below(16));
        for name in ["antigravity", "codex"] {
            let indexed = index
                .iter()
                .any(|(owner, child)| provider(*owner) == name && *child == asked);
            assert_eq!(references(store, name, &asked).await, indexed, "{round}");
        }
    }
    // The end of a session gives its children to the purge.
    for session in 0..SESSIONS {
        assert!(index.iter().any(|(owner, _)| *owner == session));
        let session_id = format!("sess-c{session}");
        store.delete_session(&session_id).await.unwrap();
        assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
        let given: BTreeSet<_> = store
            .list_due_native_conversation_purges(i64::MAX, 32)
            .await
            .unwrap()
            .into_iter()
            .filter(|row| row.source_session_id == session_id)
            .map(|row| row.native_conversation_id)
            .collect();
        let expected: BTreeSet<_> = index
            .iter()
            .filter(|(owner, child)| {
                *owner == session
                    && provider(session) == "antigravity"
                    && uuid::Uuid::parse_str(child).is_ok()
            })
            .map(|(_, child)| child.clone())
            .collect();
        assert_eq!(given, expected, "{session_id}");
    }
}

async fn check(url: &str) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect(url, root.path().join("artifacts"))
        .await
        .unwrap();
    contract(&store).await;
}

#[tokio::test]
async fn sqlite_one_entry_per_child_answers_the_purge() {
    check("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_one_entry_per_child_answers_the_purge() {
    let (_, url) = std::env::vars()
        .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
        .expect("the PostgreSQL gate names an isolated empty database");
    check(&url).await;
}
