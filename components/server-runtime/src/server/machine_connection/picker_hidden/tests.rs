use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use base64::Engine as _;

use super::super::{MachineSnapshots, spawn_machine_presence_sweeper};
use super::matches;
use crate::config::{Config, Handle, Scope, check_text};
use crate::core::{Hub, Outbound};
use crate::machine_control::MachineControl;
use crate::machine_convergence::{
    ConvergenceFreeze, ConvergenceState, DesiredComponentSource, PluginDesiredSource,
};
use crate::runtime_router::RuntimeRouter;
use crate::service_identity::ServiceIdentity;
use crate::store::Store;

#[test]
fn picker_hidden_patterns_match_exact_ids_and_byte_exact_prefixes() {
    assert!(matches("argus", "argus"));
    assert!(!matches("argus-old", "argus"));
    assert!(matches("od-project", "od-*"));
    assert!(matches("od-", "od-*"));
    assert!(!matches("my-od-project", "od-*"));
    assert!(!matches("OD-project", "od-*"));
    assert!(!matches("Argus", "argus"));
}

#[tokio::test]
async fn picker_hidden_summary_is_republished_after_service_reload() {
    assert_picker_hidden_republish(false).await;
}

#[tokio::test]
async fn picker_hidden_summary_retries_after_a_failed_inventory_read() {
    assert_picker_hidden_republish(true).await;
}

async fn assert_picker_hidden_republish(fail_first_read: bool) {
    let root = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", root.path().join("fixture.sqlite").display());
    let store = Store::connect(&url, root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let token = store
        .create_machine_enrollment("hawk", "Hawk", 60)
        .await
        .unwrap();
    let public_key = "ssh-ed25519 QUJD";
    let mut key = [0_u8; 32];
    key[0] = 9;
    let encryption_key = base64::engine::general_purpose::STANDARD.encode(key);
    store
        .consume_machine_enrollment(&token, public_key, &encryption_key)
        .await
        .unwrap();
    let inventory = serde_json::json!({
        "workspaces": [
            {"id":"od-1","display_name":"Draft","canonical_path":"/work/design"},
            {"id":"cowboy","display_name":"od-cowboy","canonical_path":"/work/cowboy"},
            {"id":"OD-2","display_name":"od-2","canonical_path":"/work/design2"},
        ]
    });
    store
        .machine_connected(
            "hawk", public_key, "epoch", "linux", "x86_64", "local", &inventory,
        )
        .await
        .unwrap();
    let snapshots = MachineSnapshots {
        store: Some(store.clone()),
        hub: Hub::new(),
        runtime_router: RuntimeRouter::new(),
        machine_control: Arc::new(MachineControl::new(ServiceIdentity::fixture())),
        desired_components: Arc::new(DesiredComponentSource::load(None, 0).unwrap()),
        component_convergence: Arc::new(ConvergenceState::default()),
        convergence_freeze: Arc::new(ConvergenceFreeze::new(root.path())),
        desired_plugins: Arc::new(PluginDesiredSource::new(root.path())),
        product_auth_enabled: true,
        revision: Arc::new(AtomicU64::new(0)),
        service_config: Handle::new(Config::defaults(Scope::Service)),
    };
    let before = snapshots.load().await.unwrap().pop().unwrap();
    if !fail_first_read {
        let mut held = crate::store::fixtures::SqliteMainContention::hold(&store).await;
        let message = tokio::time::timeout(Duration::from_secs(3), snapshots.connect_message())
            .await
            .expect("connect inventory must progress before writer release")
            .unwrap();
        let Outbound::Machines {
            machines,
            resync: true,
            ..
        } = message
        else {
            panic!("expected authoritative connect inventory");
        };
        assert_eq!(machines.len(), 1);
        assert_eq!(machines[0].id, before.id);
        assert_eq!(machines[0].workspaces, before.workspaces);
        assert!(
            tokio::time::timeout(Duration::from_millis(80), snapshots.load())
                .await
                .is_err()
        );
        held.assert_held();
        held.release().await;
    }
    assert!(before.picker_hidden_workspaces.is_empty());
    let old_payload = serde_json::to_value(&before).unwrap();
    assert!(old_payload.get("picker_hidden_workspaces").is_none());
    assert_eq!(
        serde_json::from_value::<crate::machine_protocol::MachineSummary>(old_payload).unwrap(),
        before
    );
    let mut frames = snapshots.hub.subscribe();
    let (shutdown_tx, shutdown) = tokio::sync::watch::channel(false);
    let task = spawn_machine_presence_sweeper(Some(&store), &snapshots, &shutdown).unwrap();
    for (patterns, expected) in [
        (r#"["od-1", "od-*", "missing"]"#, vec!["od-1"]),
        ("[]", vec![]),
    ] {
        let report = check_text(
            Scope::Service,
            &format!("schema = 1\n[projects]\npicker_hidden = {patterns}\n"),
            None,
        );
        let fail_read = fail_first_read && !expected.is_empty();
        if fail_read {
            store
                .execute_for_test("ALTER TABLE machines RENAME TO machines_suspended")
                .await
                .unwrap();
        }
        snapshots.service_config.reload(&report).unwrap();
        if fail_read {
            // One configuration edit and the initial sweep can trigger at
            // most two attempts. Keep the failure in place through a retry.
            tokio::time::timeout(Duration::from_secs(5), async {
                while snapshots.revision.load(Ordering::Acquire) < 3 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            assert!(matches!(
                frames.try_recv(),
                Err(tokio::sync::broadcast::error::TryRecvError::Empty)
            ));
            store
                .execute_for_test("ALTER TABLE machines_suspended RENAME TO machines")
                .await
                .unwrap();
        }
        let frame = tokio::time::timeout(Duration::from_secs(5), frames.recv())
            .await
            .unwrap()
            .unwrap();
        let Outbound::Machines {
            machines,
            resync: false,
            ..
        } = frame.outbound()
        else {
            panic!("expected Machines broadcast");
        };
        assert_eq!(machines[0].picker_hidden_workspaces, expected);
        if expected.contains(&"od-1") {
            let mut keys = vec!["od-1".to_owned(); 301];
            keys.push("public".into());
            assert_eq!(snapshots.visible_workspace_count(&keys), 1);
        }
        assert_eq!(machines[0].workspaces, before.workspaces);
    }
    shutdown_tx.send(true).unwrap();
    task.await.unwrap();
}
