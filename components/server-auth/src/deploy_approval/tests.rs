use super::*;
use DeployApprovalError as Error;
use DeployAuthorizationOutcome as Outcome;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const NOW: i64 = 1_800_000_000_000;
const KEY: [u8; 32] = [7; 32];

fn profile() -> ReceiptProfile {
    ReceiptProfile {
        application_id: B64.encode([1; 16]),
        audience: "matrix".into(),
        subject: "operator".into(),
        environment: "test".into(),
        policy_revision: "policy-1".into(),
        principal_generation: 1,
        capability_generation: 2,
        account_epoch: 3,
        kid: "receipt-key".into(),
        public_key: SigningKey::from_bytes(&KEY).verifying_key().to_bytes(),
    }
}

fn gate() -> DeployApprovalGate {
    DeployApprovalGate::new(profile()).unwrap()
}

fn pack(origin: PackOrigin, capabilities: &[&str]) -> PackManifest {
    PackManifest::Pack {
        kind: PackKind::TypeScriptActor,
        origin,
        capabilities: capabilities.iter().map(|s| String::from(*s)).collect(),
    }
}

fn request(manifest: PackManifest) -> DeployAuthorizationRequest {
    DeployAuthorizationRequest {
        target_host_id: "host-1".into(),
        component_id: "component-1".into(),
        pack_manifest: manifest,
        release_id: "release-1".into(),
        artifact_digest: "a0".repeat(32),
        expected_current_digest: None,
        approval_proof: None,
    }
}

fn privileged() -> DeployAuthorizationRequest {
    request(pack(PackOrigin::FirstParty, &["secret", "read"]))
}

fn sign(
    request: &mut DeployAuthorizationRequest,
    id: u8,
    change: impl FnOnce(&mut Value, &mut Value),
) {
    let profile = profile();
    let intent_id = B64.encode([id; 16]);
    let request_id = B64.encode([id; 32]);
    let action = profile.action(request, &intent_id).unwrap();
    let mut header = json!({"typ":"cardea-receipt+jwt","alg":"EdDSA","kid":profile.kid});
    let mut claims = json!({
        "version":4, "iss":crate::oidc::cardea_v4::ISSUER, "sub":"operator", "aud":"matrix",
        "principal_id":profile.application_id, "principal_generation":1,
        "capability_generation":2, "account_epoch":3, "request_id":request_id,
        "kind":"action.execute", "action_digest":B64.encode(Sha256::digest(action.as_bytes())),
        "ui_digest":B64.encode(Sha256::digest(b"null")), "presentation_mode":"none",
        "decision":"approve", "uv_at":NOW / 1000 - 1, "jti":B64.encode([id + 1;16]),
        "iat":NOW / 1000, "exp":NOW / 1000 + 60
    });
    change(&mut header, &mut claims);
    let input = format!(
        "{}.{}",
        B64.encode(header.to_string()),
        B64.encode(claims.to_string())
    );
    let signature = SigningKey::from_bytes(&KEY).sign(input.as_bytes());
    request.approval_proof = Some(CardeaApprovalProof {
        intent_id,
        request_id,
        revision: 5,
        receipt: format!("{input}.{}", B64.encode(signature.to_bytes())),
    });
}

fn signed() -> DeployAuthorizationRequest {
    let mut req = privileged();
    sign(&mut req, 4, |_, _| {});
    req
}

fn consume(c: &Consumption) -> cardea_authorization::Result<ConsumptionConfirmation> {
    Ok(ConsumptionConfirmation {
        intent_id: c.intent_id.clone(),
        revision: c.expected_revision + 2,
        consume_until: c.expires_at,
        confirmed_at_ms: NOW,
    })
}

fn offline(_: &Consumption) -> cardea_authorization::Result<ConsumptionConfirmation> {
    panic!("unexpected consumption")
}

fn commit(pending: PendingDeployment<'_>) -> Result<Outcome, Error> {
    pending.commit(|_| Ok::<_, ()>(()))
}

fn check(
    gate: &mut DeployApprovalGate,
    req: &DeployAuthorizationRequest,
) -> Result<Outcome, Error> {
    gate.authorize(req, NOW, offline).and_then(commit)
}

