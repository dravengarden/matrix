use super::*;
use Condition::Verified as Pass;
use ring::signature::{Ed25519KeyPair, KeyPair};

fn signer() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[42; 32]).unwrap()
}
struct Signed(Vec<u8>, Vec<u8>);
impl Signed {
    fn new(e: &Evidence) -> Self {
        let bytes = serde_json::to_vec(e).unwrap();
        let signature = signer().sign(&e.boundary.signed_message(&bytes));
        Self(bytes, signature.as_ref().to_vec())
    }
    fn raw(&self) -> SignedEvidence<'_> {
        SignedEvidence {
            bytes: &self.0,
            signature: &self.1,
        }
    }
}
pub(crate) fn fixture(
    provider: Provider,
    kind: HostKind,
    boundary: Boundary,
) -> (Verifier, Evidence) {
    use Provider::*;
    let (runtime, schema, realm) = match provider {
        ClaudeCode => (
            Runtime::Claude,
            CredentialSchema::ClaudeCodeAuth,
            Realm::Anthropic,
        ),
        MatrixPiAnthropic => (
            Runtime::Pi,
            CredentialSchema::AnthropicApiKeyV1,
            Realm::Anthropic,
        ),
        Antigravity => (
            Runtime::Antigravity,
            CredentialSchema::AntigravityAuth,
            Realm::Google,
        ),
        PiGoogleAiUltra => (
            Runtime::Pi,
            CredentialSchema::PiGoogleAiUltra,
            Realm::Google,
        ),
        ClaudeDeepseek => (Runtime::Claude, CredentialSchema::Deepseek, Realm::Deepseek),
        Ordinary => (
            Runtime::Native,
            CredentialSchema::ShareableKey,
            Realm::Ordinary,
        ),
    };
    let audience = if realm == Realm::Anthropic {
        "api.anthropic.com"
    } else {
        "vendor.test"
    };
    let supply = Supply {
        provider,
        runtime,
        schema,
        version: 1,
        credential_realm: realm,
        contacts: BTreeSet::from([realm]),
        generation: "g1".into(),
        executable: "binary".into(),
        audience: audience.into(),
        destinations: BTreeMap::from([(audience.into(), realm)]),
    };
    let identity = Identity {
        owner: "alice".into(),
        account: "account".into(),
        credential: "credential".into(),
        home: format!("/alice/{schema:?}"),
        schema,
        generation: "c1".into(),
    };
    let enrollment = format!("{kind:?}");
    let roots = Roots {
        boundary,
        key: signer().public_key().as_ref().try_into().unwrap(),
        ovh: "Ovh".into(),
        ipv4: Ipv4Addr::new(192, 0, 2, 3),
        enrollment: enrollment.clone(),
        kind,
        digest: "digest".into(),
        challenge: "nonce".into(),
        route: "route".into(),
        policy: 1,
        boot: "boot".into(),
        enrollments: vec![
            ("Ovh".into(), HostKind::Ovh),
            ("Hawk".into(), HostKind::Hawk),
            ("Falcon".into(), HostKind::Falcon),
        ],
        other_homes: BTreeSet::new(),
        antigravity_runtime: true,
        google: BTreeSet::from([provider]),
        registered: supply.clone(),
        account: identity.clone(),
    };
    let scope = EffectScope {
        operation: Operation::Launch,
        operation_id: "op".into(),
        effect_id: "effect".into(),
        role: Role::Runtime,
        destination: audience.into(),
        enrollment,
        generation: "g1".into(),
        epoch: 1,
        boot: "boot".into(),
        instance: "instance".into(),
        identity: identity.clone(),
        principal: "alice".into(),
        initiation: Initiation::Interactive,
        revision: 1,
    };
    let evidence = Evidence {
        boundary,
        scope,
        supply,
        custody: identity,
        audience: audience.into(),
        transit: BTreeSet::new(),
        floor_digest: "digest".into(),
        challenge: "nonce".into(),
        route: "route".into(),
        policy: 1,
        observed: 0,
        expires: 120,
        sequence: 1,
        machine_native: true,
        overrides_cleared: true,
        isolated: true,
        mediation: true,
        no_anthropic_material: true,
        anthropic_blocked: true,
        family_filter: Pass,
        firewall: Pass,
        membership: Pass,
        negative_probe: Pass,
        descendants: Pass,
        address: Some(roots.ipv4),
        single_user_opt_in: true,
        direct_native: true,
        colocated: true,
        read_only: false,
        authority: Pass,
        approved_revision: None,
        grant: None,
    };
    (
        Verifier {
            roots,
            sequence: 0,
            issued: BTreeSet::new(),
            issuer: Default::default(),
        },
        evidence,
    )
}
pub(crate) fn verified(v: &Verifier, e: &Evidence) -> Result<Verified, Denial> {
    v.verify(Signed::new(e).raw(), 0)
}

