use super::*;
use crate::dialer::{Authenticated, DialConnector, NetworkContext, NodeId, Target};
use crate::peer_router::{PeerConnectionHandle, PeerRouterError, PeerRpcEnvelope, PeerRpcKind};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
};
use tokio::sync::watch;
use tokio::time::{Duration, advance};

const LOCAL: &str = r#"
[local]
host_id = "falcon"
role = "home"
deny_vendors = ["blocked"]
pin_runtime_host = "falcon"
allow_fallback_hosts = ["spare"]
allow_duplicate_login = false
allowed_peer_rpcs = [{from="home", to="home", kinds=["brain_stream", "brain_blob"]}]
"#;

const PEER: &str = r#"
host_id = "hawk"
role = "home"
deny_vendors = []
allow_fallback_hosts = []
allow_duplicate_login = false
allowed_peer_rpcs = [{from="home", to="home", kinds=["brain_stream"]}]
"#;

fn fixture() -> (tempfile::TempDir, PolicyLoader) {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let uid = dir.path().metadata().unwrap().uid();
    let path = dir.path().join("machine-floor.toml");
    fs::write(
        &path,
        format!("{LOCAL}\n[[peers]]\n{PEER}\n[revoked_generation]\nhawk=1"),
    )
    .unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(
        dir.path().join("placement.toml"),
        format!(
            r#"{LOCAL}
[[peers]]
generation = 2
tailnet_ip = "100.64.0.1"
edge_hostname = "hawk-edge.stormbird.xyz"
[peers.policy]
{PEER}"#
        ),
    )
    .unwrap();
    fs::set_permissions(
        dir.path().join("placement.toml"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    // Even root-run tests can have a world-writable temporary ancestor.
    (dir, PolicyLoader::for_test((uid != 0).then_some(uid)))
}

#[test]
fn authority_requires_bounded_regular_owned_file() {
    let (dir, loader) = fixture();
    let root = dir.path();
    let path = root.join("machine-floor.toml");
    let valid = fs::read_to_string(&path).unwrap();
    loader.load(root).unwrap();
    let uid = path.metadata().unwrap().uid();
    assert!(
        PolicyLoader::for_test(Some(uid.wrapping_add(1)))
            .load(root)
            .is_err()
    );
    if uid != 0 {
        assert!(PolicyLoader::default().load(root).is_err());
    }
    for mode in [0o664, 0o646] {
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        assert!(loader.load(root).is_err());
    }
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(&path, format!("unknown = true\n{valid}")).unwrap();
    assert!(loader.load(root).is_err());
    fs::write(&path, valid.clone() + &" ".repeat(65536 - valid.len())).unwrap();
    loader.load(root).unwrap();
    fs::write(&path, valid.clone() + &" ".repeat(65537 - valid.len())).unwrap();
    assert!(loader.load(root).is_err());
    fs::write(&path, valid).unwrap();
    fs::rename(&path, root.join("real")).unwrap();
    symlink("real", &path).unwrap();
    assert!(loader.load(root).is_err());
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(loader.load(root).is_err());
}

#[test]
fn policy_directory_rejects_links_and_untrusted_modes() {
    let (dir, loader) = fixture();
    let root = dir.path();
    loader.load(root).unwrap();
    let link = root.join("link");
    symlink(root, &link).unwrap();
    assert!(loader.load(&link).is_err());
    for mode in [0o775, 0o757] {
        fs::set_permissions(root, fs::Permissions::from_mode(mode)).unwrap();
        assert!(loader.load(root).is_err());
    }
}

#[test]
fn production_rejects_relative_paths_traversal_and_writable_ancestors() {
    let loader = PolicyLoader::default();
    for path in ["relative", "/etc/../etc"] {
        let error = loader.load(std::path::Path::new(path)).err().unwrap();
        assert!(
            error
                .to_string()
                .contains("absolute without parent traversal")
        );
    }
    let (dir, _) = fixture();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o777)).unwrap();
    let child = dir.path().join("child");
    fs::create_dir(&child).unwrap();
    let error = loader.load(&child).err().unwrap();
    assert!(
        error
            .to_string()
            .contains("untrusted policy directory ancestor")
    );
}

