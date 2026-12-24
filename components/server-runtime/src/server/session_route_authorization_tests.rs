use super::*;
use crate::product_auth::ProductPrincipal;
use tower::ServiceExt as _;

fn principal(user_id: &str, role: crate::admin::AdminRole) -> ProductPrincipal {
    ProductPrincipal {
        user_id: user_id.to_owned(),
        username: user_id.to_owned(),
        role,
    }
}

fn hub_with_owned_session() -> Hub {
    let hub = Hub::new();
    hub.create_session(crate::core::SessionRegistration {
        id: "sess-5".into(),
        provider: "codex".into(),
        provider_version: String::new(),
        provider_generation_digest: String::new(),
        provider_account_id: crate::provider_account::ProviderAccountId::default(),
        provider_auth_generation: None,
        provider_behavior: None,
        machine_id: "hawk".into(),
        workspace_id: None,
        workspace_name: None,
        workspace_source_path: None,
        execution_binding: None,
        cwd: "/tmp".into(),
        title: String::new(),
        origin: crate::core::SessionOrigin::Web,
        system: false,
        owner_user_id: Some("owner".into()),
        owner_username: None,
    });
    hub
}

/// Runs the check in front of a handler that reads the decoded `Path`, so
/// the test observes what the real extractor would have delivered.
async fn status(hub: Hub, who: ProductPrincipal, method: Method, uri: &str) -> StatusCode {
    let guard = move |request: axum::extract::Request, next: Next| {
        let (hub, who) = (hub.clone(), who.clone());
        async move {
            let path = request.uri().path().to_owned();
            match authorize_session_route(&hub, &who, request.method(), &path) {
                Ok(()) => next.run(request).await,
                Err(status) => status.into_response(),
            }
        }
    };
    let reached = |Path(id): Path<String>| async move {
        assert_eq!(id, "sess-5");
        StatusCode::IM_A_TEAPOT
    };
    Router::new()
        .route("/api/sessions/{id}/prompt", post(reached))
        .route("/api/history/{id}", get(reached))
        .route("/api/sessions/{id}/tasks", get(reached))
        .route(
            "/api/sessions/{id}/tasks/{task_id}/output",
            get(|| async { StatusCode::IM_A_TEAPOT }),
        )
        .route(
            "/api/sessions/{id}/tasks/{task_id}/stop",
            post(|| async { StatusCode::IM_A_TEAPOT }),
        )
        .layer(middleware::from_fn(guard))
        .oneshot(
            axum::http::Request::builder()
                .method(method)
                .uri(uri)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn session_task_routes_allow_owner_views_and_refuse_viewer_stop() {
    use crate::admin::AdminRole::{Operator, Viewer};
    let hub = hub_with_owned_session();
    let path = "/api/sessions/sess-5/tasks/target_bg_command:bg-1";
    for uri in ["/api/sessions/sess-5/tasks", &format!("{path}/output")] {
        assert_eq!(
            status(hub.clone(), principal("owner", Viewer), Method::GET, uri).await,
            StatusCode::IM_A_TEAPOT
        );
        assert_eq!(
            status(hub.clone(), principal("other", Operator), Method::GET, uri).await,
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        status(
            hub,
            principal("owner", Viewer),
            Method::POST,
            &format!("{path}/stop")
        )
        .await,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn a_percent_encoded_id_reaches_the_same_ownership_check() {
    use crate::admin::AdminRole::{Operator, Viewer};
    for (method, uri) in [
        (Method::POST, "/api/sessions/%73ess-5/prompt"),
        (Method::GET, "/api/history/%73ess-5"),
        (Method::POST, "/api/sessions/sess-5/prompt"),
        (Method::GET, "/api/history/sess-5"),
    ] {
        assert_eq!(
            status(
                hub_with_owned_session(),
                principal("other", Viewer),
                method.clone(),
                uri
            )
            .await,
            StatusCode::NOT_FOUND,
            "{uri}"
        );
        assert_eq!(
            status(
                hub_with_owned_session(),
                principal("owner", Operator),
                method,
                uri
            )
            .await,
            StatusCode::IM_A_TEAPOT,
            "{uri}"
        );
    }
}

#[test]
fn undecodable_and_unknown_ids_stop_before_session_handlers() {
    let hub = hub_with_owned_session();
    let who = principal("owner", crate::admin::AdminRole::Owner);
    for path in ["/api/sessions/%ff/prompt", "/api/sessions/sess-404/prompt"] {
        assert_eq!(
            authorize_session_route(&hub, &who, &Method::POST, path),
            Err(StatusCode::NOT_FOUND),
            "{path}"
        );
    }
    assert_eq!(
        authorize_session_route(&hub, &who, &Method::GET, "/api/code/sessions/%ff/tree"),
        Err(StatusCode::NOT_FOUND)
    );
}

#[test]
fn code_routes_keep_workspace_contexts_for_their_own_authority() {
    let hub = hub_with_owned_session();
    let who = principal("owner", crate::admin::AdminRole::Viewer);
    assert_eq!(
        authorize_session_route(
            &hub,
            &who,
            &Method::GET,
            "/api/code/sessions/workspace%3Ahawk%3Acowboy/tree"
        ),
        Ok(())
    );
}

/// A command for a session that the start left out gets 503 and the reason. A
/// person who may not see the session does not learn that it is there.
#[tokio::test]
async fn a_command_for_a_session_that_was_left_out_is_unavailable_with_the_reason() {
    use crate::core::SessionMark;
    let who = |id| principal(id, crate::admin::AdminRole::Operator);
    let answer = |hub: &Hub, who: &ProductPrincipal, method: Method| {
        let path = "/api/sessions/sess-5/prompt";
        let refused = authorize_session_route(hub, who, &method, path).err();
        refused.map(|status| session_refusal(hub, status, path))
    };
    let text = async |refused: Option<Response>| {
        let refused = refused.unwrap();
        let status = refused.status();
        let body = axum::body::to_bytes(refused.into_body(), 4096).await;
        (status, String::from_utf8(body.unwrap().to_vec()).unwrap())
    };
    let unavailable = (StatusCode::SERVICE_UNAVAILABLE, "no ledger".to_owned());
    let unknown = (StatusCode::NOT_FOUND, String::new());

    // The Hub has nothing of it, so it cannot be read either.
    let hub = Hub::new();
    let mut meta = crate::store::fixtures::session("sess-5");
    meta.owner_user_id = Some("owner".into());
    let mark = SessionMark::Unavailable("no ledger".into());
    hub.leave_out("sess-5", Some(meta), mark);
    for method in [Method::GET, Method::POST] {
        assert_eq!(
            text(answer(&hub, &who("owner"), method.clone())).await,
            unavailable
        );
        assert_eq!(text(answer(&hub, &who("other"), method)).await, unknown);
    }

    // Every session is held, and can be read.
    let hub = hub_with_owned_session();
    assert!(answer(&hub, &who("owner"), Method::POST).is_none());
    hub.hold_every_session("no ledger".into());
    assert!(answer(&hub, &who("owner"), Method::GET).is_none());
    assert_eq!(
        text(answer(&hub, &who("owner"), Method::POST)).await,
        unavailable
    );
    assert_eq!(
        text(answer(&hub, &who("other"), Method::POST)).await,
        unknown
    );
}