#[test]
fn official_requires_unique_local_ovh_and_both_controls() {
    for p in [Provider::ClaudeCode, Provider::MatrixPiAnthropic] {
        for k in [HostKind::Hawk, HostKind::Falcon, HostKind::Ovh] {
            let (v, mut e) = fixture(p, k, Boundary::Machine);
            if k != HostKind::Ovh {
                assert_eq!(verified(&v, &e).unwrap_err(), Denial::Host);
                continue;
            }
            let proof = verified(&v, &e).unwrap();
            assert_eq!(proof.floor().host(), &HostRequirement::Exact("Ovh".into()));
            assert_eq!(proof.floor().guarantees().len(), 2);
            e.family_filter = Condition::Unknown;
            assert_eq!(verified(&v, &e).unwrap_err(), Denial::Confinement);
            e.family_filter = Pass;
            e.address = None;
            assert_eq!(verified(&v, &e).unwrap_err(), Denial::Confinement);
        }
    }
}
#[test]
fn pi_subscription_family_denied_even_on_ovh() {
    for schema in [
        CredentialSchema::ClaudeCodeAuth,
        CredentialSchema::AnthropicOAuth,
    ] {
        let (mut v, mut e) = fixture(
            Provider::MatrixPiAnthropic,
            HostKind::Ovh,
            Boundary::Controller,
        );
        e.supply.schema = schema;
        e.supply.version = u32::MAX;
        v.roots.registered = e.supply.clone();
        assert_eq!(
            compile(&v.roots, &e).unwrap().host,
            HostRequirement::Forbidden
        );
        assert_eq!(verified(&v, &e).unwrap_err(), Denial::Forbidden);
    }
}
#[test]
fn option_2a_is_interactive_only_and_not_a_browser_or_child_capability() {
    for p in [Provider::Antigravity, Provider::PiGoogleAiUltra] {
        for k in [HostKind::Hawk, HostKind::Falcon, HostKind::Ovh] {
            let (mut v, mut e) = fixture(p, k, Boundary::Machine);
            e.family_filter = Condition::Failed;
            if k == HostKind::Ovh {
                assert!(verified(&v, &e).is_err());
                continue;
            }
            let proof = verified(&v, &e).unwrap();
            assert!(proof.floor.local_root_residual);
            assert_eq!(
                proof.floor.guarantees,
                BTreeSet::from([NetworkGuarantee::NoPublicIpv6])
            );
            for edit in [
                |e: &mut Evidence| e.read_only = true,
                |e: &mut Evidence| e.scope.initiation = Initiation::Managed,
                |e: &mut Evidence| e.scope.initiation = Initiation::Fork,
                |e: &mut Evidence| e.scope.initiation = Initiation::Automation,
                |e: &mut Evidence| e.negative_probe = Condition::Unknown,
                |e: &mut Evidence| e.membership = Condition::Failed,
                |e: &mut Evidence| e.firewall = Condition::Failed,
                |e: &mut Evidence| e.single_user_opt_in = false,
                |e: &mut Evidence| {
                    e.scope.role = Role::Browser;
                    e.scope.operation = Operation::Browse
                },
                |e: &mut Evidence| e.custody.home = "/other".into(),
            ] {
                let mut changed = e.clone();
                edit(&mut changed);
                assert!(verified(&v, &changed).is_err())
            }
            v.roots.google.clear();
            assert_eq!(verified(&v, &e).unwrap_err(), Denial::Host);
        }
    }
}
#[test]
fn principal_grants_and_automation_revisions() {
    for p in [
        Provider::ClaudeCode,
        Provider::MatrixPiAnthropic,
        Provider::Antigravity,
        Provider::PiGoogleAiUltra,
        Provider::Ordinary,
    ] {
        let (v, mut e) = fixture(p, HostKind::Ovh, Boundary::Controller);
        e.scope.initiation = Initiation::Automation;
        assert_eq!(verified(&v, &e).unwrap_err(), Denial::Principal);
        e.approved_revision = Some(1);
        assert!(verified(&v, &e).is_ok());
        e.scope.principal = "other".into();
        for initiation in [
            Initiation::Interactive,
            Initiation::Delegated,
            Initiation::Automation,
        ] {
            e.scope.initiation = initiation;
            e.grant = None;
            assert_eq!(verified(&v, &e).unwrap_err(), Denial::Principal);
            e.grant = Some("other".into());
            assert_eq!(verified(&v, &e).is_ok(), p == Provider::Ordinary);
        }
    }
}
#[test]
fn evidence_is_signed_fresh_closed_and_bound_to_the_local_registration() {
    let (v, e) = fixture(Provider::ClaudeCode, HostKind::Ovh, Boundary::Machine);
    let mut raw = Signed::new(&e);
    assert!(v.verify(raw.raw(), 89).is_ok());
    assert_eq!(v.verify(raw.raw(), 90).unwrap_err(), Denial::Expired);
    raw.1[0] ^= 1;
    assert_eq!(
        v.verify(raw.raw(), 0).unwrap_err(),
        Denial::InvalidSignature
    );
    for edit in [
        |e: &mut Evidence| e.scope.identity.owner.clear(),
        |e: &mut Evidence| e.custody.account.clear(),
        |e: &mut Evidence| e.supply.executable.clear(),
        |e: &mut Evidence| e.audience.clear(),
        |e: &mut Evidence| e.floor_digest.clear(),
        |e: &mut Evidence| e.scope.boot.clear(),
        |e: &mut Evidence| e.sequence = 0,
        |e: &mut Evidence| e.challenge.clear(),
        |e: &mut Evidence| e.scope.destination.clear(),
        |e: &mut Evidence| {
            e.transit.insert("unregistered".into());
        },
        |e: &mut Evidence| e.machine_native = false,
        |e: &mut Evidence| e.overrides_cleared = false,
        |e: &mut Evidence| e.descendants = Condition::Failed,
        |e: &mut Evidence| e.isolated = false,
        |e: &mut Evidence| e.mediation = false,
    ] {
        let mut changed = e.clone();
        edit(&mut changed);
        assert!(verified(&v, &changed).is_err())
    }
    let (v, mut e) = fixture(Provider::ClaudeDeepseek, HostKind::Hawk, Boundary::Machine);
    e.anthropic_blocked = false;
    assert!(verified(&v, &e).is_err());
}
#[test]
fn dry_sinks_recheck_epoch_revocation_and_duplicate_issuance() {
    for case in 0..5 {
        let (mut v, mut e) = fixture(Provider::ClaudeCode, HostKind::Ovh, Boundary::Machine);
        let permit = v.permit_launch(Signed::new(&e).raw(), 0).unwrap();
        e.sequence += 1;
        assert!(matches!(
            v.permit_launch(Signed::new(&e).raw(), 1),
            Err(Denial::Replay)
        ));
        e.observed = 1;
        match case {
            1 => e.scope.epoch += 1,
            2 => e.authority = Condition::Failed,
            3 => e.scope.instance.clear(),
            _ => {}
        }
        let result = v.launch(
            permit,
            Signed::new(&e).raw(),
            if case == 4 { 90 } else { 1 },
        );
        assert_eq!(result.is_ok(), case == 0);
    }
}