#[test]
fn placement_requires_a_bounded_regular_file_without_write_sharing() {
    let (dir, loader) = fixture();
    let root = dir.path();
    let path = root.join("placement.toml");
    let valid = fs::read_to_string(&path).unwrap();
    loader.load(root).unwrap();
    for mode in [0o664, 0o646] {
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        assert!(loader.load(root).is_err());
    }
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(&path, valid.clone() + &" ".repeat(65537 - valid.len())).unwrap();
    assert!(loader.load(root).is_err());
    fs::write(&path, valid).unwrap();
    fs::rename(&path, root.join("real")).unwrap();
    symlink("real", &path).unwrap();
    assert!(loader.load(root).is_err());
    fs::remove_file(&path).unwrap();
    rustix::fs::mkfifoat(rustix::fs::CWD, &path, rustix::fs::Mode::RUSR).unwrap();
    assert!(loader.load(root).is_err());
}

#[test]
fn hosted_session_forwarding_requires_a_home_destination() {
    let (dir, loader) = fixture();
    for role in ["home", "client", "runtime_only"] {
        let policy = LOCAL
            .replace("role = \"home\"", &format!("role = \"{role}\""))
            .replace("to=\"home\"", &format!("to=\"{role}\""))
            .replace(
                "\"brain_stream\", \"brain_blob\"",
                "\"hosted_session_mcp_forward\"",
            );
        for name in ["machine-floor.toml", "placement.toml"] {
            fs::write(dir.path().join(name), &policy).unwrap();
        }
        assert_eq!(loader.load(dir.path()).is_ok(), role == "home", "{role}");
    }
}

#[test]
fn placement_can_only_narrow_directional_floor() {
    let (dir, loader) = fixture();
    let path = dir.path().join("placement.toml");
    let valid = fs::read_to_string(&path).unwrap();
    for (key, change) in [
        ("[\"blocked\"]", "[]"),
        ("false", "true"),
        (
            "pin_runtime_host = \"falcon\"",
            "pin_runtime_host = \"other\"",
        ),
        ("[\"spare\"]", "[\"other\"]"),
        ("brain_blob", "deploy"),
        ("spare", "127.0.0.1"),
        ("generation = 2", "generation = 1"),
        ("generation = 2", "unknown = 2"),
        (
            "brain_blob\"]}",
            "brain_blob\"]}, {from=\"home\",to=\"home\",kinds=[]}",
        ),
    ] {
        fs::write(&path, valid.replacen(key, change, 1)).unwrap();
        assert!(loader.load(dir.path()).is_err(), "{change}");
    }
    fs::write(
        &path,
        valid
            .replace("\"blocked\"", "\"blocked\", \"extra\"")
            .replace(", \"brain_blob\"", "")
            .replace("[\"spare\"]", "[]")
            .replace("pin_runtime_host = \"falcon\"", ""),
    )
    .unwrap();
    let policy = loader.load(dir.path()).unwrap().local;
    assert_eq!(policy.pin_runtime_host.as_deref(), Some("falcon"));
    assert!(policy.allow_fallback_hosts.is_empty());
    assert_eq!(policy.deny_vendors.len(), 2);
    assert_eq!(policy.allowed_peer_rpcs[0].kinds.len(), 1);
}

#[test]
fn matching_files_cannot_relax_runtime_ceiling_or_duplicate_peers() {
    let (dir, loader) = fixture();
    for invalid in [
        LOCAL
            .replace("from=\"home\"", "from=\"runtime_only\"")
            .replace("brain_blob", "exec"),
        LOCAL.replace("home", "runtime_only"),
        LOCAL.replace("falcon", "bad id"),
        format!("{LOCAL}\n[[peers]]\n{PEER}\n[[peers]]\n{PEER}"),
    ] {
        fs::write(dir.path().join("machine-floor.toml"), &invalid).unwrap();
        fs::write(
            dir.path().join("placement.toml"),
            invalid.split("[[peers]]").next().unwrap(),
        )
        .unwrap();
        assert!(loader.load(dir.path()).is_err());
    }
}

