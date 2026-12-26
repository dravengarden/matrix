use super::*;
use crate::admin::AdminRole;
use tower::ServiceExt as _;

async fn read(
    state: Arc<AppState>,
    on: bool,
    configure: impl FnOnce(&mut AuthenticatedProductRequest),
) -> (Option<bool>, Vec<u8>) {
    let path = "/api/upgrades/overview";
    let app = Router::new()
        .route(path, get(api_upgrade_overview))
        .with_state(state);
    let mut req = super::tests::request(AdminRole::Operator, path);
    configure(
        req.extensions_mut()
            .get_mut::<AuthenticatedProductRequest>()
            .unwrap(),
    );
    view::PROBE
        .scope((on, Default::default(), None), async move {
            let res = app.oneshot(req).await.unwrap();
            let bytes = axum::body::to_bytes(res.into_body(), 1024 * 1024)
                .await
                .unwrap();
            (view::PROBE.with(|p| p.1.get()), bytes.to_vec())
        })
        .await
}

#[tokio::test]
async fn signer_review_2_agent_never_calls_pack() {
    let f = super::super::peer_notices::tests::fixture().await;
    let (called, bytes) = read(f.state.clone(), true, |auth| {
        auth.caller = crate::prompt_origin::RequestCaller::agent("session");
    })
    .await;
    assert_eq!(called, None);
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert!(value.get("summary").is_some() && value.get("rules").is_none());
}

#[tokio::test]
async fn signer_review_2_automation_device_never_calls_pack() {
    let f = super::super::peer_notices::tests::fixture().await;
    let (called, bytes) = read(f.state.clone(), true, |auth| {
        assert!(auth.caller.is_person());
        auth.device_identity = Some(crate::client_auth::DeviceAccessIdentity {
            device_id: "fixture".into(),
            user_id: auth.principal.user_id.clone(),
            principal_class: "automation".into(),
            client_kind: "cli".into(),
            scopes: vec![],
        });
    })
    .await;
    assert_eq!(called, None);
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert!(value.get("summary").is_some() && value.get("rules").is_none());
}

#[tokio::test]
async fn signer_review_6_off_cache_cannot_supply_serve() {
    let f = super::super::peer_notices::tests::fixture().await;
    read(f.state.clone(), false, |_| {}).await;
    assert_eq!(read(f.state.clone(), true, |_| {}).await.0, Some(true));
}

#[tokio::test]
async fn signer_review_8_off_wire_is_unchanged() {
    let f = super::super::peer_notices::tests::fixture().await;
    let (_, bytes) = read(f.state.clone(), false, |_| {}).await;
    let mut legacy: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert!(legacy.get("summary").is_some());
    legacy.as_object_mut().unwrap().remove("rules");
    assert!(
        bytes == serde_json::to_vec(&legacy).unwrap(),
        "off added rules"
    );
}