#[test]
fn offline_duplicates_and_overlapping_custody_do_not_authorize() {
    let (mut v, e) = fixture(Provider::PiGoogleAiUltra, HostKind::Hawk, Boundary::Machine);
    v.roots.enrollments.push(("Ovh".into(), HostKind::Ovh));
    assert_eq!(verified(&v, &e).unwrap_err(), Denial::Host);
    v.roots.enrollments.pop();
    v.roots.antigravity_runtime = false;
    assert_eq!(verified(&v, &e).unwrap_err(), Denial::Host);
    v.roots.antigravity_runtime = true;
    v.roots.other_homes.insert(e.custody.home.clone());
    assert_eq!(verified(&v, &e).unwrap_err(), Denial::Custody);
}
#[test]
fn no_permit_transfer_between_local_verifiers() {
    let (mut first, mut e) = fixture(Provider::ClaudeCode, HostKind::Ovh, Boundary::Machine);
    let (mut second, _) = fixture(Provider::ClaudeCode, HostKind::Ovh, Boundary::Machine);
    let p = first.permit_launch(Signed::new(&e).raw(), 0).unwrap();
    let _local = second.permit_launch(Signed::new(&e).raw(), 0).unwrap();
    e.sequence += 1;
    assert_eq!(
        second.launch(p, Signed::new(&e).raw(), 1),
        Err(Denial::Scope)
    );
}

#[test]
fn permit_rechecks_issued_confinement_and_transit() {
    let (mut v, mut e) = fixture(Provider::Antigravity, HostKind::Hawk, Boundary::Machine);
    e.single_user_opt_in = false;
    let permit = v.permit_launch(Signed::new(&e).raw(), 0).unwrap();
    e.sequence += 1;
    e.single_user_opt_in = true;
    assert!(verified(&v, &e).unwrap().floor().local_root_residual());
    assert_eq!(
        v.launch(permit, Signed::new(&e).raw(), 1),
        Err(Denial::Confinement)
    );

    for expand in [true, false] {
        let (mut v, mut e) = fixture(Provider::ClaudeCode, HostKind::Ovh, Boundary::Machine);
        e.supply
            .destinations
            .insert("relay.test".into(), Realm::Anthropic);
        v.roots.registered = e.supply.clone();
        if !expand {
            e.transit.insert("relay.test".into());
        }
        let permit = v.permit_launch(Signed::new(&e).raw(), 0).unwrap();
        e.sequence += 1;
        if expand {
            e.transit.insert("relay.test".into());
        } else {
            e.transit.clear();
        }
        let result = v.launch(permit, Signed::new(&e).raw(), 1);
        assert_eq!(
            result,
            if expand {
                Err(Denial::Destination)
            } else {
                Ok(())
            }
        );
    }
}

#[test]
fn every_issued_floor_predicate_survives_reverification() {
    let (v, e) = fixture(Provider::ClaudeCode, HostKind::Ovh, Boundary::Machine);
    let issued = compile(&v.roots, &e).unwrap();
    for weaken in [
        |f: &mut SafetyFloor| f.host = HostRequirement::Enrolled,
        |f: &mut SafetyFloor| f.principal = PrincipalRequirement::Shareable,
        |f: &mut SafetyFloor| f.local_root_residual = true,
        |f: &mut SafetyFloor| f.guarantees.clear(),
    ] {
        let mut current = compile(&v.roots, &e).unwrap();
        weaken(&mut current);
        assert!(!current.preserves(&issued));
    }
}

#[test]
fn signed_proofs_cannot_cross_boundaries_even_with_the_same_key() {
    use Boundary::*;
    for (source, target) in [(Controller, Machine), (Machine, Controller)] {
        let (_, e) = fixture(Provider::ClaudeCode, HostKind::Ovh, source);
        let (v, _) = fixture(Provider::ClaudeCode, HostKind::Ovh, target);
        let mut raw = Signed::new(&e);
        assert_eq!(
            v.verify(raw.raw(), 0).unwrap_err(),
            Denial::InvalidSignature
        );
        raw.1 = signer()
            .sign(&target.signed_message(&raw.0))
            .as_ref()
            .to_vec();
        assert_eq!(v.verify(raw.raw(), 0).unwrap_err(), Denial::Scope);
    }
}

#[test]
fn custody_requires_disjoint_normalized_absolute_homes() {
    let (mut v, mut e) = fixture(Provider::PiGoogleAiUltra, HostKind::Hawk, Boundary::Machine);
    for home in [
        "",
        "/",
        "relative",
        "/a/..",
        "/a/./b",
        "//a",
        "/a//b",
        "/a/",
        "/a\0b",
        "/accounts/alice/ultra",
    ] {
        e.scope.identity.home = home.into();
        e.custody = e.scope.identity.clone();
        v.roots.account = e.custody.clone();
        if home != "/accounts/alice/ultra" {
            assert_eq!(verified(&v, &e).unwrap_err(), Denial::Custody);
        }
    }
    for other in [
        "/accounts/alice",
        "/accounts/alice/ultra/browser",
        "/accounts/alice/./ultra",
        "/accounts/alice/ultra/",
        "/accounts/other/../alice/ultra",
        "relative",
    ] {
        v.roots.other_homes = BTreeSet::from([other.into()]);
        assert_eq!(verified(&v, &e).unwrap_err(), Denial::Custody);
    }
    v.roots.other_homes = BTreeSet::from(["/accounts/alice/ultra2".into()]);
    assert!(verified(&v, &e).is_ok());
}