#[derive(Default)]
struct Links {
    offline: AtomicBool,
    stalled: AtomicBool,
    probes: AtomicUsize,
}

#[derive(Clone, Default)]
struct Connector(Arc<Links>);

impl DialConnector for Connector {
    type Connection = PeerConnectionHandle;

    async fn connect(
        &self,
        node: &NodeId,
        target: Target<'_>,
    ) -> anyhow::Result<Authenticated<Self::Connection>> {
        anyhow::ensure!(
            !self.0.offline.load(SeqCst) || matches!(target, Target::CloudflareEdge(_)),
            "offline"
        );
        Ok(Authenticated {
            peer: node.clone(),
            connection: PeerConnectionHandle::new(node.clone(), 2),
        })
    }

    async fn probe(&self, _: &Self::Connection) -> anyhow::Result<()> {
        self.0.probes.fetch_add(1, SeqCst);
        if self.0.stalled.load(SeqCst) {
            std::future::pending::<()>().await;
        }
        anyhow::ensure!(!self.0.offline.load(SeqCst), "lost");
        Ok(())
    }
}

fn rpc(target_node_id: &NodeId) -> PeerRpcEnvelope<'_> {
    PeerRpcEnvelope {
        target_node_id,
        kind: PeerRpcKind::BrainStream,
        forward: None,
    }
}

async fn tick() {
    advance(Duration::from_secs(5)).await;
    tokio::task::yield_now().await;
}

#[tokio::test(start_paused = true)]
async fn heartbeat_drives_r1_r5_revokes_and_stops() {
    let (dir, loader) = fixture();
    let config = loader.load(dir.path()).unwrap();
    let connector = Connector::default();
    let service = PeerRuntimeService::from_config(config, NetworkContext::default(), |_| {
        Ok(connector.clone())
    })
    .unwrap();
    let peer = NodeId("hawk".into());
    let (_, direct) = service.route(rpc(&peer)).await.unwrap();
    let incoming = PeerConnectionHandle::new(peer.clone(), 2);
    service.register_inbound(&incoming).unwrap();
    service
        .admit_inbound(&incoming, rpc(&NodeId("falcon".into())))
        .unwrap();
    let (tx, rx) = watch::channel(false);
    let task = service
        .spawn_heartbeat_loop(Duration::from_secs(5), rx)
        .unwrap();
    let diagnostics =
        || serde_json::from_str::<serde_json::Value>(&service.diagnostics_json().unwrap()).unwrap();
    assert_eq!(diagnostics()[0]["active_leg"], "tailnet");
    assert_eq!(diagnostics()[0]["revoked_generation"], 1);
    connector.0.offline.store(true, SeqCst);
    tokio::task::yield_now().await;
    assert!(direct.is_closed());
    assert_eq!(diagnostics()[0]["active_leg"], "edge");
    connector.0.offline.store(false, SeqCst);
    for _ in 0..12 {
        tick().await;
    }
    assert_eq!(diagnostics()[0]["active_leg"], "edge");
    tick().await;
    assert_eq!(diagnostics()[0]["active_leg"], "tailnet");
    let json = service.diagnostics_json().unwrap();
    for hidden in ["100.64.", "stormbird", "grant", "scope"] {
        assert!(!json.contains(hidden));
    }
    connector.0.stalled.store(true, SeqCst);
    tick().await;
    let closed = service.apply_revocations(&[(peer.clone(), 2)]);
    assert!(incoming.is_closed() && closed.contains(&incoming.id()));
    assert_eq!(closed.len(), 2);
    assert_eq!(
        service.route(rpc(&peer)).await.unwrap_err(),
        PeerRouterError::PeerRevoked
    );
    tx.send(true).unwrap();
    task.await.unwrap();
}

#[test]
fn endpoint_refresh_cannot_replace_static_policy() {
    let (dir, loader) = fixture();
    let config = loader.load(dir.path()).unwrap();
    let mut policy = config.peers[0].policy.clone();
    let endpoints = config.peers[0].endpoints();
    let service = PeerRuntimeService::from_config(config, NetworkContext::default(), |_| {
        Ok(Connector::default())
    })
    .unwrap();
    let node = NodeId(policy.host_id.clone());
    service
        .install_peer(
            node.clone(),
            3,
            policy.clone(),
            endpoints.clone(),
            Connector::default(),
        )
        .unwrap();
    policy.allowed_peer_rpcs[0]
        .kinds
        .insert(PeerRpcKind::Deploy);
    assert_eq!(
        service.install_peer(node, 3, policy, endpoints, Connector::default()),
        Err(PeerRouterError::InvalidIdentity)
    );
}

