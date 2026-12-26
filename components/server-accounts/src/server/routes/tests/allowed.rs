//! Positive HTTP cases use real records and the same mounted routes as refusals.
use super::*;
use crate::provider_account::ProviderAccountId;
use crate::store::Store;

pub(super) async fn ok(client: &AccountTestClient, method: &str, path: &str, body: Value) -> Value {
    let (status, value) = client.send(method, path, body).await;
    assert!(
        status.is_success() && value.get("error").is_none(),
        "{method} {path} {status} {value}"
    );
    value
}

async fn edit(client: &AccountTestClient, store: &Store, dataset: &Value, change: Value) -> Value {
    let revision = store.provider_accounts("owner").await.unwrap().revision;
    let op = format!("edit-{revision}");
    let result = ok(
        client,
        "PUT",
        ROOT,
        json!({"operation":op,"dataset":dataset,"expected_revision":revision,"change":change}),
    )
    .await;
    assert_eq!(result["status"], "committed", "{change} {result}");
    assert_eq!(result["revision"], revision + 1);
    let receipt = store
        .provider_account_receipt("owner", &op)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(receipt.registry.revision, revision + 1);
    assert_eq!(
        store.provider_accounts("owner").await.unwrap().revision,
        revision + 1
    );
    result
}

pub(super) async fn registry(
    state: &AccountsState,
    client: &AccountTestClient,
    human: &AccountTestClient,
    dataset: &Value,
    id: &ProviderAccountId,
) {
    let store = state.store.as_ref().unwrap();
    for change in [
        json!({"type":"rename","id":id,"label":"Renamed"}),
        json!({"type":"set_browser_enabled","id":id,"enabled":false}),
        json!({"type":"set_enabled","id":id,"enabled":false}),
    ] {
        edit(client, store, dataset, change).await;
    }
    let registry = store.provider_accounts("owner").await.unwrap();
    let card = registry.accounts.iter().find(|a| a.id == *id).unwrap();
    assert_eq!(card.label, "Renamed");
    assert!(!card.enabled && !card.browser_enabled);
    for kind in ["set_enabled", "set_browser_enabled"] {
        edit(
            human,
            store,
            dataset,
            json!({"type":kind,"id":id,"enabled":true}),
        )
        .await;
    }
    let new = edit(
        human,
        store,
        dataset,
        json!({"type":"create","provider_id":"claude-code","label":"New"}),
    )
    .await;
    edit(
        human,
        store,
        dataset,
        json!({"type":"set_default","provider_id":"claude-code","id":new["account_id"]}),
    )
    .await;
    let registry = store.provider_accounts("owner").await.unwrap();
    let card = registry.accounts.iter().find(|a| a.id == *id).unwrap();
    assert!(card.enabled && card.browser_enabled);
    assert_eq!(registry.defaults["claude-code"].as_str(), new["account_id"]);
    let created = edit(
        human,
        store,
        dataset,
        json!({"type":"create_browser_share","label":"share"}),
    )
    .await;
    let share = created["share_id"].as_str().unwrap();
    edit(
        human,
        store,
        dataset,
        json!({"type":"rename_browser_share","share_id":share,"label":"new"}),
    )
    .await;
    assert_eq!(
        store
            .browser_shares("owner")
            .await
            .unwrap()
            .share(share)
            .unwrap()
            .label,
        "new"
    );
    for target in [Some(share), None] {
        edit(
            human,
            store,
            dataset,
            json!({"type":"set_browser_share","member":{"account_id":id},"share_id":target}),
        )
        .await;
        assert_eq!(
            store
                .browser_shares("owner")
                .await
                .unwrap()
                .members_of(share)
                .len(),
            usize::from(target.is_some())
        );
    }
    edit(
        human,
        store,
        dataset,
        json!({"type":"delete_browser_share","share_id":share}),
    )
    .await;
    assert!(
        store
            .browser_shares("owner")
            .await
            .unwrap()
            .share(share)
            .is_none_or(|s| s.deleting_ms.is_some())
    );
}