#[test]
fn changed_route_or_policy_invalidates_pending_permit() {
    for route in [true, false] {
        let (mut v, mut e) = fixture(Provider::ClaudeCode, HostKind::Ovh, Boundary::Machine);
        let permit = v.permit_launch(Signed::new(&e).raw(), 0).unwrap();
        e.sequence += 1;
        if route {
            v.roots.route = "new".into()
        } else {
            v.roots.policy += 1
        }
        assert_eq!(verified(&v, &e).unwrap_err(), Denial::Host);
        e.route = v.roots.route.clone();
        e.policy = v.roots.policy;
        assert_eq!(
            v.launch(permit, Signed::new(&e).raw(), 1),
            Err(Denial::Scope)
        );
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let sum = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut out = String::with_capacity(64);
    for b in sum.as_ref() {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

#[cfg(unix)]
fn set_mode(path: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(not(unix))]
fn set_mode(_path: &std::path::Path, _mode: u32) {}

#[cfg(unix)]
pub(crate) fn path_owner_uid(path: &std::path::Path) -> u32 {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(path).unwrap().uid()
}

#[cfg(not(unix))]
pub(crate) fn path_owner_uid(_path: &std::path::Path) -> u32 {
    0
}

fn valid_floor_toml(kind: HostKind, ipv4: Ipv4Addr, enrollment_key_sha256: &str) -> String {
    if kind == HostKind::Ovh {
        format!(
            "version = 1\n\
             enrollment_key_sha256 = \"{enrollment_key_sha256}\"\n\
             deny_vendors = []\n\n\
             [vendor.anthropic]\n\
             ipv4_egress = \"{ipv4}\"\n\
             require_network = \"ipv4_only_v1\"\n\n\
             [vendor.google]\n\
             ipv4_egress = \"{ipv4}\"\n\
             require_network = \"ipv4_only_v1\"\n"
        )
    } else {
        format!(
            "version = 1\n\
             enrollment_key_sha256 = \"{enrollment_key_sha256}\"\n\
             deny_vendors = [\"anthropic\"]\n\n\
             [vendor.google]\n\
             ipv4_egress = \"{ipv4}\"\n\
             require_network = \"ipv4_only_v1\"\n"
        )
    }
}

fn valid_controller_placement_toml(
    kind: HostKind,
    ipv4: Ipv4Addr,
    enrollment_key_sha256: &str,
    machine_floor_digest: &str,
) -> String {
    if kind == HostKind::Ovh {
        format!(
            "version = 1\n\n\
             [machines.\"{enrollment_key_sha256}\"]\n\
             trusted_tags = [\"egress-ovh\", \"ipv4-static\", \"antigravity-runtime\"]\n\
             ipv4_egress = \"{ipv4}\"\n\
             floor_file_digest = \"{machine_floor_digest}\"\n\n\
             [vendor.anthropic]\n\
             require_all = [\"egress-ovh\", \"ipv4-static\"]\n\
             require_network = \"ipv4_only_v1\"\n\
             exactly_one_machine = true\n\n\
             [vendor.google.runtime.antigravity]\n\
             require_all = [\"antigravity-runtime\"]\n\
             require_network = \"ipv4_only_v1\"\n\
             exactly_one_machine = false\n"
        )
    } else {
        let ovh_key = sha256_hex(b"enroll:Ovh");
        let ovh_digest = sha256_hex(b"ovh-machine-floor");
        format!(
            "version = 1\n\n\
             [machines.\"{ovh_key}\"]\n\
             trusted_tags = [\"egress-ovh\", \"ipv4-static\", \"antigravity-runtime\"]\n\
             ipv4_egress = \"198.51.100.10\"\n\
             floor_file_digest = \"{ovh_digest}\"\n\n\
             [machines.\"{enrollment_key_sha256}\"]\n\
             trusted_tags = [\"antigravity-runtime\"]\n\
             ipv4_egress = \"{ipv4}\"\n\
             floor_file_digest = \"{machine_floor_digest}\"\n\n\
             [vendor.anthropic]\n\
             require_all = [\"egress-ovh\", \"ipv4-static\"]\n\
             require_network = \"ipv4_only_v1\"\n\
             exactly_one_machine = true\n\n\
             [vendor.google.runtime.antigravity]\n\
             require_all = [\"antigravity-runtime\"]\n\
             require_network = \"ipv4_only_v1\"\n\
             exactly_one_machine = false\n"
        )
    }
}

pub(crate) fn write_local_root_fixture(
    dir: &std::path::Path,
    provider: Provider,
    kind: HostKind,
    boundary: Boundary,
) -> (LocalRootPaths, Evidence) {
    let (v, mut e) = fixture(provider, kind, boundary);
    let canonical_dir = std::fs::canonicalize(dir).unwrap();
    set_mode(&canonical_dir, 0o700);
    let key_path = canonical_dir.join("verifying.key");
    let manifest_path = canonical_dir.join("local-root.json");

    let key_bytes = signer().public_key().as_ref().to_vec();
    let key_sha256 = sha256_hex(&key_bytes);
    let enrollment_key_sha256 = sha256_hex(format!("enroll:{kind:?}").as_bytes());
    let machine_floor_text = valid_floor_toml(kind, v.roots.ipv4, &enrollment_key_sha256);
    let machine_floor_digest = sha256_hex(machine_floor_text.as_bytes());

    let (floor_path, floor_bytes, placement_file_digest, manifest_floor_digest) = match boundary {
        Boundary::Machine => (
            canonical_dir.join("machine-floor.toml"),
            machine_floor_text.into_bytes(),
            None,
            Some(machine_floor_digest.clone()),
        ),
        Boundary::Controller => {
            let placement_text = valid_controller_placement_toml(
                kind,
                v.roots.ipv4,
                &enrollment_key_sha256,
                &machine_floor_digest,
            );
            let placement_bytes = placement_text.into_bytes();
            let placement_digest = sha256_hex(&placement_bytes);
            assert_ne!(placement_digest, machine_floor_digest);
            (
                canonical_dir.join("placement.toml"),
                placement_bytes,
                Some(placement_digest),
                None,
            )
        }
    };

    std::fs::write(&floor_path, &floor_bytes).unwrap();
    std::fs::write(&key_path, &key_bytes).unwrap();
    set_mode(&floor_path, 0o600);
    set_mode(&key_path, 0o600);

    let r = &v.roots;
    let google = match kind {
        HostKind::Ovh => BTreeSet::from([Provider::Antigravity]),
        _ => r.google.clone(),
    };
    let mut manifest = serde_json::json!({
        "version": 1,
        "boundary": r.boundary,
        "ovh": r.ovh,
        "ipv4": r.ipv4,
        "enrollment": r.enrollment,
        "enrollment_key_sha256": enrollment_key_sha256,
        "kind": r.kind,
        "verifying_key_sha256": key_sha256,
        "challenge": r.challenge,
        "route": r.route,
        "policy": r.policy,
        "boot": r.boot,
        "enrollments": r.enrollments,
        "antigravity_runtime": r.antigravity_runtime,
        "other_homes": r.other_homes,
        "google": google,
        "registered": r.registered,
        "account": r.account,
    });
    if let Some(d) = manifest_floor_digest {
        manifest["floor_digest"] = serde_json::json!(d);
    }
    if let Some(d) = placement_file_digest {
        manifest["placement_file_digest"] = serde_json::json!(d);
    }
    std::fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    set_mode(&manifest_path, 0o600);

    e.floor_digest = machine_floor_digest;
    (
        LocalRootPaths {
            manifest: manifest_path,
            verifying_key: key_path,
            floor_file: floor_path,
        },
        e,
    )
}

#[test]
fn local_root_loader_bootstraps_verifier_and_dry_sink_permits() {
    for (provider, kind, boundary) in [
        (Provider::ClaudeCode, HostKind::Ovh, Boundary::Controller),
        (Provider::ClaudeCode, HostKind::Ovh, Boundary::Machine),
        (Provider::Antigravity, HostKind::Hawk, Boundary::Controller),
        (Provider::Antigravity, HostKind::Hawk, Boundary::Machine),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (paths, mut evidence) = write_local_root_fixture(dir.path(), provider, kind, boundary);
        let uid = path_owner_uid(&paths.manifest);
        let mut verifier = Verifier::from_local_root_for_test(&paths, uid).unwrap();
        let proof = verifier.verify(Signed::new(&evidence).raw(), 10).unwrap();
        assert_eq!(proof.boundary(), boundary);
        assert_eq!(proof.digest(), evidence.floor_digest);
        let permit = verifier
            .permit_launch(Signed::new(&evidence).raw(), 10)
            .unwrap();
        evidence.sequence += 1;
        verifier
            .launch(permit, Signed::new(&evidence).raw(), 11)
            .unwrap();
    }

    // Paired Controller (placement.toml) + Machine (machine-floor.toml) have different file
    // hashes but derive the exact same machine floor digest in Roots.digest.
    let ctrl_dir = tempfile::tempdir().unwrap();
    let mach_dir = tempfile::tempdir().unwrap();
    let (ctrl_paths, ctrl_ev) = write_local_root_fixture(
        ctrl_dir.path(),
        Provider::ClaudeCode,
        HostKind::Ovh,
        Boundary::Controller,
    );
    let (mach_paths, mach_ev) = write_local_root_fixture(
        mach_dir.path(),
        Provider::ClaudeCode,
        HostKind::Ovh,
        Boundary::Machine,
    );
    let ctrl_file_sha = sha256_hex(&std::fs::read(&ctrl_paths.floor_file).unwrap());
    let mach_file_sha = sha256_hex(&std::fs::read(&mach_paths.floor_file).unwrap());
    assert_ne!(ctrl_file_sha, mach_file_sha);
    let uid = path_owner_uid(&ctrl_paths.manifest);
    let ctrl_v = Verifier::from_local_root_for_test(&ctrl_paths, uid).unwrap();
    let mach_v = Verifier::from_local_root_for_test(&mach_paths, uid).unwrap();
    let ctrl_proof = ctrl_v.verify(Signed::new(&ctrl_ev).raw(), 0).unwrap();
    let mach_proof = mach_v.verify(Signed::new(&mach_ev).raw(), 0).unwrap();
    assert_eq!(ctrl_proof.digest(), mach_file_sha);
    assert_eq!(ctrl_proof.digest(), mach_proof.digest());

    let dir = tempfile::tempdir().unwrap();
    let (paths, evidence) = write_local_root_fixture(
        dir.path(),
        Provider::ClaudeCode,
        HostKind::Ovh,
        Boundary::Machine,
    );
    let uid = path_owner_uid(&paths.manifest);
    let hex_key: String = signer()
        .public_key()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    std::fs::write(&paths.verifying_key, format!("{hex_key}\n")).unwrap();
    set_mode(&paths.verifying_key, 0o600);
    let verifier = Verifier::from_local_root_for_test(&paths, uid).unwrap();
    assert!(verifier.verify(Signed::new(&evidence).raw(), 0).is_ok());
}

#[test]
fn local_root_loader_refuses_unsafe_paths_symlinks_owners_and_ancestors() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("sealed");
    std::fs::create_dir(&nested).unwrap();
    set_mode(&nested, 0o700);
    let (paths, _) = write_local_root_fixture(
        &nested,
        Provider::ClaudeCode,
        HostKind::Ovh,
        Boundary::Machine,
    );
    let uid = path_owner_uid(&paths.manifest);
    let canonical_dir = std::fs::canonicalize(&nested).unwrap();

    // Production root-owner requirement rejects user-owned files when expected_uid == 0.
    #[cfg(unix)]
    if uid != 0 {
        assert_eq!(
            Verifier::from_local_root_for_test(&paths, 0).err(),
            Some(LocalRootError::UntrustedOwner)
        );
    }

    assert_eq!(
        Verifier::from_local_root_for_test(
            &LocalRootPaths {
                manifest: std::path::PathBuf::from("relative/local-root.json"),
                ..paths.clone()
            },
            uid,
        )
        .err(),
        Some(LocalRootError::NonCanonicalPath)
    );
    assert_eq!(
        Verifier::from_local_root_for_test(
            &LocalRootPaths {
                manifest: canonical_dir.join("sub/../local-root.json"),
                ..paths.clone()
            },
            uid,
        )
        .err(),
        Some(LocalRootError::NonCanonicalPath)
    );
    assert_eq!(
        Verifier::from_local_root_for_test(
            &LocalRootPaths {
                floor_file: canonical_dir.clone(),
                ..paths.clone()
            },
            uid,
        )
        .err(),
        Some(LocalRootError::NotRegularFile)
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let sym_manifest = canonical_dir.join("sym-manifest.json");
        let sym_key = canonical_dir.join("sym-key.key");
        let sym_floor = canonical_dir.join("sym-floor.toml");
        symlink(&paths.manifest, &sym_manifest).unwrap();
        symlink(&paths.verifying_key, &sym_key).unwrap();
        symlink(&paths.floor_file, &sym_floor).unwrap();
        for bad in [
            LocalRootPaths {
                manifest: sym_manifest,
                ..paths.clone()
            },
            LocalRootPaths {
                verifying_key: sym_key,
                ..paths.clone()
            },
            LocalRootPaths {
                floor_file: sym_floor,
                ..paths.clone()
            },
        ] {
            assert_eq!(
                Verifier::from_local_root_for_test(&bad, uid).err(),
                Some(LocalRootError::Symlink)
            );
        }

        let sym_dir = canonical_dir.join("sym-dir");
        symlink(&canonical_dir, &sym_dir).unwrap();
        assert_eq!(
            Verifier::from_local_root_for_test(
                &LocalRootPaths {
                    manifest: sym_dir.join("local-root.json"),
                    ..paths.clone()
                },
                uid,
            )
            .err(),
            Some(LocalRootError::Symlink)
        );

        // Writable ancestor directory is refused.
        set_mode(&canonical_dir, 0o775);
        assert_eq!(
            Verifier::from_local_root_for_test(&paths, uid).err(),
            Some(LocalRootError::InsecurePermissions)
        );
        set_mode(&canonical_dir, 0o700);

        set_mode(&paths.floor_file, 0o644);
        assert!(Verifier::from_local_root_for_test(&paths, uid).is_ok());
        set_mode(&paths.floor_file, 0o664);
        assert_eq!(
            Verifier::from_local_root_for_test(&paths, uid).err(),
            Some(LocalRootError::InsecurePermissions)
        );
        set_mode(&paths.floor_file, 0o600);
    }

    let big_floor = canonical_dir.join("big-floor.toml");
    std::fs::write(&big_floor, vec![b'a'; 70_000]).unwrap();
    set_mode(&big_floor, 0o600);
    assert_eq!(
        Verifier::from_local_root_for_test(
            &LocalRootPaths {
                floor_file: big_floor,
                ..paths
            },
            uid,
        )
        .err(),
        Some(LocalRootError::SizeExceeded)
    );
}

#[test]
fn local_root_loader_refuses_forged_digests_keys_and_manifests() {
    let dir = tempfile::tempdir().unwrap();
    let (paths, _) = write_local_root_fixture(
        dir.path(),
        Provider::ClaudeCode,
        HostKind::Ovh,
        Boundary::Machine,
    );
    let uid = path_owner_uid(&paths.manifest);
    let canonical_dir = std::fs::canonicalize(dir.path()).unwrap();

    let forged_floor = canonical_dir.join("forged-floor.toml");
    std::fs::write(&forged_floor, b"tampered = true\n").unwrap();
    set_mode(&forged_floor, 0o600);
    assert_eq!(
        Verifier::from_local_root_for_test(
            &LocalRootPaths {
                floor_file: forged_floor,
                ..paths.clone()
            },
            uid,
        )
        .err(),
        Some(LocalRootError::DigestMismatch)
    );

    let wrong_key = canonical_dir.join("wrong.key");
    std::fs::write(&wrong_key, [9u8; 32]).unwrap();
    set_mode(&wrong_key, 0o600);
    assert_eq!(
        Verifier::from_local_root_for_test(
            &LocalRootPaths {
                verifying_key: wrong_key,
                ..paths.clone()
            },
            uid,
        )
        .err(),
        Some(LocalRootError::DigestMismatch)
    );
    let zero_key = canonical_dir.join("zero.key");
    std::fs::write(&zero_key, [0u8; 32]).unwrap();
    set_mode(&zero_key, 0o600);
    assert_eq!(
        Verifier::from_local_root_for_test(
            &LocalRootPaths {
                verifying_key: zero_key,
                ..paths.clone()
            },
            uid,
        )
        .err(),
        Some(LocalRootError::InvalidKey)
    );

    let bad_manifest = canonical_dir.join("bad-manifest.json");
    let mut doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&paths.manifest).unwrap()).unwrap();
    doc["extra_field"] = serde_json::json!(true);
    std::fs::write(&bad_manifest, serde_json::to_vec(&doc).unwrap()).unwrap();
    set_mode(&bad_manifest, 0o600);
    assert!(matches!(
        Verifier::from_local_root_for_test(
            &LocalRootPaths {
                manifest: bad_manifest.clone(),
                ..paths.clone()
            },
            uid,
        ),
        Err(LocalRootError::Malformed { .. })
    ));

    let mut dup_doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&paths.manifest).unwrap()).unwrap();
    dup_doc["enrollments"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!(["Ovh", "ovh"]));
    std::fs::write(&bad_manifest, serde_json::to_vec(&dup_doc).unwrap()).unwrap();
    assert_eq!(
        Verifier::from_local_root_for_test(
            &LocalRootPaths {
                manifest: bad_manifest.clone(),
                ..paths.clone()
            },
            uid,
        )
        .err(),
        Some(LocalRootError::InvalidInventory)
    );

    let mut home_doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&paths.manifest).unwrap()).unwrap();
    home_doc["other_homes"] = serde_json::json!(["/alice"]);
    std::fs::write(&bad_manifest, serde_json::to_vec(&home_doc).unwrap()).unwrap();
    assert_eq!(
        Verifier::from_local_root_for_test(
            &LocalRootPaths {
                manifest: bad_manifest.clone(),
                ..paths.clone()
            },
            uid,
        )
        .err(),
        Some(LocalRootError::InvalidCustody)
    );

    let mut ip_doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&paths.manifest).unwrap()).unwrap();
    ip_doc["ipv4"] = serde_json::json!("127.0.0.1");
    std::fs::write(&bad_manifest, serde_json::to_vec(&ip_doc).unwrap()).unwrap();
    assert_eq!(
        Verifier::from_local_root_for_test(
            &LocalRootPaths {
                manifest: bad_manifest,
                ..paths
            },
            uid,
        )
        .err(),
        Some(LocalRootError::InvalidManifest)
    );
}

