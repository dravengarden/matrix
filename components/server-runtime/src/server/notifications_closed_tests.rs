//! Closing a notice whose delivery was never confirmed.

use super::*;
use crate::admin::AdminRole;
use crate::product_auth::ProductPrincipal;
use crate::prompt_origin::RequestCaller;
use crate::server::capability_exposure::test_support::OWNER_ID;
use crate::server::peer_notices::tests::fixture;
use crate::store::{ECHO_UNREADABLE, NewPeerNotice, NoticeDeliveryState, PeerNoticeKind};

const NOTICE: &str = "session-notice:child:p";

fn by(caller: RequestCaller, user_id: &str) -> AuthenticatedProductRequest {
    AuthenticatedProductRequest {
        principal: ProductPrincipal {
            user_id: user_id.into(),
            username: "reader".into(),
            role: AdminRole::Owner,
        },
        caller,
        cookie_session: None,
        device_identity: None,
        permissions: None,
    }
}

fn owner() -> AuthenticatedProductRequest {
    by(RequestCaller::Person, OWNER_ID)
}

async fn close(
    state: &Arc<AppState>,
    request: AuthenticatedProductRequest,
    session: &str,
    (notice, marker): (&str, &str),
) -> StatusCode {
    let body = Acknowledge {
        task_key: format!("{NOTICE_CLOSED}{notice}"),
        marker: marker.into(),
    };
    let request = Extension(request);
    let path = Path(session.to_owned());
    acknowledge(State(state.clone()), request, path, Json(body))
        .await
        .status()
}

#[tokio::test]
async fn only_the_owner_closes_and_only_a_notice_without_a_readable_echo() {
    let fixture = fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    for id in ["parent", "child"] {
        fixture.add(id, "claude-code", false).await;
    }
    let unread = (NOTICE, ECHO_UNREADABLE);
    let refused = close(state, owner(), "parent", unread).await;
    assert_eq!(refused, StatusCode::CONFLICT, "there is no such notice");
    let notice = NewPeerNotice {
        completion_id: NOTICE.into(),
        parent_session_id: "parent".into(),
        notice_kind: PeerNoticeKind::Single,
        membership_available: true,
        member_keys: vec!["child:p".into()],
        startup_failure_json: None,
        clear_generation: 0,
        notice_text: "done".into(),
        now_ms: 1,
    };
    store.record_told_peer_notice(&notice, &[]).await.unwrap();
    let refused = close(state, owner(), "parent", unread).await;
    assert_eq!(refused, StatusCode::CONFLICT, "it still waits");
    let lost = (NoticeDeliveryState::Unknown, ECHO_UNREADABLE);
    let settled = store.settle_told_notice("parent", NOTICE, lost, 2);
    assert!(settled.await.unwrap());

    let child = RequestCaller::agent("child");
    for request in [
        by(RequestCaller::Automation, OWNER_ID),
        by(child, OWNER_ID),
        by(RequestCaller::Person, "another-account"),
    ] {
        let refused = close(state, request, "parent", unread).await;
        assert_eq!(refused, StatusCode::FORBIDDEN);
    }
    for (session, notice, status) in [
        ("child", unread, StatusCode::CONFLICT),
        ("parent", (NOTICE, "seen"), StatusCode::BAD_REQUEST),
        (
            "parent",
            ("child:p", ECHO_UNREADABLE),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        assert_eq!(close(state, owner(), session, notice).await, status);
    }
    let closed = || store.task_acknowledgements(OWNER_ID, "parent");
    assert!(closed().await.unwrap().is_empty());

    for _ in 0..2 {
        let done = close(state, owner(), "parent", unread).await;
        assert_eq!(done, StatusCode::NO_CONTENT);
    }
    let key = format!("{NOTICE_CLOSED}{NOTICE}");
    assert_eq!(closed().await.unwrap(), [(key, ECHO_UNREADABLE.to_owned())]);
    // The notice keeps its state, so a late echo still counts.
    assert!(
        store
            .notice_echo_unreadable("parent", NOTICE)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn a_notice_in_another_state_stays_open() {
    let fixture = fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    fixture.add("parent", "claude-code", false).await;
    for (id, end) in [
        ("a", (NoticeDeliveryState::Unknown, "dispatch_unconfirmed")),
        ("b", (NoticeDeliveryState::Consumed, "result_read")),
    ] {
        let completion_id = format!("session-notice:child:{id}");
        let notice = NewPeerNotice {
            completion_id: completion_id.clone(),
            parent_session_id: "parent".into(),
            notice_kind: PeerNoticeKind::Single,
            membership_available: true,
            member_keys: vec![format!("child:{id}")],
            startup_failure_json: None,
            clear_generation: 0,
            notice_text: "done".into(),
            now_ms: 1,
        };
        store.record_told_peer_notice(&notice, &[]).await.unwrap();
        let settled = store.settle_told_notice("parent", &completion_id, end, 2);
        assert!(settled.await.unwrap());
        let refused = close(state, owner(), "parent", (&completion_id, ECHO_UNREADABLE)).await;
        assert_eq!(refused, StatusCode::CONFLICT, "{end:?}");
    }
}
