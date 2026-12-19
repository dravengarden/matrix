//! Document translation admission, staging, slot and drain on a signed,
//! installed fixture release (the Grok package: a rotating subscription
//! whose sealed credential files make a private copy possible).
use super::*;
use crate::machine_plugins::tests::seal_auth_for_test;
use crate::machine_protocol::portable_usage::PortableTranslationBlock;

/// A fake collector: `translate` echoes each block with the operation, the
/// `token_refresh` it received and whether it ran in a private copy. A
/// model starting with `sleep` records its PID in its home and waits.
const COLLECTOR: &str = r#"
import { chmodSync, mkdirSync, writeFileSync } from "node:fs";
const request = JSON.parse(await Bun.stdin.text());
const home = process.env.HOME ?? "";
if (request.model.startsWith("sleep")) {
  mkdirSync(home, { recursive: true });
  if (request.model === "sleep-orphan") {
    // A descendant in the collector's group that ignores SIGTERM.
    const orphan = Bun.spawn([process.execPath, "-e", "process.on('SIGTERM', () => {}); setInterval(() => {}, 1000);"], { stdin: "ignore", stdout: "ignore", stderr: "ignore" });
    writeFileSync(`${home}/orphan.pid`, String(orphan.pid));
  }
  if (request.model === "sleep-locked") {
    // A private copy that cannot be removed until the test unlocks it.
    mkdirSync(`${home}/locked`, { recursive: true });
    writeFileSync(`${home}/locked/file`, "x");
    chmodSync(`${home}/locked`, 0o500);
  }
  writeFileSync(`${home}/collector.pid`, String(process.pid));
  await new Promise((resolve) => setTimeout(resolve, 60000));
}
const marker = [request.operation, String(request.token_refresh), String(home.includes("/private-homes/"))].join("|");
const translations = {};
for (const block of request.blocks) translations[block.id] = `ZH ${block.en_markdown} ${marker}`;
console.log(JSON.stringify({ translations, tokens_used: 11, home, spoofed: "x" }));
"#;

const TRANSLATING: &str = r#"{"schema":1,"token_refresh":"request","token_refresh_guard":"cli_not_started","translation":"ephemeral_turn"}"#;
const USAGE_ONLY: &str =
    r#"{"schema":1,"token_refresh":"request","token_refresh_guard":"cli_not_started"}"#;

struct Fixture {
    _root: tempfile::TempDir,
    store: MachinePluginStore,
    scoped: MachinePluginStore,
    account: ProviderAccountId,
    version: String,
    digest: String,
    package: ProviderPackage,
    signer: crate::machine_auth::MachineIdentity,
}