pub(super) async fn controls(
    state: &AccountsState,
    client: &AccountTestClient,
    human: &AccountTestClient,
) {
    let store = state.store.as_ref().unwrap();
    let id = add_account(store, "agy", "antigravity", "AGY").await;
    let path = format!("{ROOT}/{}/controls", id.as_str());
    ok(human, "POST", &path, json!({"action":"admit"})).await;
    assert!(provider_accounts::controls::admitted(state, &id));
    ok(client, "POST", &path, json!({"action":"unadmit"})).await;
    assert!(!provider_accounts::controls::admitted(state, &id));
    let control = store
        .set_account_state(&crate::store::account_controls::StateChange {
            account_id: id.as_str(),
            owner_user_id: "owner",
            provider_id: "antigravity",
            state: crate::account_controls::AccountState::NeedsAttention,
            reason: "fixture",
            until_ms: None,
            expected_revision: None,
            fence: None,
            now_ms: now_ms(),
        })
        .await
        .unwrap()
        .unwrap();
    let cleared = ok(
        human,
        "POST",
        &path,
        json!({"action":"clear","expected_revision":control.revision}),
    )
    .await;
    assert_eq!(cleared["account"]["state"], "ok");
    let blocked = ok(
        client,
        "POST",
        &path,
        json!({"action":"block","confirm":true}),
    )
    .await;
    assert_eq!(blocked["account"]["state"], "blocked");
    let revision = blocked["account"]["revision"].as_i64().unwrap();
    store
        .add_missing_stop_fences(id.as_str(), &["offline".to_owned()], revision, now_ms())
        .await
        .unwrap();
    let retry = ok(client, "POST", &path, json!({"action":"stop_units"})).await;
    assert_eq!(retry["account"]["fences"][0]["machine_id"], "offline");
    let fence = store
        .account_fences()
        .await
        .unwrap()
        .into_iter()
        .find(|f| f.account_id == id.as_str())
        .unwrap();
    store
        .record_account_fence(&fence, true, "confirmed", now_ms())
        .await
        .unwrap();
    let logout = ok(
        human,
        "POST",
        &path,
        json!({"action":"logout","confirm":true}),
    )
    .await;
    assert!(
        logout["account"]["logout"]["operation_id"].is_string(),
        "{logout}"
    );
    let unblocked = ok(
        human,
        "POST",
        &path,
        json!({"action":"unblock","expected_revision":revision}),
    )
    .await;
    assert_eq!(unblocked["account"]["state"], "ok");
    stored_hold(store, human).await;
}

/// Holds of a provider that only the table of protected accounts names are not made here,
/// but a person can end one that is stored.
async fn stored_hold(store: &Store, human: &AccountTestClient) {
    let id = add_account(store, "invented", "invented", "Invented").await;
    let path = format!("{ROOT}/{}/controls", id.as_str());
    let block = json!({"action":"block","confirm":true});
    let clear = |revision: i64| json!({"action":"clear","expected_revision":revision});
    for request in [&block, &clear(0)] {
        let (status, value) = human.send("POST", &path, request.clone()).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{request} {value}");
    }
    let control = store
        .set_account_state(&crate::store::account_controls::StateChange {
            account_id: id.as_str(),
            owner_user_id: "owner",
            provider_id: "invented",
            state: crate::account_controls::AccountState::NeedsAttention,
            reason: "fixture",
            until_ms: None,
            expected_revision: None,
            fence: None,
            now_ms: now_ms(),
        })
        .await
        .unwrap()
        .unwrap();
    let (status, value) = human.send("POST", &path, block).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{value}");
    let ended = ok(human, "POST", &path, clear(control.revision)).await;
    assert_eq!(ended["account"]["state"], "ok");
}

