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

pub(crate) fn write_local_root_fixture(
    dir: &std::path::Path,
    provider: Provider,
    kind: HostKind,
    boundary: Boundary,
) -> (LocalRootPaths, Evidence) {
    let (v, mut e) = fixture(provider, kind, boundary);
    let canonical_dir = std::fs::canonicalize(dir).unwrap();
    let floor_path = canonical_dir.join("machine-floor.toml");
    let key_path = canonical_dir.join("verifying.key");
    let manifest_path = canonical_dir.join("local-root.json");

    let floor_bytes = b"schema = 1\nstrict = true\n";
    let floor_digest = sha256_hex(floor_bytes);
    let key_bytes = signer().public_key().as_ref().to_vec();
    let key_sha256 = sha256_hex(&key_bytes);

    std::fs::write(&floor_path, floor_bytes).unwrap();
    std::fs::write(&key_path, &key_bytes).unwrap();
    set_mode(&floor_path, 0o600);
    set_mode(&key_path, 0o600);

    let r = &v.roots;
    let manifest = serde_json::json!({
        "version": 1,
        "boundary": r.boundary,
        "ovh": r.ovh,
        "ipv4": r.ipv4,
        "enrollment": r.enrollment,
        "kind": r.kind,
        "floor_digest": floor_digest,
        "verifying_key_sha256": key_sha256,
        "challenge": r.challenge,
        "route": r.route,
        "policy": r.policy,
        "boot": r.boot,
        "enrollments": r.enrollments,
        "antigravity_runtime": r.antigravity_runtime,
        "other_homes": r.other_homes,
        "google": r.google,
        "registered": r.registered,
        "account": r.account,
    });
    std::fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    set_mode(&manifest_path, 0o600);

    e.floor_digest = floor_digest;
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
        (Provider::Antigravity, HostKind::Hawk, Boundary::Machine),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (paths, mut evidence) = write_local_root_fixture(dir.path(), provider, kind, boundary);
        let mut verifier = Verifier::from_local_root(&paths).unwrap();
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

    // Hex-encoded verifying key is also accepted when its 32-byte digest matches.
    let dir = tempfile::tempdir().unwrap();
    let (paths, evidence) = write_local_root_fixture(
        dir.path(),
        Provider::ClaudeCode,
        HostKind::Ovh,
        Boundary::Machine,
    );
    let hex_key: String = signer()
        .public_key()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    std::fs::write(&paths.verifying_key, format!("{hex_key}\n")).unwrap();
    set_mode(&paths.verifying_key, 0o600);
    let verifier = Verifier::from_local_root(&paths).unwrap();
    assert!(verifier.verify(Signed::new(&evidence).raw(), 0).is_ok());
}

#[test]
fn local_root_loader_refuses_unsafe_paths_symlinks_and_sizes() {
    let dir = tempfile::tempdir().unwrap();
    let (paths, _) = write_local_root_fixture(
        dir.path(),
        Provider::ClaudeCode,
        HostKind::Ovh,
        Boundary::Machine,
    );
    let canonical_dir = std::fs::canonicalize(dir.path()).unwrap();

    assert_eq!(
        Verifier::from_local_root(&LocalRootPaths {
            manifest: std::path::PathBuf::from("relative/local-root.json"),
            ..paths.clone()
        })
        .err(),
        Some(LocalRootError::NonCanonicalPath)
    );
    assert_eq!(
        Verifier::from_local_root(&LocalRootPaths {
            manifest: canonical_dir.join("sub/../local-root.json"),
            ..paths.clone()
        })
        .err(),
        Some(LocalRootError::NonCanonicalPath)
    );
    assert_eq!(
        Verifier::from_local_root(&LocalRootPaths {
            floor_file: canonical_dir.clone(),
            ..paths.clone()
        })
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
                Verifier::from_local_root(&bad).err(),
                Some(LocalRootError::Symlink)
            );
        }

        let sym_dir = canonical_dir.join("sym-dir");
        symlink(&canonical_dir, &sym_dir).unwrap();
        assert_eq!(
            Verifier::from_local_root(&LocalRootPaths {
                manifest: sym_dir.join("local-root.json"),
                ..paths.clone()
            })
            .err(),
            Some(LocalRootError::NonCanonicalPath)
        );

        set_mode(&paths.floor_file, 0o644);
        assert!(Verifier::from_local_root(&paths).is_ok());
        set_mode(&paths.floor_file, 0o664);
        assert_eq!(
            Verifier::from_local_root(&paths).err(),
            Some(LocalRootError::InsecurePermissions)
        );
        set_mode(&paths.floor_file, 0o600);
    }

    let big_floor = canonical_dir.join("big-floor.toml");
    std::fs::write(&big_floor, vec![b'a'; 70_000]).unwrap();
    set_mode(&big_floor, 0o600);
    assert_eq!(
        Verifier::from_local_root(&LocalRootPaths {
            floor_file: big_floor,
            ..paths
        })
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
    let canonical_dir = std::fs::canonicalize(dir.path()).unwrap();

    let forged_floor = canonical_dir.join("forged-floor.toml");
    std::fs::write(&forged_floor, b"tampered = true\n").unwrap();
    set_mode(&forged_floor, 0o600);
    assert_eq!(
        Verifier::from_local_root(&LocalRootPaths {
            floor_file: forged_floor,
            ..paths.clone()
        })
        .err(),
        Some(LocalRootError::DigestMismatch)
    );

    let wrong_key = canonical_dir.join("wrong.key");
    std::fs::write(&wrong_key, [9u8; 32]).unwrap();
    set_mode(&wrong_key, 0o600);
    assert_eq!(
        Verifier::from_local_root(&LocalRootPaths {
            verifying_key: wrong_key,
            ..paths.clone()
        })
        .err(),
        Some(LocalRootError::DigestMismatch)
    );
    let zero_key = canonical_dir.join("zero.key");
    std::fs::write(&zero_key, [0u8; 32]).unwrap();
    set_mode(&zero_key, 0o600);
    assert_eq!(
        Verifier::from_local_root(&LocalRootPaths {
            verifying_key: zero_key,
            ..paths.clone()
        })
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
        Verifier::from_local_root(&LocalRootPaths {
            manifest: bad_manifest.clone(),
            ..paths.clone()
        }),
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
        Verifier::from_local_root(&LocalRootPaths {
            manifest: bad_manifest.clone(),
            ..paths.clone()
        })
        .err(),
        Some(LocalRootError::InvalidInventory)
    );

    let mut home_doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&paths.manifest).unwrap()).unwrap();
    home_doc["other_homes"] = serde_json::json!(["/alice"]);
    std::fs::write(&bad_manifest, serde_json::to_vec(&home_doc).unwrap()).unwrap();
    assert_eq!(
        Verifier::from_local_root(&LocalRootPaths {
            manifest: bad_manifest.clone(),
            ..paths.clone()
        })
        .err(),
        Some(LocalRootError::InvalidCustody)
    );

    let mut ip_doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&paths.manifest).unwrap()).unwrap();
    ip_doc["ipv4"] = serde_json::json!("127.0.0.1");
    std::fs::write(&bad_manifest, serde_json::to_vec(&ip_doc).unwrap()).unwrap();
    assert_eq!(
        Verifier::from_local_root(&LocalRootPaths {
            manifest: bad_manifest,
            ..paths
        })
        .err(),
        Some(LocalRootError::InvalidManifest)
    );
}