#[test]
fn only_unprivileged_first_party_actor_is_normal() {
    let mut gate = gate();
    for manifest in [
        PackManifest::CoreBinary,
        PackManifest::HostConfig,
        pack(PackOrigin::ThirdParty, &[]),
        PackManifest::Pack {
            origin: PackOrigin::FirstParty,
            kind: PackKind::Other,
            capabilities: BTreeSet::new(),
        },
    ] {
        assert_eq!(
            check(&mut gate, &request(manifest)),
            Err(Error::MissingApproval)
        );
    }
    for capability in [
        "secret",
        "custody",
        "deploy",
        "netmap",
        "host-admin",
        "unknown",
    ] {
        let req = request(pack(PackOrigin::FirstParty, &["read", capability]));
        assert_eq!(check(&mut gate, &req), Err(Error::MissingApproval));
    }
    let mut req = request(pack(PackOrigin::FirstParty, &["read"]));
    assert_eq!(check(&mut gate, &req), Ok(Outcome::Normal));
    assert_eq!(check(&mut gate, &req), Err(Error::TargetMismatch));
    req.expected_current_digest = Some(req.artifact_digest.clone());
    assert_eq!(check(&mut gate, &req), Ok(Outcome::RollbackToLastAccepted));
}

#[test]
fn malformed_requests_fail_before_policy_or_consumption() {
    let mut gate = gate();
    let mut req = request(pack(PackOrigin::FirstParty, &[]));
    for digest in [
        "a".repeat(63),
        "A".repeat(64),
        "g".repeat(64),
        "é".repeat(32),
    ] {
        req.artifact_digest = digest;
        assert_eq!(check(&mut gate, &req), Err(Error::InvalidRequest));
    }
    let mut req = signed();
    for host in ["", "a b", "host\n", "a\u{2002}b"] {
        req.target_host_id = host.into();
        assert_eq!(check(&mut gate, &req), Err(Error::InvalidRequest));
    }
    req.target_host_id = "host-1".into();
    req.release_id.clear();
    assert_eq!(check(&mut gate, &req), Err(Error::InvalidRequest));
}

#[test]
fn signed_deploy_then_replay_and_scoped_rollback() {
    let mut gate = gate();
    let mut req = signed();
    let pending = gate
        .authorize(&req, NOW, |c| {
            assert_eq!(c.receipt_id, B64.encode([5; 16]));
            assert_eq!(c.request_id, B64.encode([4; 32]));
            consume(c)
        })
        .unwrap();
    assert_eq!(commit(pending), Ok(Outcome::CardeaApproved));
    assert_eq!(check(&mut gate, &req), Err(Error::ReceiptReplayed));
    req.approval_proof = None;
    req.target_host_id = "host-2".into();
    assert_eq!(check(&mut gate, &req), Err(Error::MissingApproval));
    req.target_host_id = "host-1".into();
    req.component_id = "component-2".into();
    assert_eq!(check(&mut gate, &req), Err(Error::MissingApproval));
    req.component_id = "component-1".into();
    req.expected_current_digest = Some(req.artifact_digest.clone());
    for manifest in [
        pack(PackOrigin::ThirdParty, &["read"]),
        pack(PackOrigin::FirstParty, &["secret", "deploy"]),
        PackManifest::CoreBinary,
    ] {
        req.pack_manifest = manifest;
        assert_eq!(check(&mut gate, &req), Err(Error::MissingApproval));
    }
    req.pack_manifest = pack(PackOrigin::FirstParty, &["secret"]);
    assert_eq!(check(&mut gate, &req), Ok(Outcome::RollbackToLastAccepted));
    req.pack_manifest = privileged().pack_manifest;
    assert_eq!(check(&mut gate, &req), Err(Error::MissingApproval));
}