pub(super) async fn recovery(
    state: &AccountsState,
    client: &AccountTestClient,
    human: &AccountTestClient,
    dataset: &Value,
    id: &ProviderAccountId,
) {
    let store = state.store.as_ref().unwrap();
    let base = format!("{ROOT}/{}", id.as_str());
    for (operation, by_request) in [("by-operation", false), ("by-request", true)] {
        let input = crate::store::provider_accounts::logins::Request {
            account_id: id.clone(),
            machine_id: operation.into(),
            provider_version: "1".into(),
            generation_digest: "digest".into(),
            method: "native".into(),
        };
        let op = format!(
            "http-login-{}",
            crate::admin::hex_sha256(operation.as_bytes())
        );
        use crate::machine_protocol::{MACHINE_PROTOCOL_VERSION, MachineCommand, MachineEvent};
        let key = "CAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAg=";
        let enrollment = store
            .create_machine_enrollment(operation, operation, 60)
            .await
            .unwrap();
        store
            .consume_machine_enrollment(&enrollment, &format!("ssh-ed25519 {key}"), key)
            .await
            .unwrap();
        let claim = store
            .claim_provider_login("owner", &op, &input)
            .await
            .unwrap();
        let scope = crate::store::provider_accounts::logins::DispatchScope {
            registry_revision: store.provider_accounts("owner").await.unwrap().revision,
            recipient_fingerprint: crate::admin::hex_sha256(key.as_bytes()),
        };
        store
            .with_provider_login_dispatch("owner", &op, &claim, &scope, || Ok(()))
            .await
            .unwrap();
        let receipt = claim.receipt;
        // Replay only the durable reservation. No login can be dispatched.
        let replay=ok(
            human,"POST",&format!("{base}/login"),
            json!({"operation":operation,"machine_id":operation,"provider_version":"1","generation_digest":"digest","method":"native"}),
        ).await;
        assert_eq!(replay["request_id"], receipt.request_id);
        let path = if by_request {
            format!("{base}/logins/{}", receipt.request_id)
        } else {
            format!("{ROOT}/login-operations/{operation}")
        };
        let current = ok(client, "GET", &path, Value::Null).await;
        assert_eq!(current["request_id"], receipt.request_id);
        assert_eq!(current["cancel_requested"], false);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let connection = state.machine_control.install(
            operation.into(),
            "epoch".into(),
            false,
            MACHINE_PROTOCOL_VERSION,
            tx,
        );
        let (cancelled, ()) = tokio::join!(ok(client, "DELETE", &path, Value::Null), async {
            let MachineCommand::CancelLoginRequest {
                request_id,
                login_request_id,
            } = tokio::time::timeout(std::time::Duration::from_secs(4), rx.recv())
                .await
                .unwrap()
                .unwrap()
            else {
                panic!("expected cancellation")
            };
            assert_eq!(login_request_id, receipt.request_id);
            state.machine_control.record_remote(
                &connection,
                MachineEvent::CommandResult {
                    busy: None,
                    request_id,
                    accepted: true,
                    detail: None,
                },
            );
        });
        assert_eq!(cancelled["request_id"], receipt.request_id);
        assert_eq!(cancelled["cancel_requested"], true);
        assert!(
            store
                .provider_login_receipt("owner", &op)
                .await
                .unwrap()
                .unwrap()
                .cancel_requested
        );
    }
    let revoke = add_account(store, "retire", "codex", "Retire").await;
    let path = format!("{ROOT}/{}/revocation", revoke.as_str());
    let revision = store.provider_accounts("owner").await.unwrap().revision;
    let started = ok(
        human,
        "POST",
        &path,
        json!({"operation":"revoke","expected_revision":revision,"dataset":dataset}),
    )
    .await;
    assert_eq!(started["account_id"], revoke.as_str());
    let current = ok(client, "GET", &path, Value::Null).await;
    assert_eq!(current["account_id"], revoke.as_str());
    let result = ok(
        client,
        "POST",
        &format!("{path}/reconcile"),
        json!({"dataset":dataset}),
    )
    .await;
    assert_eq!(result["completion"]["account_completed"], true, "{result}");
    assert!(
        store
            .provider_account_revocation("owner", &revoke)
            .await
            .unwrap()
            .unwrap()
            .1
            .revocation_completed
    );
}

async fn drive(client: &AccountTestClient, path: &str, standalone: bool, automation_device: bool) {
    let mut viewport = json!({"width":800,"height":600,"scale":1});
    if !standalone {
        viewport["machine_id"] = json!("ovh");
    }
    let opened = ok(client, "POST", &format!("{path}/open"), viewport).await;
    assert_eq!(opened["machine_id"], "ovh");
    let instance = &opened["state"]["instance"];
    assert_eq!(instance["incarnation"], 1);
    let stream = format!(
        "{path}/stream?machine_id=ovh&instance_id={}&incarnation=1&width=800&height=600&scale=1",
        instance["instance_id"].as_str().unwrap()
    );
    let (status, value) = client.send("GET", &stream, Value::Null).await;
    assert_eq!(
        status,
        if automation_device {
            StatusCode::FORBIDDEN
        } else {
            StatusCode::SWITCHING_PROTOCOLS
        },
        "{path} {value}"
    );
    for (action, mut body) in [
        ("navigate", json!({"url":"https://example.com"})),
        (
            "resize",
            json!({"width":900,"height":640,"attachment_id":"a"}),
        ),
        ("snapshot", json!({})),
        ("hibernate", json!({})),
    ] {
        body["machine_id"] = json!("ovh");
        body["instance"] = instance.clone();
        let reply = ok(client, "POST", &format!("{path}/{action}"), body).await;
        assert_eq!(reply["state"]["instance"], *instance);
        assert_eq!(
            reply["state"]["state"],
            if action == "hibernate" {
                "hibernated"
            } else {
                "detached"
            }
        );
    }
}

