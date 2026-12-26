use serde_json::json;

use super::*;
use crate::account_controls::AccountState;
use crate::managed_calls::Request;
use crate::managed_calls::service::{Choice, Ledger};
use crate::provider_account::ProviderAccountId;
use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};
use crate::server::managed_calls::runner::lost_prompt::tests::running_with;
use crate::server::peer_notices::tests::{fixture, restore_loaded};
use crate::store::account_controls::StateChange;

pub(in crate::server::managed_calls) const ACCOUNT: &str = "55555555-5555-4555-8555-000000000001";

/// Limit the Gemini models of [`ACCOUNT`] until then.
pub(in crate::server::managed_calls) async fn limit_gemini(state: &AppState, until: i64) {
    let change = StateChange {
        account_id: ACCOUNT,
        owner_user_id: OWNER_ID,
        provider_id: "antigravity",
        state: AccountState::RateLimited,
        reason: "rate_limited:gemini",
        until_ms: Some(until),
        expected_revision: None,
        fence: None,
        now_ms: chrono::Utc::now().timestamp_millis(),
    };
    let store = state.store.as_ref().unwrap();
    store.set_account_state(&change).await.unwrap().unwrap();
    let controls = crate::server::provider_accounts::controls::of(&state.accounts).unwrap();
    controls.refresh().await.unwrap();
}

/// Two identical reviews: the second waits for the result of the first.
pub(in crate::server::managed_calls) struct Reviews {
    pub fixture: Fixture,
    pub original: Record,
    pub waiting: Record,
}

impl Reviews {
    pub async fn new() -> Self {
        let fixture = fixture().await;
        let parent = fixture.add("parent", "codex", false).await;
        fixture.add("child", "codex", false).await;
        let store = fixture.state.store.clone().unwrap();
        let ledger = Ledger::for_parent(store.clone(), "service", &parent).unwrap();
        let mut calls = Vec::new();
        for (call, child) in [("original", "source-child"), ("waiting", "child")] {
            let request = json!({"schema": 1, "request_id": call, "purpose": "review",
                "instruction": "check", "context": {"scope": "current-worktree"},
                "access": "read-only", "conversation": {"mode": "fresh"}});
            let request = Request::parse(request.to_string().as_bytes()).unwrap();
            let choice = Choice::explicit();
            let admitted = ledger.admit("codex", &request, call, child, &choice);
            let admitted = admitted.await.unwrap();
            let claimed = ledger.claim(&admitted.call_id, "workshop", "1.0.0", "generation");
            let (record, _) = claimed.await.unwrap().unwrap();
            store.reserve_review_input(&record, "same").await.unwrap();
            calls.push(record);
        }
        let waiting = calls.pop().unwrap();
        let original = calls.pop().unwrap();
        Self {
            fixture,
            original,
            waiting,
        }
    }

    /// The original ends without a result.
    pub async fn end_original(&self) {
        let mut ended = self.original.clone();
        ended.state = State::Failed;
        ended.revision += 1;
        ended.finished_at_ms = Some(ended.updated_at_ms);
        ended.error = Some(crate::managed_calls::lifecycle::CallError::new("x", None));
        let store = self.fixture.state.store.as_ref().unwrap();
        let ended = store.advance_managed_call(&self.original, &ended).await;
        assert!(ended.unwrap());
    }
}

#[tokio::test]
async fn a_call_whose_prompt_waits_for_a_quota_says_so_and_is_not_running() {
    let call = running_with("antigravity").await;
    let state = &call.fixture.state;
    let store = state.store.as_ref().unwrap();
    let rows = store.load_all().await.unwrap();
    let mut child = rows.into_iter().find(|row| row.meta.id == "child").unwrap();
    child.meta.provider_account_id = ProviderAccountId::try_from(ACCOUNT.to_owned()).unwrap();
    child.config_preferences = json!({"model": "gemini-4-neon"});
    let queued = json!({"id": "row", "text": "check", "cmid": cmid("call")});
    child.queue.push(serde_json::from_value(queued).unwrap());
    restore_loaded(&state.hub, child);

    let free = envelope(state, &call.record).await;
    assert_eq!(
        (&free["state"], free.get("waiting_for")),
        (&json!("running"), None)
    );

    let until = chrono::Utc::now().timestamp_millis() + 7_200_000;
    limit_gemini(state, until).await;
    let waits = json!({"kind": "quota", "quota_group": "gemini", "until_ms": until});
    let held = envelope(state, &call.record).await;
    assert_eq!(
        (&held["state"], &held["waiting_for"]),
        (&json!("queued"), &waits)
    );
    let mut row = json!(call.record.summary());
    add(state, &call.record, &mut row).await;
    assert_eq!(
        (&row["state"], &row["waiting_for"]),
        (&json!("queued"), &waits)
    );

    // Once the prompt has left, the agent runs, whatever limit comes later.
    assert!(state.hub.discard_managed_prompt("child", "call"));
    let sent = envelope(state, &call.record).await;
    assert_eq!(
        (&sent["state"], sent.get("waiting_for")),
        (&json!("running"), None)
    );
}

#[tokio::test]
async fn a_review_that_an_earlier_one_will_answer_names_it() {
    let reviews = Reviews::new().await;
    let state = &reviews.fixture.state;
    let waiting = envelope(state, &reviews.waiting).await;
    let source = json!({"kind": "call", "call_id": "original"});
    assert_eq!(
        (&waiting["state"], &waiting["waiting_for"]),
        (&json!("starting"), &source)
    );
    assert!(
        envelope(state, &reviews.original)
            .await
            .get("waiting_for")
            .is_none()
    );
    let mut cancelled = reviews.waiting.clone();
    cancelled.cancel_requested_at_ms = Some(1);
    assert!(
        envelope(state, &cancelled)
            .await
            .get("waiting_for")
            .is_none()
    );
}