#[allow(clippy::too_many_lines)] // One signed install fixture.
async fn fixture(declaration: &str) -> Fixture {
    use cowboy_plugin_sdk::{
        HOST_RELEASE_SCHEMA_VERSION, PluginArtifactFormat, PluginArtifactProbe,
        PluginComponentKind, PluginManifest, PluginPackage, PluginPayload, PluginRelease,
        PluginRuntimeArtifacts,
    };
    use cowboy_provider_sdk::{PlatformTarget, StandardProviderSource, build_package};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let script = b"#!/bin/sh\nexit 0\n".to_vec();
    let script_digest = format!("sha256:{:x}", Sha256::digest(&script));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut request = [0_u8; 4_096];
            let _ = stream.read(&mut request).await;
            let _ = stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        script.len()
                    )
                    .as_bytes(),
                )
                .await;
            let _ = stream.write_all(&script).await;
        }
    });
    let source: StandardProviderSource = serde_json::from_str(include_str!(
        "../../../../../../../plugins/grok/provider.json"
    ))
    .unwrap();
    let package = build_package(source.compile().unwrap()).unwrap();
    let manifest: PluginManifest = serde_json::from_str(include_str!(
        "../../../../../../../plugins/grok/plugin.json"
    ))
    .unwrap();
    let component_release = manifest.component_release.clone();
    let plugin_package = PluginPackage::new(
        manifest,
        component_release.clone(),
        PluginPayload::AgentProvider(Box::new(package.clone())),
    )
    .unwrap();
    let bytes = plugin_package.canonical_bytes().unwrap();
    let mut release = PluginRelease {
        release_schema: HOST_RELEASE_SCHEMA_VERSION,
        plugin_id: package.manifest.id.clone(),
        plugin_version: package.manifest.version.clone(),
        plugin_kind: cowboy_plugin_sdk::PluginKind::AgentProvider,
        package_digest: PluginPackage::artifact_digest(&bytes),
        artifact_digest: String::new(),
        artifact_url: "https://example.invalid/grok.cowboy-plugin".to_owned(),
        publisher: package.manifest.publisher.clone(),
        contract_fingerprint: plugin_package.contract_fingerprint.clone(),
        component_release,
        host_bundle_digest: None,
        signature: String::new(),
        supported_platforms: package
            .manifest
            .runtime
            .platforms
            .iter()
            .map(|payload| PlatformTarget {
                os: payload.os.clone(),
                architecture: payload.architecture.clone(),
            })
            .collect(),
        runtime_artifacts: package
            .manifest
            .runtime
            .platforms
            .iter()
            .map(|payload| PluginRuntimeArtifacts {
                os: payload.os.clone(),
                architecture: payload.architecture.clone(),
                components: payload
                    .private_components
                    .iter()
                    .map(|requirement| cowboy_plugin_sdk::ReleasedPluginComponent {
                        kind: match requirement.kind {
                            cowboy_provider_sdk::PrivateComponentKind::ProviderCli => {
                                PluginComponentKind::AgentCli
                            }
                            cowboy_provider_sdk::PrivateComponentKind::ProviderAdapter => {
                                PluginComponentKind::AgentAdapter
                            }
                            cowboy_provider_sdk::PrivateComponentKind::ProviderGateway => {
                                PluginComponentKind::AgentGateway
                            }
                            cowboy_provider_sdk::PrivateComponentKind::AcpRuntime => {
                                PluginComponentKind::AcpRuntime
                            }
                        },
                        slot: requirement.slot.clone(),
                        dependency: requirement.dependency.clone(),
                        version: package.manifest.runtime.dependencies[0].version.clone(),
                        command: requirement.command.clone(),
                        artifact_url: format!("http://{address}/runtime"),
                        artifact_digest: script_digest.clone(),
                        artifact_format: PluginArtifactFormat::Raw,
                        entrypoint: None,
                        probe: PluginArtifactProbe {
                            args: vec!["--version".to_owned()],
                            timeout_ms: 1_000,
                        },
                    })
                    .collect(),
            })
            .collect(),
    };
    let collector_argv = r#"["@plugin-js","run","--allow-env=COWBOY_PLUGIN_COMMAND_GROK,HOME","--allow-run=${ENV:COWBOY_PLUGIN_COMMAND_GROK}","${PLUGIN_DIR}/collector/index.js"]"#;
    let host_bundle = PluginHostBundle {
        schema: crate::plugin_host_bundle::HOST_BUNDLE_SCHEMA.to_owned(),
        plugin_id: package.manifest.id.clone(),
        plugin_version: package.manifest.version.clone(),
        package_digest: release.package_digest.clone(),
        files: BTreeMap::from([
            (
                "host.json".to_owned(),
                format!(
                    r#"{{"schema_version":1,"adapter_slot":"grok","usage":{{"account":"fixture","collector":"command","collector_argv":{collector_argv},"reset_argv":{collector_argv}}}}}"#
                ),
            ),
            ("collector/index.js".to_owned(), COLLECTOR.to_owned()),
            (
                crate::machine_protocol::portable_usage::REFRESH_FREE_DECLARATION.to_owned(),
                declaration.to_owned(),
            ),
        ]),
    };
    host_bundle.validate().unwrap();
    let host_bundle_bytes = serde_json::to_vec(&host_bundle).unwrap();
    release.host_bundle_digest = Some(format!(
        "sha256:{:x}",
        Sha256::digest(host_bundle_bytes.as_slice())
    ));
    release.artifact_digest = release.computed_artifact_digest().unwrap();
    let root = tempfile::tempdir().unwrap();
    let publisher =
        crate::machine_auth::MachineIdentity::load_or_create(&root.path().join("publisher"))
            .unwrap();
    release.signature = publisher
        .sign_namespaced(
            cowboy_plugin_sdk::PLUGIN_RELEASE_SIGNATURE_NAMESPACE,
            &release.proof(),
        )
        .unwrap();
    let desired = DesiredPlugin {
        release: release.clone(),
        package_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
        publisher_public_key: publisher.public_key().to_owned(),
        host_bundle_base64: Some(
            base64::engine::general_purpose::STANDARD.encode(&host_bundle_bytes),
        ),
    };
    let store = MachinePluginStore::new(
        &root.path().join("machine"),
        Platform::Linux,
        "x86_64".to_owned(),
    )
    .unwrap();
    let worker = root.path().join("accepting-worker");
    super::super::super::super::atomic_write(&worker, b"#!/bin/sh\nexit 0\n", 0o700).unwrap();
    store.set_worker_command(worker);
    store.install(&desired).await.unwrap();
    let signer =
        crate::machine_auth::MachineIdentity::load_or_create(&root.path().join("service")).unwrap();
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let scoped = store.for_account(&account).unwrap();
    let bundle = PortableCredentialBundle {
        portable_schema: package.manifest.authentication.portable_schema.clone(),
        method_id: "api-key".to_owned(),
        values: BTreeMap::from([(
            "api_key".to_owned(),
            base64::engine::general_purpose::STANDARD.encode(b"fixture-api-key"),
        )]),
    };
    let sealed = seal_auth_for_test(&scoped, &package, &signer, 1, &bundle);
    scoped.apply_auth(&sealed).await.unwrap();
    Fixture {
        _root: root,
        store,
        scoped,
        account,
        version: release.plugin_version,
        digest: release.artifact_digest,
        package,
        signer,
    }
}

