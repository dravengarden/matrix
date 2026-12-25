//! An approved call that is not admitted yet, and approvals of sessions that have moved.
use super::tests::{decide, decided, new, open, record};
use super::*;
use crate::{
    managed_calls::{Request, lifecycle::Record},
    store::{
        fixtures::session,
        managed_calls::Leased,
        session_fence::{HAS_MOVED, is_fenced_session_error},
    },
};

fn call(id: &str, parent: &str, child: &str, request: &str) -> (Record, Request) {
    let request = serde_json::json!({
        "schema": 1, "request_id": request, "purpose": "review", "instruction": "check",
        "context": {"scope": "current-worktree"}, "access": "read-only",
        "conversation": {"mode": "fresh"},
    });
    let request = Request::parse(request.to_string().as_bytes()).unwrap();
    let record = serde_json::from_value(serde_json::json!({
        "schema": 1, "call_id": id, "request_id": request.request_id,
        "request_digest": request.digest(), "provider": "codex", "purpose": "review",
        "access": "read-only", "labels": {},
        "placement": {"service_id": "s", "parent_session_id": parent, "parent_revision": "r",
            "machine_id": "host-a", "workspace_id": "w", "cwd": "/w"},
        "child_session_id": child, "state": "queued", "revision": 1,
        "created_at_ms": 1, "updated_at_ms": 1,
    }));
    (record.unwrap(), request)
}

async fn admit(
    store: &Store,
    (record, request): &(Record, Request),
    leased: Leased<'_>,
) -> Result<String> {
    let admitted = store.admit_leased_managed_call(record, request, None, leased);
    admitted.await.map(|call| call.call_id)
}

fn launch(approval: &str) -> Leased<'_> {
    Leased {
        parent: true,
        child: false,
        approval: Some(approval),
    }
}

async fn approved(store: &Store, parent: &str, id: &str) {
    record(store, &new(id, parent, id, "fp", true)).await;
    decided(store, parent, &[decide(id, ApprovalDecision::Once)]).await;
}

async fn withdraw(store: &Store, parent: &str, id: &str) -> DeferredSettlement {
    let notice = ApprovalNoticeInput {
        notice_text: "cancelled".into(),
        clear_generation: 0,
    };
    let withdrawn = store.withdraw_deferred_approval(parent, id, &notice, 3_000);
    withdrawn.await.unwrap()
}

pub(super) async fn launches(url: &str) {
    let (store, _dir) = open(url).await;
    store.insert_session(&session("p")).await.unwrap();
    for id in ["a", "b"] {
        approved(&store, "p", id).await;
    }
    assert!(store.has_open_approval("p").await.unwrap());

    // It is for one request only.
    let other = admit(&store, &call("c", "p", "k", "b"), launch("apr-a")).await;
    assert_eq!(other.unwrap_err().to_string(), WITHDRAWN);

    // Taken back first: there is no call, and the agent is told once.
    assert_eq!(
        withdraw(&store, "p", "apr-a").await,
        DeferredSettlement::Settled
    );
    assert_eq!(
        withdraw(&store, "p", "apr-a").await,
        DeferredSettlement::NotPending
    );
    let late = admit(&store, &call("c", "p", "k", "a"), launch("apr-a")).await;
    assert_eq!(late.unwrap_err().to_string(), WITHDRAWN);
    let row = store.managed_call_approval("p", "apr-a").await.unwrap();
    let row = row.unwrap();
    assert_eq!(row.decision, Some(ApprovalDecision::Decline));
    assert_eq!(
        row.deferred_dispatch_state,
        Some(DeferredDispatchState::Notified)
    );
    let notices = store.unsettled_approval_notices_page(None, 10);
    assert_eq!(notices.await.unwrap().len(), 1);

    // The call first: then it is too late.
    let new = call("c", "p", "k", "b");
    assert_eq!(admit(&store, &new, launch("apr-b")).await.unwrap(), "c");
    assert_eq!(
        withdraw(&store, "p", "apr-b").await,
        DeferredSettlement::NotPending
    );
    for (session, found) in [("p", true), ("k", true), ("x", false)] {
        let call = store.managed_call_of(session, "c").await.unwrap();
        assert_eq!(call.is_some(), found, "{session}");
    }
    let settled = store.settle_deferred_approval_dispatched("p", "apr-b", "fp", "c", 4_000);
    assert!(settled.await.unwrap());
    assert!(!store.has_open_approval("p").await.unwrap());
}

#[tokio::test]
async fn a_launch_and_its_withdrawal_exclude_each_other() {
    launches("sqlite::memory:").await;
}

async fn marked(store: &Store, state: &str) {
    let mark = format!(
        "UPDATE settings SET value='{{\"state\":\"{state}\",\"generation\":1}}' \
         WHERE substr(key, 1, 15)='session_ledger:'"
    );
    store.execute_for_test(&mark).await.unwrap();
}

#[tokio::test]
async fn only_a_session_that_has_moved_gets_leased_calls_and_approvals() {
    let (store, _dir) = open("sqlite::memory:").await;
    for id in ["p", "k", "hub"] {
        store.insert_session(&session(id)).await.unwrap();
    }
    for id in ["p", "k"] {
        store.fence_session_for_test(id).await.unwrap();
    }
    let ask = |id: &str| new(id, "p", id, "fp", true);
    let both = Leased {
        parent: true,
        child: true,
        approval: None,
    };
    marked(&store, "moving").await;
    let no = store.record_approval_of_actor(&ask("a")).await.unwrap();
    assert_eq!(no, RecordApprovalOutcome::ParentHasMoved);
    let no = admit(&store, &call("c", "p", "k", "r"), both).await;
    assert_eq!(no.unwrap_err().to_string(), HAS_MOVED);

    marked(&store, "moved").await;
    let no = store.record_pending_approval(&ask("a")).await.unwrap();
    assert_eq!(no, RecordApprovalOutcome::ParentHasMoved);
    let yes = store.record_approval_of_actor(&ask("a")).await.unwrap();
    assert!(matches!(yes, RecordApprovalOutcome::Recorded { .. }));

    // Each end needs its own lease.
    let new = call("c", "p", "k", "r");
    for (leased, refusal) in [
        (Leased::default(), HAS_MOVED),
        (
            Leased {
                child: true,
                ..Leased::default()
            },
            HAS_MOVED,
        ),
        (
            Leased {
                parent: true,
                ..Leased::default()
            },
            "managed child unavailable or incompatible",
        ),
    ] {
        let no = admit(&store, &new, leased).await;
        assert_eq!(no.unwrap_err().to_string(), refusal, "{leased:?}");
    }
    admit(&store, &new, both).await.unwrap();
    let of_hub = call("h", "hub", "k", "r");
    let child = Leased {
        child: true,
        ..Leased::default()
    };
    // One child has one open call.
    assert!(admit(&store, &of_hub, child).await.is_err());

    // The fences are back.
    for id in ["p", "k"] {
        let write = format!("UPDATE sessions SET queue='[{{}}]' WHERE id='{id}'");
        let error = store.execute_for_test(&write).await.unwrap_err();
        assert!(is_fenced_session_error(&error), "{id}");
    }
}