#[test]
fn local_root_loader_refuses_malformed_and_contradictory_floor_policies() {
    let update_floor = |paths: &LocalRootPaths, content: &str| {
        let digest = sha256_hex(content.as_bytes());
        std::fs::write(&paths.floor_file, content.as_bytes()).unwrap();
        set_mode(&paths.floor_file, 0o600);
        let mut doc: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&paths.manifest).unwrap()).unwrap();
        doc["floor_digest"] = serde_json::json!(digest);
        std::fs::write(&paths.manifest, serde_json::to_vec(&doc).unwrap()).unwrap();
        set_mode(&paths.manifest, 0o600);
    };

    // OVH host: malformed floor, wrong enrollment key, denied Anthropic, wrong IPv4 pin.
    let dir = tempfile::tempdir().unwrap();
    let (paths, _) = write_local_root_fixture(
        dir.path(),
        Provider::ClaudeCode,
        HostKind::Ovh,
        Boundary::Machine,
    );
    let uid = path_owner_uid(&paths.manifest);
    let manifest_doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&paths.manifest).unwrap()).unwrap();
    let enroll_key = manifest_doc["enrollment_key_sha256"].as_str().unwrap();

    for bad_floor in [
        "version = 1\nunknown_key = true\n".to_owned(),
        format!(
            "version = 1\nenrollment_key_sha256 = \"{}\"\ndeny_vendors = []\n\n[vendor.anthropic]\nipv4_egress = \"192.0.2.3\"\nrequire_network = \"ipv4_only_v1\"\n",
            "0".repeat(64)
        ),
        format!(
            "version = 1\nenrollment_key_sha256 = \"{enroll_key}\"\ndeny_vendors = [\"anthropic\"]\n\n[vendor.google]\nipv4_egress = \"192.0.2.3\"\nrequire_network = \"ipv4_only_v1\"\n"
        ),
        format!(
            "version = 1\nenrollment_key_sha256 = \"{enroll_key}\"\ndeny_vendors = []\n\n[vendor.anthropic]\nipv4_egress = \"198.51.100.9\"\nrequire_network = \"ipv4_only_v1\"\n\n[vendor.google]\nipv4_egress = \"192.0.2.3\"\nrequire_network = \"ipv4_only_v1\"\n"
        ),
    ] {
        update_floor(&paths, &bad_floor);
        assert_eq!(
            Verifier::from_local_root_for_test(&paths, uid).err(),
            Some(LocalRootError::InvalidFloor)
        );
    }

    // Hawk host: floor that fails to deny Anthropic is refused.
    let hawk_dir = tempfile::tempdir().unwrap();
    let (hawk_paths, _) = write_local_root_fixture(
        hawk_dir.path(),
        Provider::Antigravity,
        HostKind::Hawk,
        Boundary::Machine,
    );
    let hawk_doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&hawk_paths.manifest).unwrap()).unwrap();
    let hawk_key = hawk_doc["enrollment_key_sha256"].as_str().unwrap();
    let bad_hawk_floor = format!(
        "version = 1\nenrollment_key_sha256 = \"{hawk_key}\"\ndeny_vendors = []\n\n[vendor.anthropic]\nipv4_egress = \"192.0.2.3\"\nrequire_network = \"ipv4_only_v1\"\n\n[vendor.google]\nipv4_egress = \"192.0.2.3\"\nrequire_network = \"ipv4_only_v1\"\n"
    );
    update_floor(&hawk_paths, &bad_hawk_floor);
    assert_eq!(
        Verifier::from_local_root_for_test(&hawk_paths, uid).err(),
        Some(LocalRootError::InvalidFloor)
    );
}

