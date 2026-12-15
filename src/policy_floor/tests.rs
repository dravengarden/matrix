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
