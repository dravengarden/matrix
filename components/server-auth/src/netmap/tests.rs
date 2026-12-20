use p256::{
    ecdsa::{Signature, SigningKey, signature::Signer},
    pkcs8::EncodePublicKey,
};
use rand::rngs::OsRng;

use super::*;

const NOW: i64 = 1_700_000_000_000;

fn spki(key: &SigningKey) -> Vec<u8> {
    key.verifying_key()
        .to_public_key_der()
        .unwrap()
        .as_bytes()
        .to_vec()
}

fn sign(key: &SigningKey, bytes: &[u8]) -> Vec<u8> {
    let signature: Signature = key.sign(bytes);
    signature.to_bytes().to_vec()
}

fn sign_hints(entry: &mut NetmapEntry, key: &SigningKey) {
    entry.hints_signature = sign(key, &entry.hints.signing_bytes(&entry.identity).unwrap());
}

struct Fixture {
    owner: SigningKey,
    node: SigningKey,
    pins: OwnerKeyPins,
}

impl Fixture {
    fn new() -> Self {
        let owner = SigningKey::random(&mut OsRng);
        let pins = OwnerKeyPins::try_from(vec![spki(&owner)]).unwrap();
        Self {
            owner,
            node: SigningKey::random(&mut OsRng),
            pins,
        }
    }

    fn map(&self, seq: u64, generation: u64) -> Netmap {
        let identity = StableNodeIdentity {
            node_id: "hawk".into(),
            role: "home".into(),
            pubkey_p256_spki: spki(&self.node),
            generation,
        };
        let mut entry = NetmapEntry {
            owner_signature: sign(&self.owner, &identity.signing_bytes().unwrap()),
            identity,
            hints: EndpointHints {
                lan_ips: vec!["192.168.1.2".parse().unwrap()],
                tailnet_ip: Some("100.64.0.2".parse().unwrap()),
                edge_hostname: Some("hawk-edge.example".into()),
                sealing_pubkey_hint: Some([7; 32]),
                issued_at_ms: NOW,
            },
            hints_signature: vec![],
        };
        sign_hints(&mut entry, &self.node);
        Netmap {
            seq,
            not_after_ms: NOW + 86_400_000,
            entries: vec![entry],
            revocations: vec![],
        }
    }
}

fn revoke(generation: u64) -> NodeRevocation {
    NodeRevocation {
        node_id: "hawk".into(),
        revoked_generation: generation,
    }
}

fn reload(state: &NetmapFloorState) -> NetmapFloorState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
}

#[test]
fn dhcp_update_needs_only_node_signature() {
    let f = Fixture::new();
    let mut map = f.map(1, 1);
    let mut state = NetmapFloorState::default();
    apply_netmap(&mut state, &f.pins, &map, NOW).unwrap();
    let original = map.entries[0].owner_signature.clone();
    map.seq += 1;
    map.entries[0].hints.lan_ips[0] = "192.168.1.3".parse().unwrap();
    map.entries[0].hints.issued_at_ms += 1;
    assert!(apply_netmap(&mut state, &f.pins, &map, NOW + 1).is_err());
    sign_hints(&mut map.entries[0], &f.owner);
    assert!(apply_netmap(&mut state, &f.pins, &map, NOW + 1).is_err());
    sign_hints(&mut map.entries[0], &f.node);
    apply_netmap(&mut state, &f.pins, &map, NOW + 1).unwrap();
    assert_eq!(original, map.entries[0].owner_signature);
    assert_eq!(state.highest_seq, 2);
}

