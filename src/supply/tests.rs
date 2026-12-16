use super::*;
#[cfg(all(feature = "full", feature = "test-support"))]
mod p9b;
use custody::{Binding, Operation};
use descriptor::{Trust, cloudflare, install};
use destination::{Resolution, Resolver, parse, pin};
use ring::signature::{Ed25519KeyPair, KeyPair};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

fn supply(key: &str, runtime: &str, schema: &str) -> SupplyV1 {
    SupplyV1 {
        provider_key: key.into(),
        runtime: runtime.into(),
        credential_schema: schema.into(),
    }
}
fn host<'a>(name: &'a str, digest: &'a str) -> HostProof<'a> {
    let enrollment = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    HostProof {
        host: name,
        enrollment,
        pinned_enrollment: enrollment,
        policy_bytes: b"policy",
        floor_file_digest: digest,
        facts_fresh: true,
        static_ipv4: true,
        ipv4_only_v1: true,
        antigravity_runtime: true,
        sealed_single_browser: true,
        ultra_policy: true,
        machine_native: true,
        environment_scrubbed: true,
    }
}
#[test]
fn anthropic_never_leaves_floor() -> Result<()> {
    let digest = format!("{:x}", Sha256::digest(b"policy"));
    for schema in [
        "anthropic-oauth-v2",
        "claude-code-auth-v1",
        "claude-subscription",
        "oauth",
        "ordinary-api-key-v1",
        "",
    ] {
        assert!(supply("anthropic", "pi", schema).floor(None).is_err());
    }
    for (runtime, schema) in [
        ("pi", "anthropic-api-key-v1"),
        ("claude-code", "claude-code-auth-v1"),
    ] {
        let f = supply("anthropic", runtime, schema).floor(None)?;
        for name in ["ovh", "hawk", "falcon", "other"] {
            let mut proof = host(name, &digest);
            assert_eq!(f.admit(Some(&proof)).is_ok(), name == "ovh");
            proof.static_ipv4 = false;
            assert!(f.admit(Some(&proof)).is_err());
        }
    }
    assert!(
        supply("deepseek", "claude-code", "deepseek-api-key-v1")
            .floor(None)
            .is_err()
    );
    let descriptor = cloudflare()?;
    let request = pi::Inference {
        descriptor: &descriptor,
        account_id: Some("0123456789abcdef0123456789abcdef"),
        model: &descriptor.models()[0],
        input: "hello",
    };
    let endpoint = descriptor.endpoint(request.account_id)?;
    let mut key = pi::Credential {
        issuer: &supply("anthropic", "pi", "anthropic-api-key-v1"),
        audience: endpoint.as_str(),
        token: "fixture",
    };
    assert!(request.authorize(&key).is_err());
    let ordinary = supply(descriptor.key(), "pi", "ordinary-api-key-v1");
    key.issuer = &ordinary;
    assert!(request.authorize(&key).is_ok());
    key.token = "sk-ant-fixture";
    assert!(request.authorize(&key).is_err());
    assert_eq!(request.body()?["model"], descriptor.models()[0]);
    Ok(())
}
#[test]
fn google_isolation_and_throttle() -> Result<()> {
    let digest = format!("{:x}", Sha256::digest(b"policy"));
    for (runtime, schema, wrong) in [
        ("pi", "pi-google-ai-ultra-v1", "antigravity-auth-v1"),
        (
            "antigravity",
            "antigravity-auth-v1",
            "pi-google-ai-ultra-v1",
        ),
    ] {
        let floor = supply("google", runtime, schema).floor(None)?;
        assert!(supply("google", runtime, wrong).floor(None).is_err());
        assert!(
            supply("google", runtime, "gemini-api-key-v1")
                .floor(None)
                .is_err()
        );
        for name in ["hawk", "falcon", "ovh"] {
            floor.admit(Some(&host(name, &digest)))?;
        }
        for p in [
            host("unknown", &digest),
            host("hawk", "bad"),
            HostProof {
                facts_fresh: false,
                ..host("hawk", &digest)
            },
            HostProof {
                ipv4_only_v1: false,
                ..host("hawk", &digest)
            },
            HostProof {
                antigravity_runtime: false,
                ..host("hawk", &digest)
            },
        ] {
            assert!(floor.admit(Some(&p)).is_err());
        }
    }
    assert!(!requires_supply_evidence("matrix-pi-gemini"));
    assert!(!requires_supply_evidence("matrix-pi.google"));
    assert!(requires_supply_evidence("matrix-pi.google.extra"));
    assert_eq!(
        signed_package("matrix-pi-gemini", "pi-google-ai-ultra-v1")?,
        Some(Floor::Ultra)
    );
    assert!(signed_package("matrix-pi-gemini", "antigravity-auth-v1").is_err());
    assert!(
        Floor::Ultra
            .admit(Some(&HostProof {
                ultra_policy: false,
                ..host("ovh", &digest)
            }))
            .is_err()
    );
    Floor::Ultra.admit(Some(&HostProof {
        sealed_single_browser: false,
        ..host("ovh", &digest)
    }))?;
    assert!(
        Floor::Antigravity
            .admit(Some(&HostProof {
                sealed_single_browser: false,
                ..host("ovh", &digest)
            }))
            .is_err()
    );
    Floor::Antigravity.admit(Some(&HostProof {
        ultra_policy: false,
        ..host("ovh", &digest)
    }))?;
    let t = Instant::now();
    assert!(UltraWarmup::default().reserve(t).is_err());
    for (status, exhausted) in [(429, false), (200, true)] {
        let mut warm = UltraWarmup::opt_in(Duration::from_secs(1))?;
        warm.reserve(t)?;
        assert!(warm.reserve(t).is_err());
        warm.observe(status, exhausted);
        assert!(warm.reserve(t + Duration::from_secs(2)).is_err());
    }
    Ok(())
}
fn signer() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[1; 32]).unwrap()
}
#[test]
fn supply_custody_swap() -> Result<()> {
    let signer = signer();
    let public = signer.public_key().as_ref().try_into()?;
    let a = Binding {
        supply_v1: supply("seller-a", "pi", "ordinary-api-key-v1"),
        backend: "pi.openai_chat".into(),
        owner: "o".into(),
        account: "a".into(),
        custody: "portable".into(),
        generation: 1,
    };
    let b = Binding {
        supply_v1: supply("seller-b", "pi", "ordinary-api-key-v1"),
        ..a.clone()
    };
    let root = std::path::Path::new("/accounts");
    assert_ne!(a.home(root)?, b.home(root)?);
    for op in [
        Operation::Apply,
        Operation::Wipe,
        Operation::Launch,
        Operation::Projection,
        Operation::Retention,
        Operation::Usage,
        Operation::Renewal,
        Operation::Recovery,
    ] {
        let sig = signer.sign(&a.frame(op, b"payload")?);
        a.verify(op, b"payload", sig.as_ref(), public)?;
        assert!(b.verify(op, b"payload", sig.as_ref(), public).is_err());
    }
    Ok(())
}
struct Dns(&'static str, &'static str);
impl Resolver for Dns {
    fn resolve(&self, _: &str) -> Result<Resolution> {
        Ok(Resolution {
            aliases: vec!["cdn.example.org".into(), self.0.into()],
            addresses: vec!["1.1.1.1".parse()?, self.1.parse()?],
        })
    }
}
const GOOD: Dns = Dns("node.example.org", "8.8.8.8");
#[test]
fn destination_rebinding_and_redirects() -> Result<()> {
    for bad in [
        "https://api.anthropic.com.",
        "https://a.claude.ai",
        "https://accounts.google.com",
        "https://127.1",
        "https://[::1]",
        "https://user@foo.example",
        "https://foo.example:81",
        "https://foo.example/%2e%2e",
        "https://foo.example/../api",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
    let url = parse("https://FOO.example.:443/api")?;
    assert_eq!(url.as_str(), "https://foo.example/api");
    assert_eq!(pin(&url, &GOOD)?.ip().to_string(), "1.1.1.1");
    assert!(pin(&url, &Dns("auth.anthropic.com", "8.8.8.8")).is_err());
    for ip in [
        "10.0.0.1",
        "169.254.169.254",
        "::ffff:8.8.8.8",
        "fd00::1",
        "::1",
        "127.0.0.1",
    ] {
        assert!(pin(&url, &Dns("node.example.org", ip)).is_err());
    }
    assert!(destination::accept(reqwest::StatusCode::FOUND).is_err());
    Ok(())
}
#[test]
fn signed_fifth_and_protocols() -> Result<()> {
    let signer = signer();
    let public = signer.public_key().as_ref().try_into()?;
    let verify = |data: &str, head, namespace: &str, unsigned: bool| {
        let bytes = data.as_bytes();
        let sig = signer.sign(bytes);
        install(
            Trust {
                namespace,
                signer: public,
                head,
            },
            bytes,
            if unsigned { &[] } else { sig.as_ref() },
            &format!("{:x}", Sha256::digest(bytes)),
            &GOOD,
        )
    };
    let data = include_str!("../../components/store/src/supply_descriptor/cloudflare.json")
        .replace("cloudflare-workers-ai", "fifth")
        .replace("api.cloudflare.com", "api.example.org")
        .replace("true", "false");
    for &(key, _) in crate::first_party_sources::PROVIDER_SOURCES {
        assert!(
            verify(&data.replace("fifth", key), 0, key, false).is_err(),
            "{key}"
        );
    }

    for protocol in [
        "openai_chat",
        "openai_responses",
        "anthropic_messages",
        "embeddings_v1",
    ] {
        let d = verify(&data.replace("openai_chat", protocol), 0, "fifth", false)?;
        let f = supply("fifth", "pi", "ordinary-api-key-v1").floor(Some(&d))?;
        assert_eq!(f, Floor::None);
        f.admit(None)?;
        let req = pi::Inference {
            descriptor: &d,
            account_id: None,
            model: &d.models()[0],
            input: "hi",
        };
        assert_eq!(req.body().is_err(), protocol == "embeddings_v1");
    }
    assert!(verify(&data, 1, "fifth", false).is_err());
    assert!(verify(&data, 0, "fifth", true).is_err());
    assert!(verify(&data.replace("fifth", "google"), 0, "google", false).is_err());
    for field in ["floor", "headers", "script", "unknown"] {
        assert!(
            verify(
                &data.replacen('{', &format!("{{\"{field}\":false,"), 1),
                0,
                "fifth",
                false
            )
            .is_err()
        );
    }
    Ok(())
}

#[cfg(all(feature = "full", feature = "test-support"))]
#[tokio::test]
async fn supply_cloudflare_from_catalog_to_signed_launch() -> Result<()> {
    use super::{
        catalog::{Admission, Initiator},
        custody::Projection,
    };
    use crate::{
        provider_service::ProviderAuthService,
        store::{
            Store,
            supply::{Card, Choice, Evidence, Lineage, Pin, Protocol, Selector, Task},
        },
    };
    let dir = tempfile::tempdir()?;
    let db = Store::connect("sqlite::memory:", dir.path().join("artifacts")).await?;
    db.migrate().await?;
    let auth = ProviderAuthService::open(dir.path())?;
    let d = cloudflare()?;
    let provider = d.register(&db, "owner", None, &GOOD).await?;
    assert!(
        d.register(&db, "owner", Some(&provider), &GOOD)
            .await
            .is_err()
    );
    let model = db
        .append_supply(
            "owner",
            None,
            &Card::Model {
                canonical_id: "deepseek".into(),
                maker: "deepseek".into(),
                lineage: Lineage::Exact,
            },
        )
        .await?;
    let projection = Projection {
        binding: Binding {
            supply_v1: supply(d.key(), "pi", "ordinary-api-key-v1"),
            backend: "pi.openai_chat".into(),
            owner: "owner".into(),
            account: "12345678-1234-1234-1234-123456789abc".into(),
            custody: "portable".into(),
            generation: 1,
        },
        descriptor_digest: d.digest().into(),
        account_id: Some("0123456789abcdef0123456789abcdef".into()),
    };
    let offering = db
        .append_supply(
            "owner",
            None,
            &Card::Offering {
                provider,
                model,
                remote_id: d.models()[0].clone(),
                endpoint: projection.check(&d)?.to_string(),
                protocol: Protocol::OpenaiChat,
                pricing_revision: 1,
                context_window: 4096,
                data_policy: "standard".into(),
                capabilities: [("agentic".to_string(), Evidence::Verified)].into(),
                task: Task::Agentic,
                serving_hosts: Vec::new(),
            },
        )
        .await?;
    let choice = Choice {
        offering_id: offering.id,
        offering_revision: offering.revision,
    };
    db.execute_for_test(r#"INSERT INTO provider_account_registries VALUES ('owner',1,'{"revision":1,"accounts":[{"id":"12345678-1234-1234-1234-123456789abc","provider_id":"matrix-pi","label":"test","enabled":true,"portable_credentials":true}],"defaults":{}}')"#).await?;
    db.execute_for_test("INSERT INTO account_metadata VALUES ('owner','12345678-1234-1234-1234-123456789abc','cloudflare-workers-ai','api_key','ordinary-api-key-v1','portable','ready',1,'matrix-pi',NULL,NULL)").await?;
    let def = serde_json::from_value(
        serde_json::json!({"runtime":"pi","backend_id":"pi.openai_chat","account_id":projection.binding.account,"model":null,"effort":null,"override_policy":{},"placement":{},"tools":[],"mcp_bindings":[],"skills":[],"budgets":{},"concurrency":1,"roles":[],"unattended_eligible":false}),
    )?;
    let agent = Pin {
        id: db.create_agent("owner", "Cloud", &def, None).await?,
        revision: 1,
    };
    let mut incompatible = db
        .supply_revision(
            "owner",
            crate::store::supply::Facet::Offering,
            &Pin {
                id: choice.offering_id.clone(),
                revision: 1,
            },
        )
        .await?;
    if let Card::Offering { protocol, .. } = &mut incompatible {
        *protocol = Protocol::OpenaiResponses;
    }
    let bad = db.append_supply("owner", None, &incompatible).await?;
    let mismatch = Choice {
        offering_id: bad.id,
        offering_revision: bad.revision,
    };
    assert!(
        db.bind_shortlist("owner", &agent, &choice, &[choice.clone(), mismatch])
            .await
            .is_err()
    );
    db.bind_shortlist("owner", &agent, &choice, std::slice::from_ref(&choice))
        .await?;
    assert_eq!(
        db.select_offering("owner", &agent, Selector::Legacy("deepseek"))
            .await?,
        choice
    );
    let plugins = std::sync::Arc::new(crate::plugin_catalog::PluginCatalog::open(
        dir.path(),
        None,
    )?);
    let catalog = crate::provider_catalog::ProviderCatalog::open(dir.path(), plugins)?;
    let request = |initiator| Admission {
        catalog: &catalog,
        owner: "owner",
        agent: &agent,
        selection: Selector::Exact(&choice),
        projection: &projection,
        descriptor: &d,
        operation_id: "op",
        machine_key: "fixture",
        input: "hello",
        initiator,
    };
    projection.enroll(&auth, &d, "opaque-first")?;
    db.execute_for_test("UPDATE account_metadata SET agent_initiated_use='allow'")
        .await?;
    assert!(request(Initiator::Agent).sign(&db, &auth).await.is_err());
    assert!(request(Initiator::Person).sign(&db, &auth).await.is_err());
    install_signed_pi(dir.path(), d.key())?;
    catalog.refresh_external()?;
    assert!(catalog.latest_package("matrix-pi").is_some());
    assert!(signed_package("matrix-pi", "ordinary-api-key-v1").is_err());
    assert!(requires_supply_evidence("matrix-pi"));
    db.execute_for_test("UPDATE account_metadata SET custody='machine_native'")
        .await?;
    assert!(request(Initiator::Agent).sign(&db, &auth).await.is_err());
    assert!(request(Initiator::Person).sign(&db, &auth).await.is_err());
    db.execute_for_test("UPDATE account_metadata SET custody='portable'")
        .await?;
    Admission {
        operation_id: "agent-allowed",
        ..request(Initiator::Agent)
    }
    .sign(&db, &auth)
    .await?;
    Admission {
        operation_id: "manual",
        ..request(Initiator::Person)
    }
    .sign(&db, &auth)
    .await?;
    db.execute_for_test("UPDATE account_metadata SET agent_initiated_use=NULL")
        .await?;
    assert_eq!(
        request(Initiator::Agent)
            .sign(&db, &auth)
            .await
            .err()
            .unwrap()
            .to_string(),
        "agent_initiated_use_denied"
    );
    let frame = request(Initiator::Person).sign(&db, &auth).await?;
    assert_eq!(frame.launch.offering_id, choice.offering_id);
    assert_eq!(frame.launch.projection, projection);
    check_dispatch_registry_fence(&db, &auth, frame.launch).await?;
    let mut rotated = projection.clone();
    rotated.binding.generation = 2;
    rotated.enroll(&auth, &d, "opaque-second")?;
    custody::Lookup::sign(&projection, &d, "fixture", Operation::Recovery, &auth)?;
    assert!(custody::Lookup::sign(&projection, &d, "fixture", Operation::Renewal, &auth).is_err());
    assert!(request(Initiator::Person).sign(&db, &auth).await.is_err());
    assert!(
        Admission {
            projection: &rotated,
            machine_key: "other-machine",
            ..request(Initiator::Person)
        }
        .sign(&db, &auth)
        .await
        .err()
        .unwrap()
        .to_string()
        .contains("requires reconciliation")
    );
    Admission {
        operation_id: "second",
        projection: &rotated,
        ..request(Initiator::Person)
    }
    .sign(&db, &auth)
    .await?;
    drop(auth);
    let reopened = ProviderAuthService::open(dir.path())?;
    assert!(
        request(Initiator::Person)
            .sign(&db, &reopened)
            .await
            .is_err()
    );
    assert!(
        Admission {
            projection: &rotated,
            machine_key: "third-machine",
            ..request(Initiator::Person)
        }
        .sign(&db, &reopened)
        .await
        .is_err()
    );
    Admission {
        operation_id: "third",
        projection: &rotated,
        ..request(Initiator::Person)
    }
    .sign(&db, &reopened)
    .await?;
    Ok(())
}

#[tokio::test]
async fn rejected_resolution_never_opens_vault() -> Result<()> {
    let d = cloudflare()?;
    let req = pi::Inference {
        descriptor: &d,
        account_id: Some("0123456789abcdef0123456789abcdef"),
        model: &d.models()[0],
        input: "fixture",
    };
    let issuer = supply(d.key(), "pi", "ordinary-api-key-v1");
    let result = req
        .send(&issuer, Dns("node.example.org", "::1"), || {
            panic!("opened credential before DNS admission")
        })
        .await;
    assert!(result.is_err());
    Ok(())
}

#[test]
fn compiled_origins_are_exclusive_to_their_issuer() -> Result<()> {
    for (key, endpoint, schema) in [
        (
            "openai",
            "https://api.openai.com/v1/responses",
            "openai-api-key-v1",
        ),
        (
            "deepseek",
            "https://api.deepseek.com/chat/completions",
            "deepseek-api-key-v1",
        ),
    ] {
        let d = descriptor::builtin(key)?;
        let expected = d.endpoint(None)?;
        assert_eq!(expected.as_str(), endpoint);
        assert_eq!(d.origin_url()?.origin(), expected.origin());
        assert!(parse(endpoint).is_err());
        assert!(d.endpoint(Some("account")).is_err());
        assert_eq!(supply(key, "pi", schema).floor(Some(&d))?, Floor::None);
        assert!(
            supply(key, "pi", "ordinary-api-key-v1")
                .floor(Some(&d))
                .is_err()
        );
        assert!(
            supply("anthropic", "pi", "anthropic-api-key-v1")
                .floor(Some(&d))
                .is_err()
        );
    }
    assert!(requires_supply_evidence("claude-code.unknown"));
    assert!(requires_supply_evidence("matrix-pi.unknown"));
    Ok(())
}

#[cfg(all(feature = "full", feature = "test-support"))]
fn install_signed_pi(root: &std::path::Path, vendor: &str) -> Result<()> {
    use crate::provider_catalog::sdk::{
        StandardProviderSource,
        backend::{Backend, BackendMethod, CredentialKind, Custody},
        build_package,
    };
    let source: StandardProviderSource =
        serde_json::from_str(include_str!("../../plugins/matrix-pi-openai/provider.json"))?;
    let mut package = build_package(source.compile()?)?;
    let m = &mut package.manifest;
    m.id = "matrix-pi".into();
    m.authentication.schema_version = 2;
    m.authentication.portable_schema = "ordinary-api-key-v1".into();
    m.authentication.projection_schema = "matrix-pi-v1".into();
    m.compatibility.min_controller_contract = 3;
    m.compatibility.max_controller_contract = 3;
    m.compatibility.auth_contract_fingerprint = format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(&m.authentication)?)
    );
    m.backends = Some(vec![Backend {
        id: format!("matrix-pi.{vendor}"),
        vendor: vendor.into(),
        available: true,
        methods: vec![BackendMethod {
            id: m.authentication.methods[0].id.clone(),
            kind: CredentialKind::ApiKey,
            credential_schema: "ordinary-api-key-v1".into(),
            custody: Custody::Portable,
            requires_host_placement_pin: false,
            service_admission_required: true,
            network_constraints: vec![],
            identity_extractor: "subject".into(),
        }],
        runtime: m.runtime.clone(),
        projection: m.authentication.clone(),
        model_catalog: Default::default(),
        presets: m.configuration.presets.clone(),
        usage_collector: "usage".into(),
    }]);
    let mut invalid = m.clone();
    invalid.backends.as_mut().unwrap()[0].methods[0].credential_schema =
        "anthropic-oauth-v2".into();
    assert!(crate::project_placement::validate_signed_floor(&invalid).is_err());
    package.package_schema = 3;
    package.contract_fingerprint = crate::provider_catalog::sdk::contract_fingerprint(m)?;
    // The retained SDK reads schema three but its writer emits legacy packages only.
    let mut value = serde_json::to_value(&package)?;
    value["manifest"]["backends"] = serde_json::to_value(&package.manifest.backends)?;
    crate::provider_catalog::write_signed_provider(root, &package, &serde_json::to_vec(&value)?);
    Ok(())
}

