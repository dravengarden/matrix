use super::{Store, session};

const ACCOUNT: &str = "12345678-1234-1234-1234-123456789abc";
const REVISION: &str = r#"INSERT INTO agent_revisions VALUES ('o','a',1,1,'{"runtime":"codex","backend_id":"codex.openai","account_id":"12345678-1234-1234-1234-123456789abc","model":null,"effort":null,"override_policy":{},"placement":{},"tools":[],"mcp_bindings":[],"skills":[],"budgets":{},"concurrency":1,"roles":["review"],"unattended_eligible":true}')"#;

async fn seed_readers(store: &Store) {
    store.migrate().await.unwrap();
    store.migrate().await.unwrap();
    assert!(store.agent("o", "a").await.unwrap().is_none());
    store.insert_session(&session("s")).await.unwrap();
    let legacy = store.session_agent_scope("s", 1).await.unwrap().unwrap();
    assert!(
        legacy.agent_id.is_none() && legacy.agent_revision.is_none() && legacy.backend_id.is_none()
    );
    for statement in [
        r#"INSERT INTO provider_account_registries VALUES ('o',1,'{"revision":1,"accounts":[{"id":"12345678-1234-1234-1234-123456789abc","provider_id":"codex","label":"test","enabled":true}],"defaults":{}}')"#,
        "INSERT INTO account_metadata VALUES ('o','12345678-1234-1234-1234-123456789abc','openai','api_key','key-v1','portable','unset',1,'codex',NULL,'allow')",
        "INSERT INTO agents(owner_user_id,id,name,archived,current_revision,generation_key) VALUES ('o','a','Agent',FALSE,1,NULL)",
        REVISION,
        r#"INSERT INTO routes(owner_user_id,id,role,class,schema_version,agent_ids,revision,pinned_revisions) VALUES ('o','route','review','routine',1,'["a"]',1,NULL)"#,
        r#"INSERT INTO binding_snapshots VALUES ('o','snap','a',1,1,'{"schema":1,"agent_id":"a","agent_revision":1,"placement":{},"owner_user_id":"o","automation_id":"auto","revision_id":"rev"}','sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa')"#,
        "INSERT INTO automations(id,owner_user_id,slug,title,state,created_at_ms,updated_at_ms) VALUES ('auto','o','foo','foo','pending_approval',0,0)",
        "INSERT INTO automation_revisions(id,automation_id,owner_user_id,revision_seq,approval_status,definition_digest,context_tree_digest,bundle_bytes,canonical_config_json,prompt_text,context_files_json,pinned_files_json,execution_machine_id,runtime_machine_id,execution_profile,provider_id,created_at_ms) VALUES ('rev','auto','o',1,'pending','d','t',1,'{}','p','{}','{}','e','r','read_only_offline','codex',0)",
        "INSERT INTO automation_revision_bindings(revision_id,owner_user_id,snapshot_id,digest_version,snapshot_digest) VALUES ('rev','o','snap',2,'sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa')",
        "UPDATE session_agents SET agent_id='a',agent_revision=1,backend_id='codex.openai' WHERE session_id='s'",
    ] {
        store.execute_for_test(statement).await.unwrap();
    }
    assert!(store.execute_for_test(REVISION).await.is_err());
    store.migrate().await.unwrap();
    check_readers(store).await;
}

async fn check_readers(store: &Store) {
    let metadata = store.account_metadata("o", ACCOUNT).await.unwrap().unwrap();
    assert_eq!(metadata.identity_version, 1);
    assert_eq!(metadata.agent_initiated_use.as_deref(), Some("allow"));
    assert!(store.agent("other", "a").await.unwrap().is_none());
    assert_eq!(
        store
            .agent_route("o", "route")
            .await
            .unwrap()
            .unwrap()
            .agent_ids,
        ["a"]
    );
    assert!(store.binding_snapshot("o", "snap").await.unwrap().is_some());
    assert_eq!(
        store
            .session_agent_scope("s", 1)
            .await
            .unwrap()
            .unwrap()
            .agent_revision,
        Some(1)
    );
    assert!(store.session_agent_scope("s", 2).await.unwrap().is_none());
}

#[tokio::test]
async fn portolan_route_survives_new_head() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect_without_template(
        &format!("sqlite://{}", dir.path().join("state.sqlite").display()),
        dir.path().join("artifacts"),
    )
    .await
    .unwrap();
    seed_readers(&store).await;
    store
        .execute_for_test(r#"UPDATE routes SET pinned_revisions='{"a":1}'"#)
        .await
        .unwrap();
    store.execute_for_test("INSERT INTO agent_revisions(owner_user_id,agent_id,revision,schema_version,payload) SELECT owner_user_id,agent_id,2,schema_version,payload FROM agent_revisions WHERE agent_id='a'").await.unwrap();
    store
        .execute_for_test("UPDATE agents SET current_revision=2 WHERE id='a'")
        .await
        .unwrap();
    let route = store.agent_route("o", "route").await.unwrap().unwrap();
    assert_eq!(route.pins.unwrap()["a"], 1);
}
#[tokio::test]
async fn reader_floor_preserves_binding_rows() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("state.sqlite").display());
    let store = Store::connect_without_template(&url, dir.path().join("artifacts"))
        .await
        .unwrap();
    seed_readers(&store).await;
    store
        .execute_for_test("UPDATE agents SET current_revision=2")
        .await
        .unwrap();
    assert!(store.agent("o", "a").await.is_err());
    assert!(store.binding_snapshot("o", "snap").await.unwrap().is_some());
    store
        .execute_for_test("UPDATE agent_revisions SET schema_version=2")
        .await
        .unwrap();
    assert!(store.binding_snapshot("o", "snap").await.is_err());
    store
        .execute_for_test("UPDATE agent_revisions SET schema_version=1,payload='{}'")
        .await
        .unwrap();
    assert!(store.agent_revision("o", "a", 1).await.is_err());
    store
        .execute_for_test("UPDATE routes SET agent_ids='[\"missing\"]'")
        .await
        .unwrap();
    assert!(store.agent_route("o", "route").await.is_err());
    store
        .execute_for_test("UPDATE account_metadata SET account_id='missing'")
        .await
        .unwrap();
    assert!(store.account_metadata("o", "missing").await.is_err());
    store
        .execute_for_test("UPDATE session_agents SET agent_revision=NULL")
        .await
        .unwrap();
    assert!(store.session_agent_scope("s", 1).await.is_err());
    store.close_for_test().await;
}