impl Fixture {
    fn request(&self, model: &str) -> PortableTranslationRequest {
        PortableTranslationRequest {
            account_id: self.account.clone(),
            plugin_id: "grok".into(),
            plugin_version: self.version.clone(),
            generation_digest: self.digest.clone(),
            auth_generation: 1,
            model: model.into(),
            effort: "low".into(),
            target_lang: "zh-CN".into(),
            prompt_version: "v1".into(),
            blocks: vec![PortableTranslationBlock {
                id: "b0".into(),
                en_markdown: "The adapter MUST NOT write.".into(),
            }],
            expires_at_ms: super::super::super::unix_ms() + 100_000,
        }
    }

    fn copies(&self) -> Vec<PathBuf> {
        fs::read_dir(self.scoped.auth_provider_root("grok").join(PRIVATE_HOMES))
            .map_or_default(|entries| entries.flatten().map(|entry| entry.path()).collect())
    }

    /// The PID a sleeping collector recorded in its private copy.
    async fn running_pid(&self) -> i32 {
        for _ in 0..200 {
            for copy in self.copies() {
                if let Ok(pid) = fs::read_to_string(copy.join("home/collector.pid")) {
                    return pid.trim().parse().unwrap();
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the collector never started");
    }

    fn wipe(&self, generation: u64) -> SealedProviderAuth {
        let bundle = PortableCredentialBundle {
            portable_schema: self.package.manifest.authentication.portable_schema.clone(),
            method_id: "api-key".to_owned(),
            values: BTreeMap::new(),
        };
        let mut wipe = seal_auth_for_test(
            &self.scoped,
            &self.package,
            &self.signer,
            generation,
            &bundle,
        );
        wipe.action = ProviderAuthAction::Wipe;
        wipe.signature = self
            .signer
            .sign_namespaced(
                crate::machine_auth::PROVIDER_AUTH_SIGNATURE_NAMESPACE,
                &wipe.proof(),
            )
            .unwrap();
        wipe
    }
}

fn invocation(request: PortableTranslationRequest) -> PortableTranslationInvocation {
    PortableTranslationInvocation::new(request, Arc::new(AtomicBool::new(true)))
}

/// The process is gone (or only an unreaped zombie of its killed group).
async fn exited(pid: i32) -> bool {
    for _ in 0..100 {
        match fs::read_to_string(format!("/proc/{pid}/stat")) {
            Err(_) => return true,
            Ok(stat)
                if stat
                    .rsplit(')')
                    .next()
                    .is_some_and(|rest| rest.trim_start().starts_with('Z')) =>
            {
                return true;
            }
            Ok(_) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    }
    false
}

#[tokio::test]
async fn translation_runs_on_a_private_copy_without_refresh_and_removes_it() {
    let fixture = fixture(TRANSLATING).await;
    let reply = fixture
        .store
        .translate_portable_blocks(invocation(fixture.request("gpt-6-luna")))
        .await
        .unwrap();
    // Only the bounded reply leaves: no home, no extra field.
    assert_eq!(
        reply,
        serde_json::json!({
            "translations": {"b0": "ZH The adapter MUST NOT write. translate|false|true"},
            "tokens_used": 11,
        })
    );
    assert!(fixture.copies().is_empty(), "the private copy is removed");
    // The session home was never used and the replica is unchanged.
    assert_eq!(
        fixture
            .scoped
            .latest_auth_envelope("grok")
            .unwrap()
            .unwrap()
            .auth_generation,
        1
    );
}

#[tokio::test]
async fn translation_refuses_before_starting_what_it_cannot_admit() {
    let fixture = fixture(TRANSLATING).await;
    let mut wrong_release = fixture.request("gpt-6-luna");
    wrong_release.generation_digest = format!("sha256:{}", "cd".repeat(32));
    let mut advancing = fixture.request("gpt-6-luna");
    advancing.auth_generation = 2;
    let mut expired = fixture.request("gpt-6-luna");
    expired.expires_at_ms = 1;
    let mut oversized = fixture.request("gpt-6-luna");
    oversized.blocks[0].en_markdown =
        "x".repeat(crate::machine_protocol::portable_usage::MAX_TRANSLATION_SOURCE_BYTES + 1);
    let mut default_account = fixture.request("gpt-6-luna");
    default_account.account_id = ProviderAccountId::default();
    for (request, code) in [
        (wrong_release, "portable_usage_collector_unavailable"),
        (advancing, "portable_usage_replica_pending"),
        (expired, "portable_usage_busy"),
        (oversized, "portable_translation_failed"),
        (default_account, "portable_usage_account_required"),
    ] {
        let failure = fixture
            .store
            .translate_portable_blocks(invocation(request))
            .await
            .unwrap_err();
        assert!(!failure.started, "{code}");
        assert_eq!(failure.error.to_string(), code);
    }
    assert!(fixture.copies().is_empty());
}

#[tokio::test]
async fn a_release_without_the_translation_declaration_never_translates() {
    let fixture = fixture(USAGE_ONLY).await;
    let failure = fixture
        .store
        .translate_portable_blocks(invocation(fixture.request("gpt-6-luna")))
        .await
        .unwrap_err();
    assert!(!failure.started);
    assert_eq!(
        failure.error.to_string(),
        "portable_translation_unsupported"
    );
    assert!(fixture.copies().is_empty());
}

#[tokio::test]
async fn a_held_credential_guard_refuses_account_busy_within_two_seconds() {
    let fixture = fixture(TRANSLATING).await;
    let _held = fixture.scoped.native_observation_guard().await;
    let started = Instant::now();
    let failure = fixture
        .store
        .translate_portable_blocks(invocation(fixture.request("gpt-6-luna")))
        .await
        .unwrap_err();
    assert_eq!(failure.error.to_string(), "account_busy");
    assert!(!failure.started);
    assert!(started.elapsed() < GUARD_WAIT + Duration::from_secs(1));
}

#[tokio::test]
async fn one_translation_per_account_and_the_guard_is_free_during_the_turn() {
    let fixture = fixture(TRANSLATING).await;
    let mut first = Box::pin(
        fixture
            .store
            .translate_portable_blocks(invocation(fixture.request("sleep"))),
    );
    let pid = tokio::select! {
        pid = fixture.running_pid() => pid,
        _ = &mut first => panic!("the sleeping translation returned"),
    };
    // The account's credential guard is not held across the model turn.
    assert!(
        tokio::time::timeout(
            Duration::from_millis(500),
            fixture.scoped.native_observation_guard()
        )
        .await
        .is_ok()
    );
    let second = fixture
        .store
        .translate_portable_blocks(invocation(fixture.request("gpt-6-luna")))
        .await
        .unwrap_err();
    assert_eq!(second.error.to_string(), "account_busy");
    assert!(!second.started);
    // Another account's slot is independent of this one.
    let other: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    assert!(
        fixture
            .store
            .translation_slots
            .account(&other)
            .try_lock_owned()
            .is_ok()
    );
    drop(first);
    assert!(exited(pid).await, "dropping the run kills the collector");
}

#[tokio::test]
async fn a_wipe_during_a_turn_kills_the_collector_and_drains_the_slot_first() {
    let fixture = fixture(TRANSLATING).await;
    let running = {
        let store = fixture.store.clone();
        let invocation = invocation(fixture.request("sleep"));
        tokio::spawn(async move { store.translate_portable_blocks(invocation).await })
    };
    let pid = fixture.running_pid().await;
    fixture.scoped.apply_auth(&fixture.wipe(2)).await.unwrap();
    // Before the wipe's receipt: the collector exited, the copy is gone and
    // the translation reported its cancellation.
    assert!(exited(pid).await);
    let failure = running.await.unwrap().unwrap_err();
    assert_eq!(failure.error.to_string(), "portable_translation_cancelled");
    assert!(fixture.copies().is_empty());
}

#[tokio::test]
async fn a_fence_or_removal_drain_kills_the_collector_and_holds_the_slot() {
    let fixture = fixture(TRANSLATING).await;
    let running = {
        let store = fixture.store.clone();
        let invocation = invocation(fixture.request("sleep"));
        tokio::spawn(async move { store.translate_portable_blocks(invocation).await })
    };
    let pid = fixture.running_pid().await;
    let slot = fixture
        .store
        .cancel_and_drain_translation(&fixture.account)
        .await
        .unwrap();
    assert!(exited(pid).await);
    assert!(fixture.copies().is_empty());
    assert_eq!(
        running.await.unwrap().unwrap_err().error.to_string(),
        "portable_translation_cancelled"
    );
    // While the drain's slot is held no translation starts.
    let refused = fixture
        .store
        .translate_portable_blocks(invocation(fixture.request("gpt-6-luna")))
        .await
        .unwrap_err();
    assert_eq!(refused.error.to_string(), "account_busy");
    drop(slot);
    fixture
        .store
        .translate_portable_blocks(invocation(fixture.request("gpt-6-luna")))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_drain_that_cannot_take_the_slot_fails_closed() {
    let store_root = tempfile::tempdir().unwrap();
    let store =
        MachinePluginStore::new(store_root.path(), Platform::Linux, "x86_64".into()).unwrap();
    let account: ProviderAccountId = "11111111-1111-4111-8111-111111111111".parse().unwrap();
    // A slot holder that ignores cancellation (a stuck teardown).
    let _stuck = store
        .translation_slots
        .account(&account)
        .try_lock_owned()
        .unwrap();
    tokio::time::pause();
    let error = store
        .cancel_and_drain_translation(&account)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("did not exit"));
}

#[tokio::test]
async fn the_turn_has_its_own_command_timeout() {
    // Usage and resets keep the 12 s Plugin bound; a translation turn has 90 s.
    assert_eq!(TRANSLATION_COMMAND_TIMEOUT, Duration::from_secs(90));
    assert!(TRANSLATION_COMMAND_TIMEOUT > crate::plugin_process::PLUGIN_COMMAND_TIMEOUT);
    assert_eq!(
        PortableTranslationInvocation::new(
            serde_json::from_value(serde_json::json!({
                "account_id": "11111111-1111-4111-8111-111111111111", "plugin_id": "grok",
                "plugin_version": "1", "generation_digest": "sha256:x", "auth_generation": 1,
                "model": "m", "effort": "low", "target_lang": "zh-CN", "prompt_version": "v1",
                "blocks": [], "expires_at_ms": 1,
            }))
            .unwrap(),
            Arc::new(AtomicBool::new(true)),
        )
        .command_timeout,
        TRANSLATION_COMMAND_TIMEOUT
    );
    // The bound is the admission's: a shorter one stops the turn.
    let fixture = fixture(TRANSLATING).await;
    let failure = fixture
        .store
        .translate_portable_blocks(
            invocation(fixture.request("sleep")).with_command_timeout(Duration::from_secs(1)),
        )
        .await
        .unwrap_err();
    assert!(failure.started);
    assert_eq!(
        failure.error.to_string(),
        "portable_usage_temporarily_unavailable"
    );
    assert!(fixture.copies().is_empty());
}

/// A live process of the given ID (a zombie has exited).
fn live(pid: i32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        !stat
            .rsplit_once(')')
            .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z'))
    })
}

#[tokio::test]
async fn a_drain_returns_only_after_a_sigterm_ignoring_descendant_is_gone() {
    let fixture = fixture(TRANSLATING).await;
    let running = {
        let store = fixture.store.clone();
        let invocation = invocation(fixture.request("sleep-orphan"));
        tokio::spawn(async move { store.translate_portable_blocks(invocation).await })
    };
    let collector = fixture.running_pid().await;
    let mut orphan = None;
    for _ in 0..200 {
        orphan = fixture.copies().iter().find_map(|copy| {
            fs::read_to_string(copy.join("home/orphan.pid"))
                .ok()
                .and_then(|pid| pid.trim().parse::<i32>().ok())
        });
        if orphan.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let orphan = orphan.expect("the descendant never started");
    assert!(live(orphan));
    let slot = fixture
        .store
        .cancel_and_drain_translation(&fixture.account)
        .await
        .unwrap();
    // Checked once, without waiting: the drain itself confirmed both.
    assert!(!live(orphan), "the descendant outlived the drain");
    assert!(!live(collector), "the collector outlived the drain");
    assert!(
        fixture.copies().is_empty(),
        "the private copy outlived the drain"
    );
    drop(slot);
    assert_eq!(
        running.await.unwrap().unwrap_err().error.to_string(),
        "portable_translation_cancelled"
    );
}

#[tokio::test]
async fn a_private_copy_that_cannot_be_removed_fails_the_drain_closed() {
    use std::os::unix::fs::PermissionsExt as _;
    if rustix::process::geteuid().is_root() {
        return; // Directory modes do not bind root.
    }
    let fixture = fixture(TRANSLATING).await;
    let running = {
        let store = fixture.store.clone();
        let invocation = invocation(fixture.request("sleep-locked"));
        tokio::spawn(async move { store.translate_portable_blocks(invocation).await })
    };
    let collector = fixture.running_pid().await;
    let locked = fixture.copies()[0].join("home/locked");
    for _ in 0..200 {
        if fs::metadata(&locked).is_ok_and(|meta| meta.permissions().mode() & 0o200 == 0) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // The collector is killed, but its copy remains: the drain fails closed
    // and no translation can start meanwhile.
    let refused = fixture
        .store
        .cancel_and_drain_translation_within(&fixture.account, Duration::from_secs(3))
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("did not exit"), "{refused:#}");
    assert!(!live(collector));
    assert_eq!(fixture.copies().len(), 1);
    assert_eq!(
        running.await.unwrap().unwrap_err().error.to_string(),
        "portable_translation_cancelled"
    );
    let busy = fixture
        .store
        .translate_portable_blocks(invocation(fixture.request("gpt-6-luna")))
        .await
        .unwrap_err();
    assert_eq!(busy.error.to_string(), "account_busy");
    // The group was settled (and its pin consumed) before the copy failed:
    // retrying the copy's removal never probes or signals that group ID.
    let tracker = fixture.store.last_translation.lock().clone().unwrap();
    assert!(!tracker.has_unsettled_group());
    // Once the copy can be removed, the held slot is released.
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    let slot = fixture
        .store
        .cancel_and_drain_translation(&fixture.account)
        .await
        .unwrap();
    assert!(fixture.copies().is_empty());
    drop(slot);
}

/// Cancelling while the run waits for the lifecycle lock (held here by an
/// unrelated Plugin operation) ends it at once: nothing is staged or
/// started, and the drain does not wait for the lock.
#[tokio::test]
async fn a_cancel_does_not_wait_for_an_unrelated_lifecycle_holder() {
    let fixture = fixture(TRANSLATING).await;
    let held = fixture.store.lifecycle.lock().await;
    let running = {
        let store = fixture.store.clone();
        let invocation = invocation(fixture.request("sleep"));
        tokio::spawn(async move { store.translate_portable_blocks(invocation).await })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    let started = Instant::now();
    let slot = fixture
        .store
        .cancel_and_drain_translation(&fixture.account)
        .await
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(5));
    let failure = running.await.unwrap().unwrap_err();
    assert_eq!(failure.error.to_string(), "portable_translation_cancelled");
    assert!(!failure.started);
    assert!(fixture.copies().is_empty());
    drop(slot);
    drop(held);
}

/// A serialized (contained) account never translates: its runs belong to
/// its account unit, which this path does not own.
#[tokio::test]
async fn a_serialized_account_is_refused_before_starting() {
    let fixture = fixture(TRANSLATING).await;
    fixture
        .store
        .admissions
        .mark_serialized_for_test("grok", &fixture.account);
    let failure = fixture
        .store
        .translate_portable_blocks(invocation(fixture.request("gpt-6-luna")))
        .await
        .unwrap_err();
    assert!(!failure.started);
    assert_eq!(
        failure.error.to_string(),
        "portable_translation_unsupported"
    );
    assert!(fixture.copies().is_empty());
}

/// A pin whose leader was reaped elsewhere (the group ID is no longer ours).
fn lost_pin() -> crate::plugin_process::GroupPin {
    let mut command = tokio::process::Command::new("sh");
    command.args(["-c", "exit 0"]).process_group(0);
    let child = command.spawn().unwrap();
    let pid = rustix::process::Pid::from_raw(i32::try_from(child.id().unwrap()).unwrap()).unwrap();
    rustix::process::waitpid(Some(pid), rustix::process::WaitOptions::empty()).unwrap();
    crate::plugin_process::GroupPin::adopt(child).unwrap()
}

#[tokio::test]
async fn a_lost_group_is_never_retried_and_the_copy_is_still_removed() {
    let root = tempfile::tempdir().unwrap();
    let store = MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".into()).unwrap();
    let (_tx, rx) = tokio::sync::watch::channel(0_u64);
    let tracker = RunTracker::new(rx);
    tracker.keep_unsettled(lost_pin());
    let copy = root.path().join("private-copy");
    fs::create_dir_all(copy.join("home")).unwrap();
    tracker.record_private(&copy);
    store.settle_translation(&tracker).await.unwrap();
    assert!(
        !tracker.has_unsettled_group(),
        "a lost group is not kept for retry"
    );
    assert!(!copy.exists(), "the private copy is still removed");
}

#[tokio::test]
async fn a_fenced_account_controlled_account_never_translates() {
    use crate::provider_account::{AccountFenceAction, AccountFenceRequest};
    let root = tempfile::tempdir().unwrap();
    let store = MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".into()).unwrap();
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    assert!(!store.translation_fenced(&account, "claude-code"));
    store
        .account_sandbox_fence(&AccountFenceRequest {
            operation_id: "fence-translation".into(),
            provider_id: "claude-code".into(),
            account_id: account.clone(),
            action: AccountFenceAction::Stop,
            revision: Some(1),
        })
        .unwrap();
    assert!(store.translation_fenced(&account, "claude-code"));
    // Providers without account controls are never fenced.
    assert!(!store.translation_fenced(&account, "codex"));
    let mut request: PortableTranslationRequest = serde_json::from_value(serde_json::json!({
        "account_id": account.as_str(), "plugin_id": "claude-code", "plugin_version": "1",
        "generation_digest": "sha256:x", "auth_generation": 1, "model": "m", "effort": "low",
        "target_lang": "zh-CN", "prompt_version": "v1",
        "blocks": [{"id": "b0", "en_markdown": "x"}],
        "expires_at_ms": super::super::super::unix_ms() + 60_000,
    }))
    .unwrap();
    request.account_id = account;
    let failure = store
        .translate_portable_blocks(invocation(request))
        .await
        .unwrap_err();
    assert!(!failure.started);
    assert_eq!(failure.error.to_string(), "portable_usage_account_required");
}

/// The post-run observation fence waits for the lifecycle lock; a cancelled
/// translation stops waiting at once, every other caller waits as before.
#[tokio::test]
async fn the_observation_fence_stops_waiting_when_a_translation_is_cancelled() {
    let root = tempfile::tempdir().unwrap();
    let store = MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".into()).unwrap();
    let held = store.lifecycle.lock().await;
    let (tx, rx) = tokio::sync::watch::channel(0_u64);
    let mut admission = HostAdmission::new(Arc::new(AtomicBool::new(true)));
    admission.tracker = Some(Arc::new(RunTracker::new(rx)));
    // Not cancelled: it waits for the holder.
    assert!(
        tokio::time::timeout(
            Duration::from_millis(200),
            store.validate_host_observation_async(
                "grok",
                "sha256:x",
                Some(1),
                None,
                Some(&admission)
            )
        )
        .await
        .is_err()
    );
    // Without a translation admission it waits as before.
    assert!(
        tokio::time::timeout(
            Duration::from_millis(200),
            store.validate_host_observation_async("grok", "sha256:x", Some(1), None, None)
        )
        .await
        .is_err()
    );
    // Cancelled while waiting: it returns at once, without the lock.
    let waiting =
        store.validate_host_observation_async("grok", "sha256:x", Some(1), None, Some(&admission));
    tokio::pin!(waiting);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut waiting)
            .await
            .is_err()
    );
    tx.send_modify(|generation| *generation += 1);
    let failure = tokio::time::timeout(Duration::from_secs(2), waiting)
        .await
        .expect("a cancelled fence stops waiting")
        .unwrap_err();
    assert_eq!(failure.error.to_string(), "portable_translation_cancelled");
    // Already cancelled: refused before waiting.
    let failure = tokio::time::timeout(
        Duration::from_secs(2),
        store.validate_host_observation_async("grok", "sha256:x", Some(1), None, Some(&admission)),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert_eq!(failure.error.to_string(), "portable_translation_cancelled");
    drop(held);
}