#[cfg(feature = "full")]
#[test]
fn supply_vault_rejects_foreign_opaque_credentials() -> Result<()> {
    use custody::Projection;
    let signer = signer();
    let provider = |name: &str| {
        let data = include_str!("../../components/store/src/supply_descriptor/cloudflare.json")
            .replace("cloudflare-workers-ai", name)
            .replace("api.cloudflare.com", &format!("{name}.example.org"))
            .replace("true", "false");
        let bytes = data.as_bytes();
        install(
            Trust {
                namespace: name,
                signer: signer.public_key().as_ref().try_into().unwrap(),
                head: 0,
            },
            bytes,
            signer.sign(bytes).as_ref(),
            &format!("{:x}", Sha256::digest(bytes)),
            &GOOD,
        )
    };
    let first = provider("first")?;
    let second = provider("second")?;
    let projection = |d: &descriptor::Verified| Projection {
        binding: Binding {
            supply_v1: supply(d.key(), "pi", "ordinary-api-key-v1"),
            backend: "pi.openai_chat".into(),
            owner: "o".into(),
            account: "11111111-1111-4111-8111-111111111111".into(),
            custody: "portable".into(),
            generation: 1,
        },
        descriptor_digest: d.digest().into(),
        account_id: None,
    };
    let dir = tempfile::tempdir()?;
    let service = crate::provider_service::ProviderAuthService::open(dir.path())?;
    let original = projection(&first);
    let mut foreign = projection(&second);
    original.enroll(&service, &first, "opaque")?;
    let recipient = "CQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
    original.seal(&service, &first, recipient, false)?;
    assert!(foreign.seal(&service, &second, recipient, false).is_err());
    assert!(foreign.seal(&service, &second, recipient, true).is_err());
    foreign.binding.generation = 2;
    assert!(foreign.enroll(&service, &second, "opaque").is_err());
    let mut swapped = original.clone();
    swapped.binding.account = "22222222-2222-4222-8222-222222222222".into();
    assert!(swapped.seal(&service, &first, recipient, false).is_err());
    original.seal(&service, &first, recipient, false)?;
    Ok(())
}