#[test]
fn failed_trial_preserves_only_last_accepted_digest() {
    let mut gate = gate();
    let mut req = signed();
    gate.authorize(&req, NOW, consume).and_then(commit).unwrap();
    req.expected_current_digest = Some(req.artifact_digest.clone());
    req.artifact_digest = "b".repeat(64);
    req.approval_proof = None;
    assert_eq!(check(&mut gate, &req), Err(Error::MissingApproval));
    sign(&mut req, 6, |_, _| {});
    let trial = gate.authorize(&req, NOW, consume).unwrap();
    assert_eq!(trial.outcome(), Outcome::CardeaApproved);
    drop(trial);
    assert_eq!(check(&mut gate, &req), Err(Error::ReceiptReplayed));
    req.approval_proof = None;
    assert_eq!(check(&mut gate, &req), Err(Error::MissingApproval));
    let mut previous = privileged();
    previous.expected_current_digest = Some(previous.artifact_digest.clone());
    assert_eq!(
        check(&mut gate, &previous),
        Ok(Outcome::RollbackToLastAccepted)
    );
    sign(&mut req, 8, |_, _| {});
    gate.authorize(&req, NOW, consume).and_then(commit).unwrap();
    previous.expected_current_digest = Some(req.artifact_digest);
    assert_eq!(check(&mut gate, &previous), Err(Error::MissingApproval));
}

#[test]
fn uncertain_persistence_fences_receipt_without_accepting_release() {
    let mut gate = gate();
    let req = signed();
    assert_eq!(
        gate.authorize(&req, NOW, |_| Err(cardea_authorization::Error::Unavailable))
            .err(),
        Some(Error::PersistenceFailed)
    );
    assert_eq!(check(&mut gate, &req), Err(Error::ReceiptReplayed));
    assert_eq!(check(&mut gate, &privileged()), Err(Error::MissingApproval));
    let mut reopened = DeployApprovalGate::new(profile()).unwrap();
    assert_eq!(
        reopened
            .authorize(&req, NOW, |_| Err(cardea_authorization::Error::Conflict))
            .err(),
        Some(Error::ReceiptReplayed)
    );
}

#[test]
fn consumption_must_confirm_exact_intent_revision_and_deadline() {
    for field in 0..4 {
        let mut gate = gate();
        let req = signed();
        let error = gate
            .authorize(&req, NOW, |c| {
                let mut result = consume(c)?;
                match field {
                    0 => result.intent_id.clear(),
                    1 => result.revision -= 1,
                    2 => result.consume_until += 1,
                    _ => result.confirmed_at_ms += 60_000,
                }
                Ok(result)
            })
            .err();
        assert_eq!(
            error,
            Some(if field == 3 {
                Error::ReceiptExpired
            } else {
                Error::ReceiptVerificationFailed
            })
        );
        assert_eq!(check(&mut gate, &req), Err(Error::ReceiptReplayed));
    }
}

#[test]
fn every_deploy_fact_is_bound() {
    let mut gate = gate();
    for field in 0..9 {
        let mut req = signed();
        match field {
            0 => req.artifact_digest = "f".repeat(64),
            1 => req.target_host_id.push('2'),
            2 => req.component_id.push('2'),
            3 => req.release_id.push('2'),
            4 => req.pack_manifest = pack(PackOrigin::FirstParty, &["secret"]),
            5 => req.pack_manifest = pack(PackOrigin::ThirdParty, &["read", "secret"]),
            6 => req.pack_manifest = PackManifest::HostConfig,
            7 => req.approval_proof.as_mut().unwrap().intent_id = B64.encode([9; 16]),
            _ => {
                // Sign against an existing target, then substitute an initial
                // deployment that matches the gate's empty local state.
                req.expected_current_digest = Some("c".repeat(64));
                sign(&mut req, 4, |_, _| {});
                req.expected_current_digest = None;
            }
        }
        assert_eq!(check(&mut gate, &req), Err(Error::TargetMismatch));
    }
}

#[test]
fn signed_but_wrong_profile_or_claims_are_rejected() {
    let mut gate = gate();
    for (name, value) in [
        ("version", json!(5)),
        ("kind", json!("login")),
        ("decision", json!("deny")),
        ("principal_id", json!(B64.encode([3; 16]))),
        ("aud", json!("another")),
        ("iss", json!("elsewhere")),
        ("sub", json!("other")),
        ("account_epoch", json!(4)),
        ("principal_generation", json!(2)),
        ("capability_generation", json!(3)),
        ("ui_digest", json!("wrong")),
        ("presentation_mode", json!("other")),
        ("request_id", json!(B64.encode([0; 32]))),
        ("jti", json!("")),
        ("uv_at", json!(NOW / 1000 - 61)),
        ("exp", json!(NOW / 1000 + 61)),
        ("extra", json!(1)),
    ] {
        let mut req = privileged();
        sign(&mut req, 4, |_, claims| claims[name] = value);
        assert_eq!(
            check(&mut gate, &req),
            Err(Error::ReceiptVerificationFailed),
            "{name}"
        );
    }
    for (name, value) in [
        ("alg", "none"),
        ("typ", "id+jwt"),
        ("kid", "other"),
        ("jku", "remote"),
    ] {
        let mut req = privileged();
        sign(&mut req, 4, |header, _| header[name] = json!(value));
        assert_eq!(
            check(&mut gate, &req),
            Err(Error::ReceiptVerificationFailed)
        );
    }
}

