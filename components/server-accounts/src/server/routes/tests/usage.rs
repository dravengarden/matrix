//! The two actions have separate admission budgets. Use independent fixtures
//! so neither test has to wait out a provider's pacing window.
use super::allowed::ok;
use super::*;
use crate::machine_protocol::{
    MACHINE_PROTOCOL_VERSION, MachineCommand, MachineEvent, PluginInventory,
};
use crate::plugin_host::{PluginHostSpec, PluginSlotId};
use crate::plugin_runtime::{ActivatedHostPlugin, PluginRuntime};
use crate::provider_account::{NativeIdentity, NativeProfileReceipt, ProviderAccountId};
use crate::store::provider_accounts::logins::{DispatchScope, NativeCompletion, Request};

fn collector(state: &AccountsState, plugin: &PluginInventory) {
    let spec = PluginHostSpec::from_json(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../plugins/claude-code/host.json"
    )))
    .unwrap();
    let host = ActivatedHostPlugin {
        id: plugin.plugin_id.clone(),
        plugin_version: Some(plugin.plugin_version.clone()),
        artifact_digest: Some(plugin.generation_digest.clone()),
        generation: "fixture".into(),
        slots: spec
            .slots
            .iter()
            .map(|slot| PluginSlotId::as_str(*slot))
            .collect(),
        ui: spec.ui,
        usage: spec.usage,
        label: spec.label,
        adapter_slot: spec.adapter_slot,
        login_fields: spec.login_fields,
        rpc_argv: spec.rpc_argv,
        visual: spec.visual,
        native_capabilities: spec.native_capabilities,
        refresh_free_collector: false,
        refresh_free_reset: false,
        idle_renewal: false,
        refresh_free_translation: false,
    };
    Arc::make_mut(&mut state.plugin_catalog.state.write()).runtime =
        Some(Arc::new(PluginRuntime::from_default_hosts(vec![host])));
}

pub(super) async fn signed_in(state: &AccountsState) -> ProviderAccountId {
    signed_in_as(state, &["usage"]).await.remove(0)
}

/// Several accounts of one owner on the same Machine.
pub(super) async fn signed_in_as(state: &AccountsState, names: &[&str]) -> Vec<ProviderAccountId> {
    let store = state.store.as_ref().unwrap();
    let inventory =
        provider_accounts::browser::navigate_tests::network_tests::enroll(state, store).await;
    let plugin = inventory
        .iter()
        .find(|p| p.plugin_id == "claude-code")
        .unwrap();
    collector(state, plugin);
    let mut accounts = Vec::new();
    for name in names {
        accounts.push(sign_in(state, plugin, name).await);
    }
    accounts
}

async fn sign_in(state: &AccountsState, plugin: &PluginInventory, name: &str) -> ProviderAccountId {
    let store = state.store.as_ref().unwrap();
    let id = add_account(store, name, "claude-code", name).await;
    let login = format!("{name}-login");
    let package = state
        .provider_catalog
        .package(
            "claude-code",
            &plugin.plugin_version,
            &plugin.generation_digest,
        )
        .unwrap();
    let input = Request {
        account_id: id.clone(),
        machine_id: "ovh".into(),
        method: "claude-subscription".into(),
        provider_version: plugin.plugin_version.clone(),
        generation_digest: plugin.generation_digest.clone(),
    };
    let claim = store
        .claim_native_provider_login("owner", &login, &input)
        .await
        .unwrap();
    let key = store
        .machine_encryption_public_key("ovh")
        .await
        .unwrap()
        .unwrap();
    let scope = DispatchScope {
        registry_revision: store.provider_accounts("owner").await.unwrap().revision,
        recipient_fingerprint: crate::admin::hex_sha256(key.as_bytes()),
    };
    store
        .with_provider_login_dispatch("owner", &login, &claim, &scope, || Ok(()))
        .await
        .unwrap();
    let completion = NativeCompletion {
        machine_id: input.machine_id,
        recipient_fingerprint: scope.recipient_fingerprint,
        profile: NativeProfileReceipt {
            account_id: id.clone(),
            provider_id: "claude-code".into(),
            request_id: claim.receipt.request_id,
            generation: claim.receipt.native_generation.unwrap(),
            method: input.method,
            provider_version: input.provider_version,
            generation_digest: input.generation_digest,
            auth_contract_fingerprint: package
                .manifest
                .compatibility
                .auth_contract_fingerprint
                .clone(),
            identity: NativeIdentity {
                authority: "claude-ai".into(),
                subject: id.as_str().into(),
                tenant: Some("fixture".into()),
            },
        },
    };
    store
        .record_native_login_completion("owner", &login, &completion)
        .await
        .unwrap();
    store
        .bind_native_login_identity("owner", &login, &completion, scope.registry_revision)
        .await
        .unwrap();
    id
}