pub(super) async fn browsers(
    state: &Arc<AccountsState>,
    client: &AccountTestClient,
    human: &AccountTestClient,
    id: &ProviderAccountId,
    automation_device: bool,
) {
    use crate::machine_protocol::machine_browser::Command;
    use crate::server::standalone_browsers::lifecycle_tests::machine;
    use provider_accounts::browser::navigate_tests::network_tests::{enroll, report_plugins};
    let store = state.store.as_ref().unwrap();
    provider_accounts::browser::install_observer(state);
    let plugins = enroll(state, store).await;
    let script = machine(state, "ovh", 4);
    let connection = provider_accounts::browser::connection_for(state, "ovh").unwrap();
    report_plugins(state, &connection, plugins);
    let base = format!("{ROOT}/{}", id.as_str());
    for suffix in ["logins", "login?machine_id=ovh"] {
        let read = ok(client, "GET", &format!("{base}/{suffix}"), Value::Null).await;
        assert_eq!(read["account_id"], id.as_str());
    }
    let path = format!("{base}/browser");
    let read = ok(client, "GET", &path, Value::Null).await;
    assert!(read["placements"].is_array());
    drive(client, &path, false, automation_device).await;
    let reset = ok(
        human,
        "POST",
        &format!("{path}/reset"),
        json!({"machine_id":"ovh","expected_profile_revision":1,"expected_browser":"own"}),
    )
    .await;
    assert_eq!(reset["state"]["reason"], "owner_request");
    let offpin = machine(state, "hawk", 4);
    store
        .upsert_browser_placement(
            "owner",
            &crate::store::provider_accounts::browser_placements::Placement {
                account_id: id.clone(),
                machine_id: "hawk".into(),
                instance_id: "b-1".into(),
                profile_revision: 1,
                last_open_ms: 1,
            },
        )
        .await
        .unwrap();
    let retired = ok(
        human,
        "POST",
        &format!("{path}/reset"),
        json!({"machine_id":"hawk","expected_profile_revision":1,"expected_browser":"own","retire_placement":true}),
    )
    .await;
    assert_eq!(retired["state"]["reason"], "revoked");
    assert!(
        offpin
            .commands
            .lock()
            .iter()
            .any(|cmd| matches!(cmd,Command::Revoke{account_id,..} if account_id==id))
    );
    assert!(
        !store
            .browser_placements("owner", id)
            .await
            .unwrap()
            .iter()
            .any(|p| p.machine_id == "hawk")
    );
    let created = ok(
        human,
        "POST",
        "/api/browsers",
        json!({"operation_id":"new","label":"Docs","machine_id":"ovh"}),
    )
    .await;
    let browser = created["browser_id"].as_str().unwrap();
    let path = format!("/api/browsers/{browser}");
    let changed = ok(
        human,
        "PATCH",
        &path,
        json!({"operation_id":"rename","expected_revision":created["revision"],"label":"New"}),
    )
    .await;
    assert_eq!(changed["label"], "New");
    let list = ok(client, "GET", "/api/browsers", Value::Null).await;
    assert_eq!(list["browsers"][0]["browser_id"], browser);
    let row = ok(client, "GET", &format!("{path}/state"), Value::Null).await;
    assert_eq!(row["label"], "New");
    drive(human, &path, true, false).await;
    let reset = ok(
        human,
        "POST",
        &format!("{path}/reset"),
        json!({"expected_profile_revision":1}),
    )
    .await;
    assert_eq!(reset["cleared"], true);
    let row = ok(client, "GET", &format!("{path}/state"), Value::Null).await;
    let deleted = ok(
        human,
        "DELETE",
        &path,
        json!({"operation_id":"delete","expected_revision":row["revision"]}),
    )
    .await;
    assert_eq!(deleted["deleted"], true);
    assert!(store.standalone_browsers("owner").await.unwrap().is_empty());
    assert_eq!(
        script
            .commands
            .lock()
            .iter()
            .filter(|cmd| matches!(cmd, Command::Reset { .. }))
            .count(),
        2
    );
}

pub(super) async fn credentials(
    state: &AccountsState,
    client: &AccountTestClient,
    human: &AccountTestClient,
) {
    let source: cowboy_provider_sdk::StandardProviderSource =
        serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../plugins/codex-deepseek/provider.json"
        )))
        .unwrap();
    state.provider_catalog.install_fixture_package(
        cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap(),
    );
    let store = state.store.as_ref().unwrap();
    let id = add_account(store, "key", "codex-deepseek", "Key").await;
    let result = ok(
        human,
        "POST",
        &format!("{ROOT}/{}/credentials", id.as_str()),
        json!({"method":"api-key","secret":"sk-fixture-only"}),
    )
    .await;
    assert_eq!(result["status"], "committed");
    assert_eq!(result["account_id"], id.as_str());
    assert!(
        store
            .provider_accounts("owner")
            .await
            .unwrap()
            .accounts
            .iter()
            .any(|a| a.id == id && a.portable_credentials)
    );
    let read = ok(client, "GET", ROOT, Value::Null).await;
    assert!(
        read["registry"]["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["id"] == id.as_str())
    );
    assert!(!read.to_string().contains("fixture-only"));
}