#[cfg(all(feature = "full", feature = "test-support"))]
async fn check_dispatch_registry_fence(
    db: &crate::store::Store,
    auth: &crate::provider_service::ProviderAuthService,
    mut launch: custody::Launch,
) -> Result<()> {
    launch.operation_id = "race".into();
    let vault = auth.account(&serde_json::from_value(serde_json::json!(
        launch.projection.binding.account
    ))?)?;
    let bytes = serde_json::to_vec(&launch)?;
    let mut registry = db.provider_accounts("owner").await?;
    registry.revision += 1;
    for (enabled, revoking, expected) in [(false, false, 2), (true, true, 2), (true, false, 1)] {
        registry.accounts[0].enabled = enabled;
        registry.accounts[0].revoking = revoking;
        db.execute_for_test(&format!("UPDATE provider_account_registries SET revision=2,value='{}' WHERE owner_user_id='owner'",serde_json::to_string(&registry)?)).await?;
        let error = vault
            .sign_pi_launch(db, expected, &bytes)
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "stale or unavailable Pi account");
    }
    // Only the current admission can consume this operation ID.
    vault.sign_pi_launch(db, registry.revision, &bytes).await?;
    assert!(
        vault
            .sign_pi_launch(db, registry.revision, &bytes)
            .await
            .is_err()
    );
    Ok(())
}