#[test]
fn reject_wrong_key_tampering_and_outside_validity() {
    let mut wrong = profile();
    wrong.public_key = SigningKey::from_bytes(&[42; 32]).verifying_key().to_bytes();
    let mut req = signed();
    assert_eq!(
        check(&mut DeployApprovalGate::new(wrong).unwrap(), &req),
        Err(Error::ReceiptVerificationFailed)
    );
    let mut gate = gate();
    assert_eq!(
        gate.authorize(&req, NOW - 6_000, offline).err(),
        Some(Error::ReceiptNotYetValid)
    );
    assert_eq!(
        gate.authorize(&req, NOW + 60_000, offline).err(),
        Some(Error::ReceiptExpired)
    );
    let token = &mut req.approval_proof.as_mut().unwrap().receipt;
    let end = token.rfind('.').unwrap() + 1;
    token.truncate(end);
    token.push_str(&B64.encode([0; 64]));
    assert_eq!(
        check(&mut gate, &req),
        Err(Error::ReceiptVerificationFailed)
    );
}

#[test]
fn approved_components_can_recover_offline_without_cross_component_authority() {
    let mut gate = gate();
    for (id, manifest) in [
        (10, PackManifest::HostConfig),
        (11, PackManifest::CoreBinary),
        (12, pack(PackOrigin::ThirdParty, &["read"])),
    ] {
        let mut req = request(manifest);
        req.component_id = format!("component-{id}");
        assert_eq!(check(&mut gate, &req), Err(Error::MissingApproval));
        sign(&mut req, id, |_, _| {});
        let pending = gate
            .authorize(&req, NOW + 59_999, |c| {
                Ok(ConsumptionConfirmation {
                    confirmed_at_ms: NOW + 59_999,
                    ..consume(c)?
                })
            })
            .unwrap();
        assert_eq!(commit(pending), Ok(Outcome::CardeaApproved));
        req.approval_proof = None;
        req.expected_current_digest = Some(req.artifact_digest.clone());
        assert_eq!(check(&mut gate, &req), Ok(Outcome::RollbackToLastAccepted));
    }
}

#[test]
fn restart_recovers_durable_release_and_failed_commit_keeps_it() {
    let mut store = None;
    let mut initial = gate();
    let mut a = signed();
    let trial = initial.authorize(&a, NOW, consume).unwrap();
    trial
        .commit(|record| {
            store = Some(record.clone());
            Ok::<_, ()>(())
        })
        .unwrap();
    drop(initial);

    let mut restored = DeployApprovalGate::with_accepted(profile(), store.clone()).unwrap();
    a.approval_proof = None;
    a.expected_current_digest = Some(a.artifact_digest.clone());
    let trial = restored
        .authorize(&a, NOW, |_| Err(cardea_authorization::Error::Unavailable))
        .unwrap();
    assert_eq!(trial.outcome(), Outcome::RollbackToLastAccepted);
    drop(trial);

    let mut b = privileged();
    b.artifact_digest = "b".repeat(64);
    b.expected_current_digest = Some(a.artifact_digest.clone());
    sign(&mut b, 6, |_, _| {});
    let trial = restored.authorize(&b, NOW, consume).unwrap();
    assert_eq!(
        trial.commit(|record| {
            assert_eq!(record.artifact_digest, b.artifact_digest);
            Err("write failed")
        }),
        Err(Error::PersistenceFailed)
    );
    assert_eq!(check(&mut restored, &b), Err(Error::ReceiptReplayed));
    b.approval_proof = None;
    assert_eq!(check(&mut restored, &b), Err(Error::MissingApproval));
    assert_eq!(
        check(&mut restored, &a),
        Ok(Outcome::RollbackToLastAccepted)
    );
    assert_eq!(store.unwrap().artifact_digest, a.artifact_digest);
}