#[test]
fn local_root_loader_refuses_malformed_and_contradictory_controller_placement() {
    let dir = tempfile::tempdir().unwrap();
    let (paths, ev) = write_local_root_fixture(
        dir.path(),
        Provider::ClaudeCode,
        HostKind::Ovh,
        Boundary::Controller,
    );
    let uid = path_owner_uid(&paths.manifest);
    let doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&paths.manifest).unwrap()).unwrap();
    let enroll_key = doc["enrollment_key_sha256"].as_str().unwrap().to_owned();
    let orig_placement = std::fs::read(&paths.floor_file).unwrap();

    let write_placement = |content: &str| {
        let digest = sha256_hex(content.as_bytes());
        std::fs::write(&paths.floor_file, content.as_bytes()).unwrap();
        set_mode(&paths.floor_file, 0o600);
        let mut m: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&paths.manifest).unwrap()).unwrap();
        m["placement_file_digest"] = serde_json::json!(digest);
        m.as_object_mut().unwrap().remove("floor_digest");
        std::fs::write(&paths.manifest, serde_json::to_vec(&m).unwrap()).unwrap();
        set_mode(&paths.manifest, 0o600);
    };

    // 1. Tampered placement file bytes vs placement_file_digest -> DigestMismatch.
    std::fs::write(&paths.floor_file, b"version = 1\n").unwrap();
    assert_eq!(
        Verifier::from_local_root_for_test(&paths, uid).err(),
        Some(LocalRootError::DigestMismatch)
    );
    std::fs::write(&paths.floor_file, &orig_placement).unwrap();

    // 2. Missing placement_file_digest on Controller manifest -> InvalidManifest.
    let mut missing_digest = doc.clone();
    missing_digest
        .as_object_mut()
        .unwrap()
        .remove("placement_file_digest");
    std::fs::write(
        &paths.manifest,
        serde_json::to_vec(&missing_digest).unwrap(),
    )
    .unwrap();
    assert_eq!(
        Verifier::from_local_root_for_test(&paths, uid).err(),
        Some(LocalRootError::InvalidManifest)
    );

    // 3. Mismatched optional floor_digest vs machine entry floor_file_digest -> DigestMismatch.
    let mut wrong_floor_digest = doc.clone();
    wrong_floor_digest["floor_digest"] = serde_json::json!("0".repeat(64));
    std::fs::write(
        &paths.manifest,
        serde_json::to_vec(&wrong_floor_digest).unwrap(),
    )
    .unwrap();
    assert_eq!(
        Verifier::from_local_root_for_test(&paths, uid).err(),
        Some(LocalRootError::DigestMismatch)
    );
    std::fs::write(&paths.manifest, serde_json::to_vec(&doc).unwrap()).unwrap();

    // 4. Malformed / contradictory placement.toml files -> InvalidFloor.
    let other_key = "1".repeat(64);
    let fd = &ev.floor_digest;
    for bad_placement in [
        // Machine floor syntax fed to Controller boundary.
        valid_floor_toml(HostKind::Ovh, Ipv4Addr::new(192, 0, 2, 3), &enroll_key),
        // Missing machine entry for enrollment_key_sha256.
        valid_controller_placement_toml(HostKind::Ovh, Ipv4Addr::new(192, 0, 2, 3), &other_key, fd),
        // Two egress-ovh machines.
        format!(
            "version = 1\n\n\
             [machines.\"{enroll_key}\"]\n\
             trusted_tags = [\"egress-ovh\", \"ipv4-static\", \"antigravity-runtime\"]\n\
             ipv4_egress = \"192.0.2.3\"\n\
             floor_file_digest = \"{fd}\"\n\n\
             [machines.\"{other_key}\"]\n\
             trusted_tags = [\"egress-ovh\", \"ipv4-static\"]\n\
             ipv4_egress = \"198.51.100.4\"\n\
             floor_file_digest = \"{fd}\"\n\n\
             [vendor.anthropic]\n\
             require_all = [\"egress-ovh\", \"ipv4-static\"]\n\
             require_network = \"ipv4_only_v1\"\n\
             exactly_one_machine = true\n\n\
             [vendor.google.runtime.antigravity]\n\
             require_all = [\"antigravity-runtime\"]\n\
             require_network = \"ipv4_only_v1\"\n\
             exactly_one_machine = false\n"
        ),
        // Weak anthropic rule (exactly_one_machine = false).
        format!(
            "version = 1\n\n\
             [machines.\"{enroll_key}\"]\n\
             trusted_tags = [\"egress-ovh\", \"ipv4-static\", \"antigravity-runtime\"]\n\
             ipv4_egress = \"192.0.2.3\"\n\
             floor_file_digest = \"{fd}\"\n\n\
             [vendor.anthropic]\n\
             require_all = [\"egress-ovh\", \"ipv4-static\"]\n\
             require_network = \"ipv4_only_v1\"\n\
             exactly_one_machine = false\n\n\
             [vendor.google.runtime.antigravity]\n\
             require_all = [\"antigravity-runtime\"]\n\
             require_network = \"ipv4_only_v1\"\n\
             exactly_one_machine = false\n"
        ),
        // Contradictory ipv4_egress pin vs manifest ipv4 (192.0.2.3).
        valid_controller_placement_toml(
            HostKind::Ovh,
            Ipv4Addr::new(198, 51, 100, 99),
            &enroll_key,
            fd,
        ),
    ] {
        write_placement(&bad_placement);
        assert_eq!(
            Verifier::from_local_root_for_test(&paths, uid).err(),
            Some(LocalRootError::InvalidFloor)
        );
    }

    // 5. Non-OVH host carrying egress-ovh tag in placement.toml -> InvalidFloor.
    let hawk_dir = tempfile::tempdir().unwrap();
    let (hawk_paths, hawk_ev) = write_local_root_fixture(
        hawk_dir.path(),
        Provider::Antigravity,
        HostKind::Hawk,
        Boundary::Controller,
    );
    let hawk_doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&hawk_paths.manifest).unwrap()).unwrap();
    let hawk_key = hawk_doc["enrollment_key_sha256"].as_str().unwrap();
    let bad_hawk = valid_controller_placement_toml(
        HostKind::Ovh,
        Ipv4Addr::new(192, 0, 2, 3),
        hawk_key,
        &hawk_ev.floor_digest,
    );
    let bad_hawk_digest = sha256_hex(bad_hawk.as_bytes());
    std::fs::write(&hawk_paths.floor_file, bad_hawk.as_bytes()).unwrap();
    set_mode(&hawk_paths.floor_file, 0o600);
    let mut updated_hawk = hawk_doc;
    updated_hawk["placement_file_digest"] = serde_json::json!(bad_hawk_digest);
    std::fs::write(
        &hawk_paths.manifest,
        serde_json::to_vec(&updated_hawk).unwrap(),
    )
    .unwrap();
    set_mode(&hawk_paths.manifest, 0o600);
    assert_eq!(
        Verifier::from_local_root_for_test(&hawk_paths, uid).err(),
        Some(LocalRootError::InvalidFloor)
    );
}