#[tokio::test(start_paused = true)]
async fn silent_peer_does_not_block_other_ticks_or_shutdown() {
    let (dir, loader) = fixture();
    let config = loader.load(dir.path()).unwrap();
    let mut policy = config.peers[0].policy.clone();
    let endpoints = config.peers[0].endpoints();
    let silent = Connector::default();
    let live = Connector::default();
    let service = PeerRuntimeService::new(config.local, NetworkContext::default()).unwrap();
    service
        .install_peer(
            NodeId("hawk".into()),
            2,
            policy.clone(),
            endpoints.clone(),
            silent.clone(),
        )
        .unwrap();
    policy.host_id = "other".into();
    let other = NodeId(policy.host_id.clone());
    service
        .install_peer(
            other.clone(),
            2,
            policy,
            crate::dialer::NodeEndpoints {
                edge_hostname: None,
                ..endpoints
            },
            live.clone(),
        )
        .unwrap();
    service.set_network(NetworkContext { on_cellular: true });
    service.route(rpc(&other)).await.unwrap();
    service.route(rpc(&NodeId("hawk".into()))).await.unwrap();
    silent.0.stalled.store(true, SeqCst);
    let (tx, rx) = watch::channel(false);
    let task = service
        .spawn_heartbeat_loop(Duration::from_secs(5), rx.clone())
        .unwrap();
    assert!(
        service
            .spawn_heartbeat_loop(Duration::from_secs(5), rx)
            .is_err()
    );
    tokio::task::yield_now().await;
    tick().await;
    assert_eq!(silent.0.probes.load(SeqCst), 1);
    assert_eq!(live.0.probes.load(SeqCst), 2);
    let now = tokio::time::Instant::now();
    drop(tx);
    task.await.unwrap();
    assert!(now.elapsed().is_zero());
    tick().await;
    assert_eq!(live.0.probes.load(SeqCst), 2);
}

#[test]
fn gate_checks_each_canonical_field_and_rejects_malformed_descriptors() {
    let accepted = r#"
executable_digest = "binary"
uid = 1001
state_root = "/state"
unit_name = "runtime.service"
unit_properties = { PrivateTmp = "yes" }
apparmor_profile = "confined"
argv = ["--private"]
env_fingerprint = "env"
egress_profile = "direct"
observed_egress = "192.0.2.1"
initial_instructions_digest = "instructions"
mcp_tool_schema_digest = "schema"
"#;
    let base: serde_json::Value = toml::from_str(accepted).unwrap();
    assert!(
        passthrough_equivalence_check(accepted, &base.to_string())
            .unwrap()
            .passed
    );
    for field in base.as_object().unwrap().keys() {
        let mut changed = base.clone();
        changed[field] = match field.as_str() {
            "uid" => 2.into(),
            "argv" => serde_json::json!([]),
            "unit_properties" => serde_json::json!({}),
            _ => "changed".into(),
        };
        let report = passthrough_equivalence_check(accepted, &changed.to_string()).unwrap();
        assert!(!report.passed);
        assert_eq!(report.diffs.len(), 1);
        assert_eq!(report.diffs[0].field, field);
    }
    let mut unknown = base.clone();
    unknown["other"] = true.into();
    for invalid in [
        "{}".into(),
        unknown.to_string(),
        base.to_string().replace(
            r#""PrivateTmp":"yes""#,
            r#""PrivateTmp":"no","PrivateTmp":"yes""#,
        ),
        format!("{accepted}\nunknown=true"),
        accepted.replace("binary", ""),
    ] {
        assert!(passthrough_equivalence_check(accepted, &invalid).is_err());
        assert!(passthrough_equivalence_check(&invalid, accepted).is_err());
    }
}