#[test]
fn adoption_validates_the_entire_snapshot() {
    let mut req = request(PackManifest::CoreBinary);
    let record = AcceptedReleaseRecord {
        target_host_id: req.target_host_id.clone(),
        component_id: req.component_id.clone(),
        artifact_digest: req.artifact_digest.clone(),
        manifest: req.pack_manifest.clone(),
    };
    let mut adopted = DeployApprovalGate::with_accepted(profile(), [record.clone()]).unwrap();
    for digest in ["f".repeat(63), "A".repeat(64), "x".repeat(64)] {
        req.expected_current_digest = Some(digest);
        assert_eq!(check(&mut adopted, &req), Err(Error::InvalidRequest));
    }
    req.expected_current_digest = Some(req.artifact_digest.clone());
    assert_eq!(
        check(&mut adopted, &req),
        Ok(Outcome::RollbackToLastAccepted)
    );
    for field in 0..5 {
        let mut other = record.clone();
        other.component_id = "other".into();
        match field {
            0 => other.target_host_id.push(' '),
            1 => other.component_id.clear(),
            2 => other.artifact_digest = "A".repeat(64),
            3 => other.manifest = pack(PackOrigin::FirstParty, &["bad capability"]),
            _ => other.component_id.clone_from(&record.component_id),
        }
        assert_eq!(
            DeployApprovalGate::with_accepted(profile(), [record.clone(), other]).err(),
            Some(Error::InvalidRequest)
        );
    }
}

#[test]
fn competing_approvals_require_the_reviewed_predecessor_before_consumption() {
    let mut gate = gate();
    let a = signed();
    gate.authorize(&a, NOW, consume).and_then(commit).unwrap();
    let candidate = |byte: &str, id| {
        let mut req = privileged();
        req.artifact_digest = byte.repeat(64);
        req.expected_current_digest = Some(a.artifact_digest.clone());
        sign(&mut req, id, |_, _| {});
        req
    };
    let mut b = candidate("b", 6);
    let mut c = candidate("c", 8);
    gate.authorize(&c, NOW, consume).and_then(commit).unwrap();

    assert_eq!(check(&mut gate, &b), Err(Error::TargetMismatch));
    assert!(!gate.consumed.contains(&B64.encode([7; 16])));
    // Rewriting the request to pass the local comparison breaks the signature binding.
    b.expected_current_digest = Some(c.artifact_digest.clone());
    assert_eq!(check(&mut gate, &b), Err(Error::TargetMismatch));
    c.approval_proof = None;
    assert_eq!(check(&mut gate, &c), Err(Error::TargetMismatch));
    c.expected_current_digest = Some(c.artifact_digest.clone());
    assert_eq!(check(&mut gate, &c), Ok(Outcome::RollbackToLastAccepted));
}

#[test]
fn receipt_skew_allows_five_seconds_only_and_expiry_is_strict() {
    let mut gate = gate();
    let req = signed();
    assert_eq!(
        gate.authorize(&req, -1, offline).err(),
        Some(Error::InvalidRequest)
    );
    assert_eq!(
        gate.authorize(&req, NOW - 6_000, offline).err(),
        Some(Error::ReceiptNotYetValid)
    );
    assert_eq!(
        gate.authorize(&req, NOW + 60_000, offline).err(),
        Some(Error::ReceiptExpired)
    );
    let trial = gate
        .authorize(&req, NOW - 5_000, |c| {
            Ok(ConsumptionConfirmation {
                confirmed_at_ms: NOW - 5_000,
                ..consume(c)?
            })
        })
        .unwrap();
    assert_eq!(trial.outcome(), Outcome::CardeaApproved);
}

#[test]
fn reject_weak_and_undecodable_receipt_keys_at_construction() {
    let mut identity = [0; 32];
    identity[0] = 1;
    let mut invalid = [0; 32];
    invalid[0] = 2;
    assert!(
        ed25519_dalek::VerifyingKey::from_bytes(&identity)
            .unwrap()
            .is_weak()
    );
    assert!(ed25519_dalek::VerifyingKey::from_bytes(&invalid).is_err());
    for key in [identity, invalid, [0; 32]] {
        let mut registration = profile();
        registration.public_key = key;
        assert_eq!(
            DeployApprovalGate::new(registration).err(),
            Some(Error::InvalidRequest)
        );
    }
}
