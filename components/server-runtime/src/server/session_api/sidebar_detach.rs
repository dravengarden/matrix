//! Owner-scoped, durable sidebar presentation preference.
use super::*;

#[derive(serde::Deserialize)]
pub struct SidebarDetachRequest {
    #[serde(default)]
    detached: Option<bool>,
    parent: Option<String>,
}

/// Change only the presentation of a child in the Sessions sidebar. The
/// creator link, delegation task and native/linked fork remain intact.
pub async fn api_session_sidebar_detach(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    Path(session_id): Path<String>,
    body: Option<Json<SidebarDetachRequest>>,
) -> Response {
    if body
        .as_ref()
        .is_some_and(|Json(request)| request.parent.is_some())
        && !matches!(
            authenticated.caller,
            crate::prompt_origin::RequestCaller::Person
        )
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let preference = match body {
        Some(Json(SidebarDetachRequest {
            parent: Some(parent),
            detached: None,
        })) => serde_json::Value::String(parent),
        Some(Json(SidebarDetachRequest {
            parent: Some(_), ..
        })) => return StatusCode::BAD_REQUEST.into_response(),
        _ => body
            .and_then(|Json(body)| body.detached)
            .unwrap_or(true)
            .into(),
    };
    // Finish the durable write and its projection even if the client closes
    // the menu or disconnects while the write is in flight.
    match tokio::spawn(async move {
        set_sidebar_detached(&state, &authenticated.principal, &session_id, preference).await
    })
    .await
    {
        Ok(response) => response,
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn set_sidebar_detached(
    state: &AppState,
    principal: &ProductPrincipal,
    session_id: &str,
    preference: serde_json::Value,
) -> Response {
    // Order this preference's database writes and Hub projections across
    // simultaneous detach/reattach requests from different devices.
    static WRITES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _write = WRITES.lock().await;
    let Some(info) = state
        .hub
        .session_info(session_id)
        .filter(|info| principal_can_see_session_meta(principal, &info.meta))
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let meta = info.meta;
    if meta.owner_user_id.as_deref() != Some(principal.user_id.as_str())
        || !principal.can_mutate(meta.owner_user_id.as_deref())
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if meta.closing
        || state.hub.session_is_trashed(session_id)
        || state.hub.is_managed_child(session_id)
        || meta.is_orchestrated_child()
    {
        return (StatusCode::CONFLICT, "session cannot be detached").into_response();
    }
    if let Some(parent) = preference.as_str()
        && !state.hub.can_attach_sidebar(session_id, parent)
    {
        return (StatusCode::CONFLICT, "invalid sidebar parent").into_response();
    }
    let key = format!(
        "{}{session_id}",
        crate::core::settings_keys::SESSION_SIDEBAR_DETACHED_PREFIX
    );
    if let Some(store) = state.store.as_ref()
        && let Err(error) = store.put_setting(&key, &preference).await
    {
        tracing::warn!(session = %session_id, %error, "could not save sidebar detach preference");
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if !state.hub.project_sidebar_detached(session_id, preference) {
        // Removal can race the first write before there was a setting in the
        // Hub to tombstone. Never leave a newly written orphaned preference.
        if let Some(store) = state.store.as_ref()
            && let Err(error) = store.put_setting(&key, &serde_json::Value::Null).await
        {
            tracing::warn!(session = %session_id, %error, "could not retire sidebar detach preference");
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        return StatusCode::NOT_FOUND.into_response();
    }
    StatusCode::NO_CONTENT.into_response()
}

#[cfg(test)]
mod tests {
    fn sidebar_principal(id: &str, role: crate::admin::AdminRole) -> super::ProductPrincipal {
        super::ProductPrincipal {
            user_id: id.into(),
            username: id.into(),
            role,
        }
    }

    #[tokio::test]
    async fn sidebar_detach_defaults_persists_and_hydrates_on_restart() {
        use super::*;
        use crate::admin::AdminRole;
        use crate::core::SessionParentRelation;
        use crate::core::settings_keys::*;
        use crate::server::capability_exposure::test_support::OWNER_ID;
        use serde_json::json;
        use tower::ServiceExt as _;

        let fixture = crate::server::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let hub = &state.hub;
        let store = state.store.as_ref().unwrap();
        for id in ["parent", "child", "legacy", "ordinary"] {
            fixture.add(id, "codex", false).await;
        }
        let settings = [
            (format!("{SESSION_CREATED_BY_PREFIX}child"), json!("parent")),
            (
                format!("{SESSION_SPAWNED_FROM_PREFIX}child"),
                json!("old-parent"),
            ),
            (
                format!("{DELEGATION_TASK_PREFIX}child"),
                json!({"planner":"parent","task_id":"t1"}),
            ),
            (
                format!("{SESSION_SPAWNED_FROM_PREFIX}legacy"),
                json!("parent"),
            ),
            (
                format!("{SESSION_CREATED_BY_PREFIX}ordinary"),
                json!("parent"),
            ),
        ];
        for (key, value) in &settings {
            store.put_setting(key, value).await.unwrap();
            hub.set_setting(key.clone(), value.clone());
        }
        hub.refresh_session_sidebar_meta("child");
        let router = Router::new()
            .route(
                "/api/sessions/{id}/sidebar-detach",
                post(api_session_sidebar_detach),
            )
            .layer(Extension(AuthenticatedProductRequest {
                principal: sidebar_principal(OWNER_ID, AdminRole::Owner),
                caller: crate::prompt_origin::RequestCaller::Person,
                cookie_session: None,
                device_identity: None,
                permissions: None,
            }))
            .with_state(state.clone());
        let request = |body: Option<&'static str>| {
            let mut request = axum::http::Request::builder()
                .method("POST")
                .uri("/api/sessions/child/sidebar-detach");
            if body.is_some() {
                request = request.header(header::CONTENT_TYPE, "application/json");
            }
            router
                .clone()
                .oneshot(request.body(Body::from(body.unwrap_or_default())).unwrap())
        };
        let key = format!("{SESSION_SIDEBAR_DETACHED_PREFIX}child");
        let mut frames = hub.subscribe();
        assert_eq!(
            request(None).await.unwrap().status(),
            StatusCode::NO_CONTENT
        );
        assert_eq!(store.get_setting(&key).await.unwrap(), Some(json!(true)));
        assert_eq!(hub.setting(&key), Some(json!(true)));
        let frames: Vec<_> = std::iter::from_fn(|| frames.try_recv().ok()).collect();
        assert!(frames.iter().any(
            |f| matches!(f.outbound(), Outbound::SessionUpdated { session }
            if session.id == "child" && session.sidebar_detached)
        ));
        assert!(frames.iter().any(
            |f| matches!(f.outbound(), Outbound::PeerWatchesUpdated { session_id }
            if session_id == "parent")
        ));

        let restored = Hub::new();
        restore_hub_from_store(store, &restored).await.unwrap();
        let child = restored.session_info("child").unwrap().meta;
        assert!(child.sidebar_detached);
        assert_eq!(child.parent_session_id.as_deref(), Some("parent"));
        assert_eq!(
            child.parent_relation,
            Some(SessionParentRelation::Delegation)
        );
        assert_eq!(child.delegation_task_id.as_deref(), Some("t1"));
        for id in ["legacy", "ordinary"] {
            let meta = restored.session_info(id).unwrap().meta;
            assert_eq!(meta.parent_session_id.as_deref(), Some("parent"));
            assert_eq!(meta.parent_relation, Some(SessionParentRelation::Spawned));
            assert!(meta.delegation_task_id.is_none());
            assert!(!meta.sidebar_detached);
        }

        assert_eq!(
            request(Some(r#"{"detached":false}"#))
                .await
                .unwrap()
                .status(),
            StatusCode::NO_CONTENT
        );
        assert_eq!(store.get_setting(&key).await.unwrap(), Some(json!(false)));
        assert!(!hub.session_info("child").unwrap().meta.sidebar_detached);
        assert_eq!(
            request(Some("{}")).await.unwrap().status(),
            StatusCode::NO_CONTENT
        );
        assert!(hub.session_info("child").unwrap().meta.sidebar_detached);
        for (key, value) in settings {
            assert_eq!(store.get_setting(&key).await.unwrap(), Some(value.clone()));
            assert_eq!(hub.setting(&key), Some(value));
        }
    }

    #[tokio::test]
    async fn sidebar_detach_refuses_other_owners_nonoperators_and_hidden_children() {
        use super::*;
        use crate::admin::AdminRole;
        use crate::server::capability_exposure::test_support::OWNER_ID;
        use serde_json::json;

        let fixture = crate::server::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let hub = &state.hub;
        let ordinary = fixture.add("ordinary", "codex", false).await;
        let mut closing = ordinary.clone();
        closing.id = "closing".into();
        closing.closing = true;
        let mut trashed = ordinary.clone();
        trashed.id = "trashed".into();
        trashed.trashed_at_ms = Some(1);
        let mut managed = ordinary.clone();
        managed.id = "managed".into();
        managed.execution_binding = Some(
            crate::execution_environment::ExecutionBinding::from_record(json!({
                "schema":1,"phase":"managed_child","session_id":"managed","parent_session_id":"ordinary",
                "machine_id":"hawk","workspace_id":"cowboy","cwd":"/tasks/managed","profile":"read_only_v1"
            })),
        );
        assert!(
            managed
                .execution_binding
                .as_ref()
                .unwrap()
                .managed()
                .is_some()
        );
        let mut orchestrated = ordinary;
        orchestrated.id = "orchestrated".into();
        orchestrated.subagent_parent_id = Some("ordinary".into());
        for meta in [closing, trashed, managed, orchestrated] {
            assert!(hub.project_persisted_session(meta));
        }
        let owner = sidebar_principal(OWNER_ID, AdminRole::Operator);
        let other = sidebar_principal("other", AdminRole::Operator);
        let other_owner = sidebar_principal("other", AdminRole::Owner);
        let viewer = sidebar_principal(OWNER_ID, AdminRole::Viewer);
        for (who, id, expected) in [
            (&other, "ordinary", StatusCode::NOT_FOUND),
            (&other_owner, "ordinary", StatusCode::FORBIDDEN),
            (&viewer, "ordinary", StatusCode::FORBIDDEN),
            (&owner, "gone", StatusCode::NOT_FOUND),
            (&owner, "closing", StatusCode::CONFLICT),
            (&owner, "trashed", StatusCode::CONFLICT),
            (&owner, "managed", StatusCode::CONFLICT),
            (&owner, "orchestrated", StatusCode::CONFLICT),
        ] {
            assert_eq!(
                set_sidebar_detached(state, who, id, true.into())
                    .await
                    .status(),
                expected,
                "{id}"
            );
            let key = format!("session_sidebar_detached:{id}");
            assert!(hub.setting(&key).is_none());
            assert!(
                state
                    .store
                    .as_ref()
                    .unwrap()
                    .get_setting(&key)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
    }
}

#[cfg(test)]
#[tokio::test]
async fn nested_sidebar_repair() {
    use crate::admin::AdminRole;
    use crate::server::capability_exposure::test_support::OWNER_ID;
    use serde_json::json;
    let fixture = crate::server::peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let hub = &state.hub;
    let mut foreign = fixture.add("root", "codex", false).await;
    fixture.add("child", "codex", false).await;
    let mut trashed = foreign.clone();
    trashed.id = "deleted".into();
    trashed.trashed_at_ms = Some(1);
    assert!(hub.project_persisted_session(trashed));
    foreign.id = "other".into();
    foreign.owner_user_id = Some("different".into());
    assert!(hub.project_persisted_session(foreign));
    hub.set_status("child", crate::core::Status::Busy, None);
    hub.note_turn_started("child", "active");
    let attach = |id: &str, parent: &str| {
        api_session_sidebar_detach(
            State(state.clone()),
            Extension(AuthenticatedProductRequest {
                principal: ProductPrincipal {
                    user_id: OWNER_ID.into(),
                    username: OWNER_ID.into(),
                    role: AdminRole::Owner,
                },
                caller: crate::prompt_origin::RequestCaller::Person,
                cookie_session: None,
                device_identity: None,
                permissions: None,
            }),
            Path(id.to_owned()),
            Some(Json(
                serde_json::from_value(json!({"parent":parent})).unwrap(),
            )),
        )
    };
    for (id, parent) in [
        ("child", "other"),
        ("other", "child"),
        ("child", "gone"),
        ("child", "deleted"),
        ("deleted", "root"),
        ("child", "child"),
    ] {
        assert!(
            attach(id, parent).await.status().is_client_error(),
            "{id} -> {parent}"
        );
    }
    assert_eq!(
        attach("child", "root").await.status(),
        StatusCode::NO_CONTENT
    );
    assert!(attach("root", "child").await.status().is_client_error());
    let meta = hub.session_info("child").unwrap().meta;
    assert_eq!(meta.sidebar_parent_id.as_deref(), Some("root"));
    assert!(meta.parent_session_id.is_none());
    assert!(hub.sidebar_children("root", |_| true).is_empty());
    assert_eq!(meta.status, crate::core::Status::Busy);
    assert!(hub.is_current_or_untracked_turn("child", "active"));
    assert!(!hub.is_current_or_untracked_turn("child", "other"));
    let restored = Hub::new();
    restore_hub_from_store(state.store.as_ref().unwrap(), &restored)
        .await
        .unwrap();
    assert_eq!(
        restored
            .session_info("child")
            .unwrap()
            .meta
            .sidebar_parent_id
            .as_deref(),
        Some("root")
    );
    // Use the restored fixture to check the real cascade independently
    // of the original Hub's live turn.
    let actor = crate::session_folders::FolderActor {
        user_id: Some(OWNER_ID.into()),
        sees_all: false,
    };
    restored.set_status("root", crate::core::Status::Running, None);
    restored
        .trash_items(&actor, &[], &["root".into()], 10)
        .unwrap();
    assert!(!restored.session_is_trashed("child"));
    let owner = ProductPrincipal {
        user_id: OWNER_ID.into(),
        username: OWNER_ID.into(),
        role: AdminRole::Owner,
    };
    assert_eq!(
        set_sidebar_detached(state, &owner, "child", true.into())
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    assert!(
        hub.session_info("child")
            .unwrap()
            .meta
            .sidebar_parent_id
            .is_none()
    );
    assert!(!hub.is_current_or_untracked_turn("child", "other"));
}