#[test]
fn sequence_and_content_survive_restart() {
    let f = Fixture::new();
    let mut state = NetmapFloorState::default();
    let mut map = f.map(0, 1);
    apply_netmap(&mut state, &f.pins, &map, NOW).unwrap();
    let mut state = reload(&state);
    apply_netmap(&mut state, &f.pins, &map, NOW).unwrap();
    map.not_after_ms -= 1;
    assert!(apply_netmap(&mut state, &f.pins, &map, NOW).is_err());
    map.seq = 2;
    apply_netmap(&mut state, &f.pins, &map, NOW).unwrap();
    map.seq = 1;
    assert!(apply_netmap(&mut state, &f.pins, &map, NOW).is_err());
    assert_eq!(state.highest_seq, 2);
}

#[test]
fn revocations_are_monotonic_even_when_omitted_or_lowered() {
    let f = Fixture::new();
    let mut state = NetmapFloorState::default();
    let mut map = f.map(1, 2);
    apply_netmap(&mut state, &f.pins, &map, NOW).unwrap();
    map.seq = 2;
    map.entries.clear();
    map.revocations = vec![revoke(1), revoke(2), revoke(0)];
    assert_eq!(
        apply_netmap(&mut state, &f.pins, &map, NOW).unwrap(),
        ["hawk"]
    );
    let mut state = reload(&state);
    assert!(
        apply_netmap(&mut state, &f.pins, &map, NOW)
            .unwrap()
            .is_empty()
    );
    map.seq = 3;
    map.revocations = vec![revoke(1)];
    assert!(
        apply_netmap(&mut state, &f.pins, &map, NOW)
            .unwrap()
            .is_empty()
    );
    for generation in [1, 2] {
        assert!(apply_netmap(&mut state, &f.pins, &f.map(4, generation), NOW).is_err());
    }
    apply_netmap(&mut state, &f.pins, &f.map(4, 3), NOW).unwrap();
    assert_eq!(state.revoked_generations["hawk"], 2);
}

#[test]
fn same_map_removals_apply_before_admission_and_failure_is_atomic() {
    let f = Fixture::new();
    let mut state = NetmapFloorState::default();
    let mut map = f.map(1, 0);
    map.revocations.push(revoke(0));
    assert!(apply_netmap(&mut state, &f.pins, &map, NOW).is_err());
    assert_eq!(state, NetmapFloorState::default());
    map.entries = f.map(1, 1).entries;
    assert_eq!(
        apply_netmap(&mut state, &f.pins, &map, NOW).unwrap(),
        ["hawk"]
    );
    let before = state.clone();
    map.seq += 1;
    map.revocations.push(NodeRevocation {
        node_id: "other".into(),
        revoked_generation: 5,
    });
    map.entries[0].identity.role = "other".into();
    assert!(apply_netmap(&mut state, &f.pins, &map, NOW).is_err());
    assert_eq!(state, before);
}

#[test]
fn only_locally_pinned_owners_are_trusted() {
    let f = Fixture::new();
    let other = Fixture::new();
    let map = f.map(1, 1);
    let mut state = NetmapFloorState::default();
    assert!(apply_netmap(&mut state, &other.pins, &map, NOW).is_err());
    let pins = OwnerKeyPins::try_from(vec![spki(&other.owner), spki(&f.owner)]).unwrap();
    apply_netmap(&mut state, &pins, &map, NOW).unwrap();
    assert!(apply_netmap(&mut state, &other.pins, &map, NOW).is_err());
    for keys in [
        vec![],
        vec![vec![0]],
        vec![spki(&f.owner); 2],
        vec![spki(&f.owner); 3],
    ] {
        assert!(OwnerKeyPins::try_from(keys).is_err());
    }
}

#[test]
fn hints_cannot_cross_generations_and_active_ids_are_unique() {
    let f = Fixture::new();
    let mut state = NetmapFloorState::default();
    let mut map = f.map(1, 2);
    map.entries[0].hints_signature = f.map(1, 1).entries.remove(0).hints_signature;
    assert!(apply_netmap(&mut state, &f.pins, &map, NOW).is_err());
    sign_hints(&mut map.entries[0], &f.node);
    map.entries.extend(f.map(1, 3).entries);
    assert!(apply_netmap(&mut state, &f.pins, &map, NOW).is_err());
}

