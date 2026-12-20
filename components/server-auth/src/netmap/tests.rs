use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use p256::{
    ecdsa::{Signature, SigningKey, signature::Signer},
    pkcs8::EncodePublicKey,
};
use rand::rngs::OsRng;
use sha2::{Digest, Sha256};

use super::*;

const NOW: i64 = 1_700_000_000_000;

const RP_ID: &str = "example.com";
const ORIGIN: &str = "https://login.example.com";

fn pins(keys: Vec<Vec<u8>>) -> anyhow::Result<OwnerKeyPins> {
    OwnerKeyPins::new(RP_ID, ORIGIN, keys)
}

fn sign_assertion(assertion: &mut OwnerPasskeyAssertion, key: &SigningKey) {
    let mut message = assertion.authenticator_data.clone();
    message.extend(Sha256::digest(&assertion.client_data_json));
    let signature: Signature = key.sign(&message);
    assertion.signature_der = signature.to_der().as_bytes().to_vec();
}

fn assertion(identity: &StableNodeIdentity, key: &SigningKey) -> OwnerPasskeyAssertion {
    let mut authenticator_data = Sha256::digest(RP_ID).to_vec();
    authenticator_data.push(0x05);
    authenticator_data.extend(42_u32.to_be_bytes());
    let client = serde_json::json!({
        "type": "webauthn.get",
        "origin": ORIGIN,
        "challenge": URL_SAFE_NO_PAD.encode(Sha256::digest(identity.signing_bytes().unwrap())),
        "crossOrigin": false,
        "extra": "browser-specific data"
    });
    let mut assertion = OwnerPasskeyAssertion {
        authenticator_data,
        client_data_json: serde_json::to_vec_pretty(&client).unwrap(),
        signature_der: vec![],
    };
    sign_assertion(&mut assertion, key);
    assertion
}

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
        let pins = pins(vec![spki(&owner)]).unwrap();
        Self {
            owner,
            node: SigningKey::random(&mut OsRng),
            pins,
        }
    }

    fn entry(&self, id: &str, generation: u64) -> NetmapEntry {
        let identity = StableNodeIdentity {
            node_id: id.into(),
            role: "home".into(),
            pubkey_p256_spki: spki(&self.node),
            generation,
        };
        let mut entry = NetmapEntry {
            owner_assertion: assertion(&identity, &self.owner),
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
        entry
    }

    fn map(&self, seq: u64, generation: u64) -> Netmap {
        Netmap {
            seq,
            not_after_ms: NOW + 86_400_000,
            entries: vec![self.entry("hawk", generation)],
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
    let original = map.entries[0].owner_assertion.signature_der.clone();
    map.seq += 1;
    map.entries[0].hints.lan_ips[0] = "192.168.1.3".parse().unwrap();
    map.entries[0].hints.issued_at_ms += 1;
    let result = apply_netmap(&mut state, &f.pins, &map, NOW + 1).unwrap();
    assert_eq!(result.verified_entries[0].identity.node_id, "hawk");
    assert!(result.verified_entries[0].hints.is_none());

    map.seq += 1;
    sign_hints(&mut map.entries[0], &f.owner);
    let result = apply_netmap(&mut state, &f.pins, &map, NOW + 1).unwrap();
    assert!(result.verified_entries[0].hints.is_none());

    map.seq += 1;
    sign_hints(&mut map.entries[0], &f.node);
    let result = apply_netmap(&mut state, &f.pins, &map, NOW + 1).unwrap();
    let hints = result.verified_entries[0].hints.unwrap();
    assert_eq!(hints.lan_ips, map.entries[0].hints.lan_ips);
    assert_eq!(original, map.entries[0].owner_assertion.signature_der);
    assert_eq!(state.highest_seq, 4);
}

#[test]
fn webauthn_checks_signed_client_fields_and_authenticator_data() {
    let f = Fixture::new();
    let accepted = |entry: NetmapEntry| {
        let map = Netmap {
            entries: vec![entry],
            ..f.map(1, 1)
        };
        let mut state = NetmapFloorState::default();
        apply_netmap(&mut state, &f.pins, &map, NOW)
            .unwrap()
            .verified_entries
            .len()
            == 1
    };
    let entry = f.entry("hawk", 1);
    assert!(accepted(entry.clone()));
    for (field, value) in [
        ("type", serde_json::json!("webauthn.create")),
        ("origin", serde_json::json!("https://other.example.com")),
        (
            "challenge",
            serde_json::json!(URL_SAFE_NO_PAD.encode([0; 32])),
        ),
        ("crossOrigin", serde_json::json!(true)),
    ] {
        let mut changed = entry.clone();
        let a = &mut changed.owner_assertion;
        let mut client: serde_json::Value = serde_json::from_slice(&a.client_data_json).unwrap();
        client[field] = value;
        a.client_data_json = serde_json::to_vec(&client).unwrap();
        sign_assertion(a, &f.owner);
        assert!(!accepted(changed), "{field}");
    }
    for flags in [0x01, 0x04, 0x00] {
        let mut changed = entry.clone();
        changed.owner_assertion.authenticator_data[32] = flags;
        sign_assertion(&mut changed.owner_assertion, &f.owner);
        assert!(!accepted(changed), "flags {flags}");
    }
    let mut wrong_rp = entry.clone();
    wrong_rp.owner_assertion.authenticator_data[..32]
        .copy_from_slice(&Sha256::digest("other.example"));
    sign_assertion(&mut wrong_rp.owner_assertion, &f.owner);
    assert!(!accepted(wrong_rp));
    let mut truncated = entry.clone();
    truncated.owner_assertion.authenticator_data.truncate(33);
    sign_assertion(&mut truncated.owner_assertion, &f.owner);
    assert!(!accepted(truncated));
    let mut modified = entry.clone();
    modified.owner_assertion.client_data_json.push(b' ');
    assert!(!accepted(modified));
    let mut raw = entry;
    raw.owner_assertion.signature_der = sign(&f.owner, &raw.identity.signing_bytes().unwrap());
    assert!(!accepted(raw));
}

#[test]
fn sequence_and_content_survive_restart() {
    let f = Fixture::new();
    let mut state = NetmapFloorState::default();
    let mut map = f.map(0, 1);
    apply_netmap(&mut state, &f.pins, &map, NOW).unwrap();
    let mut state = reload(&state);
    apply_netmap(&mut state, &f.pins, &map, NOW).unwrap();
    let before = state.clone();
    map.revocations.push(revoke(1));
    assert!(apply_netmap(&mut state, &f.pins, &map, NOW).is_err());
    assert_eq!(state, before);
    map.revocations.clear();
    map.seq = 2;
    apply_netmap(&mut state, &f.pins, &map, NOW).unwrap();
    map.seq = 1;
    map.revocations.push(revoke(1));
    assert!(apply_netmap(&mut state, &f.pins, &map, NOW).is_err());
    assert_eq!(state.highest_seq, 2);
    assert!(state.revoked_generations.is_empty());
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
        apply_netmap(&mut state, &f.pins, &map, NOW)
            .unwrap()
            .newly_revoked,
        ["hawk"]
    );
    let mut state = reload(&state);
    assert!(
        apply_netmap(&mut state, &f.pins, &map, NOW)
            .unwrap()
            .newly_revoked
            .is_empty()
    );
    map.seq = 3;
    map.revocations = vec![revoke(1)];
    assert!(
        apply_netmap(&mut state, &f.pins, &map, NOW)
            .unwrap()
            .newly_revoked
            .is_empty()
    );
    for generation in [1, 2] {
        let replay = f.map(3 + generation, generation);
        let result = apply_netmap(&mut state, &f.pins, &replay, NOW).unwrap();
        assert!(result.verified_entries.is_empty());
    }
    let replacement = f.map(6, 3);
    let result = apply_netmap(&mut state, &f.pins, &replacement, NOW).unwrap();
    assert_eq!(result.verified_entries.len(), 1);
    assert_eq!(state.revoked_generations["hawk"], 2);
}

#[test]
fn revocations_survive_bad_entries_and_excessive_expiry() {
    let f = Fixture::new();
    let mut state = NetmapFloorState::default();
    let mut map = f.map(1, 0);
    map.revocations.push(revoke(0));
    map.not_after_ms += 1;
    let mut bad = f.entry("untrusted", 1);
    bad.identity.role = "other".into();
    let mut stale = f.entry("stale", 1);
    stale.hints_signature.clear();
    map.entries.extend([bad, stale, f.entry("valid", 1)]);
    let result = apply_netmap(&mut state, &f.pins, &map, NOW).unwrap();
    assert_eq!(result.newly_revoked, ["hawk"]);
    assert!(!result.freshness.remote_auth_allowed);
    assert!(result.freshness.local_session_allowed);
    assert_eq!(result.verified_entries.len(), 2);
    assert_eq!(result.verified_entries[0].identity.node_id, "stale");
    assert!(result.verified_entries[0].hints.is_none());
    assert_eq!(result.verified_entries[1].identity.node_id, "valid");
    assert!(result.verified_entries[1].hints.is_some());
    assert_eq!(state.highest_seq, 1);
    assert_eq!(state.highest_observed_ms, NOW);
    assert_eq!(state.revoked_generations["hawk"], 0);

    let mut state = reload(&state);
    map.seq += 1;
    map.not_after_ms = NOW - 1;
    map.revocations = vec![revoke(2)];
    let result = apply_netmap(&mut state, &f.pins, &map, NOW).unwrap();
    assert_eq!(result.newly_revoked, ["hawk"]);
    assert!(!result.freshness.remote_auth_allowed);
    assert_eq!(state.revoked_generations["hawk"], 2);
}

#[test]
fn only_locally_pinned_owners_are_trusted() {
    let f = Fixture::new();
    let other = Fixture::new();
    let map = f.map(1, 1);
    let mut state = NetmapFloorState::default();
    let both = pins(vec![spki(&other.owner), spki(&f.owner)]).unwrap();
    for (keys, count) in [(&other.pins, 0), (&both, 1), (&other.pins, 0)] {
        let result = apply_netmap(&mut state, keys, &map, NOW).unwrap();
        assert_eq!(result.verified_entries.len(), count);
    }
    for keys in [
        vec![],
        vec![vec![0]],
        vec![spki(&f.owner); 2],
        vec![spki(&f.owner); 3],
    ] {
        assert!(pins(keys).is_err());
    }
}

#[test]
fn hints_cannot_cross_generations_and_active_ids_are_unique() {
    let f = Fixture::new();
    let mut state = NetmapFloorState::default();
    let mut map = f.map(1, 2);
    map.entries[0].hints_signature = f.map(1, 1).entries.remove(0).hints_signature;
    let result = apply_netmap(&mut state, &f.pins, &map, NOW).unwrap();
    assert!(result.verified_entries[0].hints.is_none());
    map.seq += 1;
    sign_hints(&mut map.entries[0], &f.node);
    map.entries.extend(f.map(1, 3).entries);
    map.entries.push(f.entry("other", 1));
    let result = apply_netmap(&mut state, &f.pins, &map, NOW).unwrap();
    assert_eq!(result.verified_entries.len(), 1);
    assert_eq!(result.verified_entries[0].identity.node_id, "other");
}

#[test]
fn closed_schema_rejects_extra_fields_at_every_level() {
    let mut map = Fixture::new().map(1, 2);
    map.revocations.push(revoke(1));
    for pointer in [
        "",
        "/entries/0",
        "/entries/0/identity",
        "/entries/0/owner_assertion",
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
    let result = apply_netmap(&mut state, &f.pins, &map, NOW - 1).unwrap();
    assert!(!result.freshness.remote_auth_allowed);
    assert!(evaluate_cache_freshness(&mut state, &map, NOW).remote_auth_allowed);
    let deadline = map.not_after_ms;
    assert!(evaluate_cache_freshness(&mut state, &map, deadline).remote_auth_allowed);
    assert_eq!(
        evaluate_cache_freshness(&mut state, &map, deadline + 1),
        CacheFreshness {
            local_session_allowed: true,
            remote_auth_allowed: false
        }
    );
    let mut state = reload(&state);
    assert!(!evaluate_cache_freshness(&mut state, &map, deadline).remote_auth_allowed);
    let result = apply_netmap(&mut state, &f.pins, &map, deadline).unwrap();
    assert!(!result.freshness.remote_auth_allowed);
    assert_eq!(state.highest_observed_ms, deadline + 1);
}

#[test]
fn clock_rollback_fences_remote_auth_but_still_applies_revocations() {
    let f = Fixture::new();
    let mut state = NetmapFloorState::default();
    let map = f.map(1, 1);
    apply_netmap(&mut state, &f.pins, &map, NOW).unwrap();
    assert!(evaluate_cache_freshness(&mut state, &map, NOW + 5).remote_auth_allowed);
    let mut state = reload(&state);
    let mut next = f.map(2, 2);
    next.revocations.push(revoke(1));
    let result = apply_netmap(&mut state, &f.pins, &next, NOW + 4).unwrap();
    assert_eq!(result.newly_revoked, ["hawk"]);
    assert!(!result.freshness.remote_auth_allowed);
    assert!(result.freshness.local_session_allowed);
    assert_eq!(state.highest_observed_ms, NOW + 5);
    assert!(!evaluate_cache_freshness(&mut state, &map, NOW + 5).remote_auth_allowed);
    assert!(evaluate_cache_freshness(&mut state, &next, NOW + 5).remote_auth_allowed);
}

#[test]
fn pack_provenance_and_unknown_capabilities_fail_closed() {
    use PackKind::*;
    use PackOrigin::*;
    let classify = |origin, kind, held_capabilities: &[&str]| {
        classify_action(Action::PackDeployment {
            origin,
            kind,
            held_capabilities,
            artifact_digest: &[7; 32],
        })
    };
    assert_eq!(
        classify(FirstParty, TypeScriptActor, &[]),
        PermissionLevel::Normal
    );
    assert_eq!(
        classify(ThirdParty, TypeScriptActor, &[]),
        PermissionLevel::CardeaApproved
    );
    assert_eq!(
        classify(FirstParty, Other, &["read"]),
        PermissionLevel::CardeaApproved
    );
    assert_eq!(
        classify(FirstParty, TypeScriptActor, &["read", "unknown"]),
        PermissionLevel::CardeaApproved
    );
}

#[test]
fn retained_pack_privileges_require_approval_even_with_empty_diff() {
    use PermissionLevel::*;
    for capability in ["secret", "custody", "deploy", "netmap", "host-admin"] {
        let unchanged = ["read", capability];
        let action = Action::PackDeployment {
            origin: PackOrigin::FirstParty,
            kind: PackKind::TypeScriptActor,
            artifact_digest: &[1; 32],
            held_capabilities: &unchanged,
        };
        assert_eq!(classify_action(action), CardeaApproved);
        let replacement = Action::PackDeployment {
            origin: PackOrigin::FirstParty,
            kind: PackKind::TypeScriptActor,
            artifact_digest: &[2; 32],
            held_capabilities: &unchanged,
        };
        assert_ne!(action, replacement);
        assert_eq!(classify_action(replacement), CardeaApproved);
    }
    assert_eq!(
        classify_action(Action::PackDeployment {
            origin: PackOrigin::FirstParty,
            kind: PackKind::TypeScriptActor,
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