pub(super) async fn exercise(auth: AuthenticatedProductRequest, reset: bool) {
    let dir = tempfile::tempdir().unwrap();
    let (state, store) = restricted_state(dir.path(), &["claude-code=ovh".into()]).await;
    let id = signed_in(&state).await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let connection = state.machine_control.install(
        "ovh".into(),
        "epoch".into(),
        false,
        MACHINE_PROTOCOL_VERSION,
        tx,
    );
    let client = AccountTestClient::new(accounts_routes().with_state(state.clone()), auth).await;
    let base = format!("{ROOT}/{}/usage", id.as_str());
    let read = ok(&client, "GET", &base, Value::Null).await;
    assert_eq!(read["resets_supported"], true, "{read}");
    let list = ok(&client, "GET", &format!("{ROOT}/usage"), Value::Null).await;
    assert_eq!(list["accounts"][0]["account_id"], id.as_str());
    let (path, body) = if reset {
        let schedule = format!("{base}/reset/schedule");
        let fire = now_ms() + 600_000;
        let saved = ok(
            &client,
            "PUT",
            &schedule,
            json!({"confirm":"confirm","fire_at_ms":fire}),
        )
        .await;
        assert_eq!(saved["reset_schedule"]["fire_at_ms"], fire);
        assert_eq!(
            store
                .account_reset_schedule("owner", id.as_str())
                .await
                .unwrap()
                .unwrap()
                .fire_at_ms,
            fire
        );
        ok(&client, "DELETE", &schedule, Value::Null).await;
        assert!(
            store
                .account_reset_schedule("owner", id.as_str())
                .await
                .unwrap()
                .is_none()
        );
        (
            format!("{base}/reset"),
            json!({"confirm":"confirm","expected_credit_id":"grant:1"}),
        )
    } else {
        (base, Value::Null)
    };
    let (reply, ()) = tokio::join!(ok(&client, "POST", &path, body), async {
        let command = tokio::time::timeout(std::time::Duration::from_secs(4), rx.recv())
            .await
            .unwrap()
            .unwrap();
        let (request_id, payload) = match command {
            MachineCommand::CollectNativeUsage {
                request_id,
                profile,
            } if !reset => {
                assert_eq!(profile.account_id, id);
                (
                    request_id,
                    json!({"status":"available","rate_limits":{"fixture":42}}),
                )
            }
            MachineCommand::ConsumeNativeReset {
                request_id,
                profile,
                request,
                ..
            } if reset => {
                assert_eq!(profile.account_id, id);
                assert_eq!(request.expected_credit_id.as_deref(), Some("grant:1"));
                (request_id, json!({"outcome":"reset","credit_id":"grant:1"}))
            }
            _ => panic!("unexpected usage dispatch"),
        };
        state.machine_control.record_remote(
            &connection,
            MachineEvent::PluginHostResponse {
                request_id,
                accepted: true,
                started: true,
                payload: Some(payload),
                busy: None,
                detail: None,
            },
        );
    });
    if reset {
        assert_eq!(reply["outcome"], "reset");
        assert_eq!(reply["credit_id"], "grant:1");
    } else {
        assert_eq!(reply["usage"]["rate_limits"]["fixture"], 42, "{reply}");
    }
}
