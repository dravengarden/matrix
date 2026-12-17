//! Project environments from the stored document to the target request.

use super::*;
use crate::machine_protocol::PROJECT_ENVIRONMENT_PROTOCOL_VERSION;
use crate::machine_protocol::execution::{Action, Response};
use crate::server::AppState;
use crate::server::execution::environment::{SelectError, project_facet, selected, selection};

fn connect(state: &AppState, machine: &str, protocol: u16) -> impl Sized {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let token = state.machine_control.install(
        machine.into(),
        format!("{machine}-epoch"),
        true,
        protocol,
        tx,
    );
    (token, rx)
}

#[tokio::test]
async fn an_override_is_sent_or_refused_but_never_dropped() {
    use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};
    use crate::store::p10_management::{
        P10ProfileKind, PutP10ManagementProfile, compute_profile_payload_digest,
    };
    let fixture = Fixture::new(std::sync::Arc::new(crate::server::agent_api::Bridge)).await;
    let state = &fixture.state;
    let mut meta = fixture.add("env-session", "codex", false).await;
    meta.owner_user_id = Some(OWNER_ID.into());
    let old = PROJECT_ENVIRONMENT_PROTOCOL_VERSION - 1;
    let _old = connect(state, "old", old);
    let _new = connect(state, "new", PROJECT_ENVIRONMENT_PROTOCOL_VERSION);

    // Without a document an older Machine is asked exactly as before.
    assert!(
        selection(state, &meta, "old", "matrix")
            .await
            .unwrap()
            .is_none()
    );
    let Some(Action::SelectEnvironment {
        selection: sent, ..
    }) = selection(state, &meta, "new", "matrix").await.unwrap()
    else {
        panic!("the default clears an earlier selection");
    };
    assert!(sent.overridden().is_empty());

    let store = state.store.as_ref().unwrap();
    let floor = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(floor.path(), r#"{"schema":1,"readerSchema":1}"#).unwrap();
    store.use_project_environment_floor(floor.path().to_owned());
    let payload_json = json!({"project": "matrix", "resources": {"memory_mib": 8192}}).to_string();
    store
        .p10_put_management_profile(
            &PutP10ManagementProfile {
                owner_user_id: OWNER_ID.into(),
                kind: P10ProfileKind::ProjectEnvironment,
                slug: "matrix".into(),
                expected_revision: 0,
                payload_digest: compute_profile_payload_digest(&payload_json, &[]).unwrap(),
                payload_json,
                dependencies: vec![],
                archived: false,
                actor_id: "person:owner".into(),
                operation_id: "op-env".into(),
                agent_session: None,
                portolan_base: None,
                portolan_digest: None,
                privileged: false,
                now_ms: 1,
            },
            None,
        )
        .await
        .unwrap();

    let Some(Action::SelectEnvironment {
        workspace_id,
        selection: sent,
        ..
    }) = selection(state, &meta, "new", "matrix").await.unwrap()
    else {
        panic!("the document is sent");
    };
    assert_eq!(
        (workspace_id.as_str(), sent.limits().memory_mib),
        ("matrix", 8192)
    );
    let Err(SelectError::Refused(message)) = selection(state, &meta, "old", "matrix").await else {
        panic!("an older Machine cannot honour an override");
    };
    assert!(message.contains("resources.memory_mib") && message.contains("updated"));
    assert!(matches!(
        selection(state, &meta, "offline", "matrix").await,
        Err(SelectError::NotReady(_))
    ));
    // The refusals an agent sees name what to change.
    let refuse = async |slug: &str, fields: Value| {
        environment_refusal(
            store,
            OWNER_ID,
            P10ProfileKind::ProjectEnvironment,
            slug,
            &fields,
        )
        .await
        .unwrap()
        .unwrap()
    };
    let invalid = refuse(
        "matrix",
        json!({"project": "matrix", "env": {"PATH": "/private"}}),
    )
    .await;
    assert_eq!(
        (&invalid["status"], &invalid["error"], &invalid["field"]),
        (
            &json!("rejected"),
            &json!("invalid_environment"),
            &json!("env.PATH")
        )
    );
    assert!(!invalid.to_string().contains("/private"));
    let taken = refuse("other", json!({"project": "matrix"})).await;
    assert_eq!(
        (&taken["error"], &taken["slug"]),
        (&json!("project_already_configured"), &json!("matrix"))
    );

    // Access needs a newer reader on both sides.
    let access = json!({"project": "matrix", "access": ["cloudflare"]});
    let early = refuse("matrix", access.clone()).await;
    assert_eq!(early["error"], "rollback_release_unverified");
    std::fs::write(floor.path(), r#"{"schema":1,"readerSchema":2}"#).unwrap();
    assert!(
        environment_refusal(
            store,
            OWNER_ID,
            P10ProfileKind::ProjectEnvironment,
            "matrix",
            &access
        )
        .await
        .unwrap()
        .is_none()
    );

    // Another project, and another owner, are unaffected.
    assert!(
        selection(state, &meta, "old", "other")
            .await
            .unwrap()
            .is_none()
    );
    meta.owner_user_id = Some("someone-else".into());
    assert!(
        selection(state, &meta, "old", "matrix")
            .await
            .unwrap()
            .is_none()
    );

    let facet = project_facet(state, OWNER_ID, "matrix").await.unwrap();
    assert_eq!(facet["document"], "project-environments/matrix");
    assert_eq!(facet["overridden"], json!(["resources.memory_mib"]));
    assert_eq!(facet["writable"], true);

    assert_eq!(selected(Response::EnvironmentSelected), Ok(()));
    let refused = crate::project_environment::Refused::new("env.X", "is reserved");
    assert!(matches!(
        selected(Response::EnvironmentRefused { refused }),
        Err(SelectError::Refused(message)) if message.contains("env.X")
    ));
}

/// The same request as `web/src/projectEnvironments/model.test.ts` reads.
#[test]
fn the_owner_review_link_carries_the_request_outside_server_logs() {
    let fields = json!({"project": "matrix", "env": {"NOTE": "é"}});
    let origins = ["https://matrix.example/".to_owned()];
    let link = |kind| review_url(&origins, kind, "matrix", 2, &fields);
    assert_eq!(
        link(P10ProfileKind::ProjectEnvironment).unwrap(),
        "https://matrix.example/#environment-request=eyJmaWVsZHMiOnsiZW52Ijp7Ik5PVEUiOiLDqSJ9LCJwcm9qZWN0IjoibWF0cml4In0sInJldmlzaW9uIjoyLCJzbHVnIjoibWF0cml4In0"
    );
    assert!(link(P10ProfileKind::CallPolicy).is_none());
}