#[test]
fn closed_schema_rejects_extra_fields_at_every_level() {
    let mut map = Fixture::new().map(1, 2);
    map.revocations.push(revoke(1));
    for pointer in [
        "",
        "/entries/0",
        "/entries/0/identity",
        "/entries/0/hints",
        "/revocations/0",
    ] {
        let mut value = serde_json::to_value(&map).unwrap();
        value.pointer_mut(pointer).unwrap()["extra"] = true.into();
        assert!(serde_json::from_value::<Netmap>(value).is_err());
    }
}

#[test]
fn remote_deadline_is_inclusive_and_never_renewed_by_rereading() {
    let f = Fixture::new();
    let mut state = NetmapFloorState::default();
    let map = f.map(1, 1);
    assert!(apply_netmap(&mut state, &f.pins, &map, NOW - 1).is_err());
    apply_netmap(&mut state, &f.pins, &map, NOW).unwrap();
    let deadline = map.not_after_ms;
    assert!(evaluate_cache_freshness(&map, deadline).remote_auth_allowed);
    apply_netmap(&mut state, &f.pins, &map, deadline + 1).unwrap();
    assert_eq!(
        evaluate_cache_freshness(&map, deadline + 1),
        CacheFreshness {
            local_session_allowed: true,
            remote_auth_allowed: false
        }
    );
}

#[test]
fn retained_pack_privileges_require_approval_even_with_empty_diff() {
    use PermissionLevel::*;
    for capability in ["secret", "custody", "deploy", "netmap", "host-admin"] {
        let unchanged = ["read", capability];
        let action = Action::PackDeployment {
            artifact_digest: &[1; 32],
            held_capabilities: &unchanged,
        };
        assert_eq!(classify_action(action), CardeaApproved);
        let replacement = Action::PackDeployment {
            artifact_digest: &[2; 32],
            held_capabilities: &unchanged,
        };
        assert_ne!(action, replacement);
        assert_eq!(classify_action(replacement), CardeaApproved);
    }
    assert_eq!(
        classify_action(Action::PackDeployment {
            artifact_digest: &[3; 32],
            held_capabilities: &["read"],
        }),
        Normal
    );
}

#[test]
fn forward_changes_require_approval_and_accepted_rollback_is_exempt() {
    use Action::*;
    for action in [
        ForwardHostChange,
        ForwardNixosChange,
        ForwardKernelChange,
        ForwardWatchdogChange,
        ForwardDomainAChange,
        WorkerDeployment,
        DeviceEnrollment,
        DeviceReplacement,
    ] {
        assert_eq!(classify_action(action), PermissionLevel::CardeaApproved);
    }
    for action in [
        RollbackToLastAcceptedRelease,
        EverydayTurn,
        WorkspaceRead,
        WorkspaceEdit,
        DevelopmentBuild,
    ] {
        assert_eq!(classify_action(action), PermissionLevel::Normal);
    }
}

#[test]
fn signing_tuples_have_stable_wire_bytes() {
    let identity = StableNodeIdentity {
        node_id: "a".into(),
        role: "browser".into(),
        pubkey_p256_spki: vec![1, 255],
        generation: u64::MAX,
    };
    assert_eq!(
        identity.signing_bytes().unwrap(),
        br#"["matrix.node-identity.v1","a","browser",[1,255],18446744073709551615]"#
    );
    let hints = EndpointHints {
        lan_ips: vec!["::1".parse().unwrap()],
        tailnet_ip: None,
        edge_hostname: None,
        sealing_pubkey_hint: None,
        issued_at_ms: 42,
    };
    assert_eq!(
        hints.signing_bytes(&identity).unwrap(),
        br#"["matrix.endpoint-hints.v1","a",18446744073709551615,["::1"],null,null,"sealing.x25519",null,42]"#
    );
}
