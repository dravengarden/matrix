use super::machine::{batch_result, error_for, with_failover};
use super::prompt::parse_translations_json;
use super::route::RouteIdentity;
use super::service::{
    BlockInput, BlockStatus, CodexDispatch, FlightScope, TranslateError, TranslationCoordinator,
    UpstreamBatchResult, UpstreamBoxFuture, UpstreamJob, UpstreamTranslator, codex_account_bucket,
};
use super::validator::{ValidationOutcome, verify_translation};
use crate::store::Store;
use crate::store::preferences::DocTranslationPreferences;
use crate::usage::portable::TranslationFailure;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::Notify;

struct StubTranslator {
    calls: AtomicUsize,
    delay: Option<Arc<Notify>>,
    outputs: HashMap<String, String>,
    tokens: i64,
}

impl UpstreamTranslator for StubTranslator {
    fn translate(&self, job: UpstreamJob) -> UpstreamBoxFuture {
        let blocks = job.blocks;
        self.calls.fetch_add(1, Ordering::SeqCst);
        let delay = self.delay.clone();
        let outputs = self.outputs.clone();
        let tokens = self.tokens;
        Box::pin(async move {
            if let Some(notify) = delay {
                notify.notified().await;
            }
            let mut map = HashMap::new();
            for block in blocks {
                if let Some(val) = outputs.get(&block.id) {
                    map.insert(block.id, val.clone());
                }
            }
            Ok(UpstreamBatchResult {
                translations: map,
                tokens_used: tokens,
                machine_id: None,
            })
        })
    }
}

fn api_scope(owner: &str) -> FlightScope {
    FlightScope::api(
        owner,
        &RouteIdentity::from_preferences(&DocTranslationPreferences::default()),
    )
}

fn codex_scope(owner: &str, account: &str, codex: Option<Arc<dyn CodexDispatch>>) -> FlightScope {
    FlightScope {
        owner: owner.to_owned(),
        account_id: Some(account.to_owned()),
        account_label: Some(format!("label {account}")),
        machine: "auto".to_owned(),
        bucket: codex_account_bucket(account),
        refusal: None,
        codex,
    }
}

fn block(id: &str, en: &str) -> BlockInput {
    BlockInput {
        id: id.to_owned(),
        block_hash: format!("h-{id}"),
        en_markdown: en.to_owned(),
    }
}

#[test]
fn validator_catches_inverted_rfc2119_and_mismatched_ids() {
    let en = "The adapter MUST NOT mutate `auth.json` for req-a1b2c3 (see https://example.com/spec).\n- Verified-by: `test:auth::no_refresh`";
    let bad_rfc = "适配器必须修改 `auth.json` 以满足 req-a1b2c3（见 https://example.com/spec）。\n- Verified-by: `test:auth::no_refresh`";
    assert!(matches!(
        verify_translation(en, bad_rfc),
        ValidationOutcome::Unverified(msg) if msg.contains("RFC 2119")
    ));

    let good = "适配器 MUST NOT 修改 `auth.json`（针对 req-a1b2c3，见 https://example.com/spec）。\n- Verified-by: `test:auth::no_refresh`";
    assert_eq!(verify_translation(en, good), ValidationOutcome::Verified);

    let bad_code = "适配器 MUST NOT 修改 `other.json`（针对 req-a1b2c3，见 https://example.com/spec）。\n- Verified-by: `test:auth::no_refresh`";
    assert!(matches!(
        verify_translation(en, bad_code),
        ValidationOutcome::Unverified(msg) if msg.contains("inline code")
    ));
}

#[test]
fn validator_accepts_a_rewrapped_code_span_and_keyword() {
    let en = "Run `nix develop -c\n  just verify` first. It MUST\n  NOT be skipped.";
    let zh = "先运行 `nix develop -c just verify`。它 MUST NOT 被跳过。";
    assert_eq!(verify_translation(en, zh), ValidationOutcome::Verified);
    // Only a line wrap is equivalent; other text still has to match exactly.
    let changed = "先运行 `nix develop -c  just verify`。它 MUST NOT 被跳过。";
    assert!(matches!(
        verify_translation(en, changed),
        ValidationOutcome::Unverified(msg) if msg.contains("inline code")
    ));
    let inverted = "先运行 `nix develop -c just verify`。它 MUST 被跳过。";
    assert!(matches!(
        verify_translation(en, inverted),
        ValidationOutcome::Unverified(msg) if msg.contains("RFC 2119")
    ));
}

#[tokio::test]
async fn a_cache_only_lookup_returns_hits_and_calls_no_provider() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let stub = Arc::new(StubTranslator {
        calls: AtomicUsize::new(0),
        delay: None,
        outputs: HashMap::from([("b0".to_owned(), "已缓存。".to_owned())]),
        tokens: 1,
    });
    let coordinator = Arc::new(TranslationCoordinator::with_upstream(stub.clone()));
    let route = RouteIdentity::from_preferences(&DocTranslationPreferences::default());
    coordinator
        .translate_blocks(
            Some(store.clone()),
            route.clone(),
            api_scope("owner"),
            "zh-CN".to_owned(),
            vec![block("b0", "Cached.")],
            2,
            10_000,
        )
        .await;
    let hits = super::service::cached_results(
        Some(&store),
        &route,
        "zh-CN",
        &[block("miss", "Not cached."), block("moved", "Cached.")],
    )
    .await;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, "moved");
    assert_eq!(hits[0].block_hash, "h-moved");
    assert_eq!(hits[0].status, BlockStatus::Verified);
    assert!(hits[0].cached);
    assert_eq!(stub.calls.load(Ordering::SeqCst), 1);
    assert!(
        super::service::cached_results(None, &route, "zh-CN", &[block("b0", "Cached.")])
            .await
            .is_empty()
    );
}

#[test]
fn route_hash_isolates_same_model_across_endpoints() {
    let codex_prefs = DocTranslationPreferences {
        reasoning_effort: "none".to_owned(),
        ..DocTranslationPreferences::default()
    };
    let codex_route = RouteIdentity::from_preferences(&codex_prefs);
    // Codex subscription normalizes "none" -> "low" per probe gate.
    assert_eq!(codex_route.reasoning_effort, "low");

    let custom_prefs = DocTranslationPreferences {
        provider: "openai-compatible".to_owned(),
        model: "gpt-6-luna".to_owned(),
        reasoning_effort: "low".to_owned(),
        base_url: Some("https://proxy.example.invalid/v1".to_owned()),
        ..DocTranslationPreferences::default()
    };
    let custom_route = RouteIdentity::from_preferences(&custom_prefs);
    assert_ne!(codex_route.route_hash(), custom_route.route_hash());
    assert_ne!(
        codex_route.cache_key("hello", "zh-CN"),
        custom_route.cache_key("hello", "zh-CN")
    );
}

/// The Controller reads no Provider credential file: no translation module
/// names one, and the Codex route only dispatches to a Machine.
#[test]
fn no_translation_code_path_reads_a_credential_file() {
    for (name, source) in [
        ("doc_translation.rs", include_str!("../doc_translation.rs")),
        ("service.rs", include_str!("service.rs")),
        ("machine.rs", include_str!("machine.rs")),
        ("route.rs", include_str!("route.rs")),
        ("prompt.rs", include_str!("prompt.rs")),
        ("openai_compat.rs", include_str!("openai_compat.rs")),
        ("validator.rs", include_str!("validator.rs")),
    ] {
        for needle in [
            "auth.json",
            "CODEX_HOME",
            "/.codex",
            "app-server",
            "Command::new",
        ] {
            assert!(!source.contains(needle), "{name} mentions {needle}");
        }
    }
}

#[tokio::test]
async fn the_codex_route_never_runs_without_a_machine_dispatch() {
    let route = RouteIdentity::from_preferences(&DocTranslationPreferences::default());
    let result = super::service::LiveUpstreamTranslator
        .translate(UpstreamJob {
            route,
            target_lang: "zh-CN".to_owned(),
            blocks: vec![block("b0", "x")],
            codex: None,
        })
        .await;
    assert_eq!(result.unwrap_err(), TranslateError::AccountUnavailable);
}

/// A Codex dispatch stub: what a Machine returned for each block.
struct StubMachine {
    calls: AtomicUsize,
    gate: Option<Arc<Notify>>,
    reply: Result<serde_json::Value, TranslateError>,
}

impl CodexDispatch for StubMachine {
    fn translate(
        &self,
        _route: &RouteIdentity,
        _target_lang: &str,
        _blocks: Vec<BlockInput>,
    ) -> UpstreamBoxFuture {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let gate = self.gate.clone();
        let reply = self.reply.clone();
        Box::pin(async move {
            if let Some(gate) = gate {
                gate.notified().await;
            }
            batch_result(&reply?, "ovh")
        })
    }
}

#[tokio::test]
async fn a_machine_translation_still_passes_the_validator_and_records_its_machine() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let machine = Arc::new(StubMachine {
        calls: AtomicUsize::new(0),
        gate: None,
        reply: Ok(json!({
            "translations": {"b_ok": "客户端 MUST 保持只读。", "b_bad": "客户端必须写入。"},
            "tokens_used": 77,
        })),
    });
    let coordinator = Arc::new(TranslationCoordinator::default());
    let route = RouteIdentity::from_preferences(&DocTranslationPreferences::default());
    let response = coordinator
        .translate_blocks(
            Some(store.clone()),
            route,
            codex_scope("owner", "acct-a", Some(machine.clone())),
            "zh-CN".to_owned(),
            vec![
                block("b_ok", "Client MUST remain read-only."),
                block("b_bad", "Client MUST NOT write."),
            ],
            2,
            10_000,
        )
        .await;
    assert_eq!(response.results[0].status, BlockStatus::Verified);
    // A Machine-produced translation is untrusted input.
    assert_eq!(response.results[1].status, BlockStatus::Unverified);
    assert_eq!(
        store
            .doc_translation_cache_stats()
            .await
            .unwrap()
            .total_rows,
        1
    );
    assert_eq!(response.account_label.as_deref(), Some("label acct-a"));
    // The budget is the account's, and the Machine of the last batch is kept.
    assert_eq!(coordinator.daily_tokens_used("codex:account:acct-a"), 77);
    assert_eq!(coordinator.daily_tokens_used("codex:account:acct-b"), 0);
    assert_eq!(
        coordinator.last_machine("codex:account:acct-a").as_deref(),
        Some("ovh")
    );
}

#[tokio::test]
async fn in_flight_sharing_never_crosses_owner_or_account() {
    let gate = Arc::new(Notify::new());
    let machine = Arc::new(StubMachine {
        calls: AtomicUsize::new(0),
        gate: Some(Arc::clone(&gate)),
        reply: Err(TranslateError::SignInRequired("Pika".to_owned())),
    });
    let coordinator = Arc::new(TranslationCoordinator::default());
    let route = RouteIdentity::from_preferences(&DocTranslationPreferences::default());
    let run = |scope: FlightScope| {
        let coordinator = Arc::clone(&coordinator);
        let route = route.clone();
        tokio::spawn(async move {
            coordinator
                .translate_blocks(
                    None,
                    route,
                    scope,
                    "zh-CN".to_owned(),
                    vec![block("b0", "Same source.")],
                    8,
                    10_000,
                )
                .await
        })
    };
    let dispatch: Arc<dyn CodexDispatch> = machine.clone();
    let first = run(codex_scope(
        "owner-1",
        "acct-a",
        Some(Arc::clone(&dispatch)),
    ));
    tokio::task::yield_now().await;
    let shared = run(codex_scope(
        "owner-1",
        "acct-a",
        Some(Arc::clone(&dispatch)),
    ));
    let other_owner = run(codex_scope(
        "owner-2",
        "acct-a",
        Some(Arc::clone(&dispatch)),
    ));
    let other_account = run(codex_scope(
        "owner-1",
        "acct-b",
        Some(Arc::clone(&dispatch)),
    ));
    let mut pinned = codex_scope("owner-1", "acct-a", Some(Arc::clone(&dispatch)));
    pinned.machine = "hawk".to_owned();
    let other_machine = run(pinned);
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    // The identical request joined; each other owner, account or Machine
    // choice dispatched its own batch.
    assert_eq!(machine.calls.load(Ordering::SeqCst), 4);
    gate.notify_waiters();
    for task in [first, shared, other_owner, other_account, other_machine] {
        let response = task.await.unwrap();
        assert_eq!(response.results[0].status, BlockStatus::Failed);
        assert_eq!(
            response.results[0].failure_code.as_deref(),
            Some("sign_in_required")
        );
        assert_eq!(
            response.degraded_reason.as_deref(),
            Some("sign_in_required")
        );
        assert!(response.degraded_message.unwrap().contains("Pika"));
    }
}

#[tokio::test]
async fn an_unresolved_account_fails_uncached_blocks_and_still_serves_the_cache() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let machine = Arc::new(StubMachine {
        calls: AtomicUsize::new(0),
        gate: None,
        reply: Ok(json!({"translations": {"b0": "已缓存。"}, "tokens_used": 1})),
    });
    let coordinator = Arc::new(TranslationCoordinator::default());
    let route = RouteIdentity::from_preferences(&DocTranslationPreferences::default());
    coordinator
        .translate_blocks(
            Some(store.clone()),
            route.clone(),
            codex_scope("owner", "acct-a", Some(machine.clone())),
            "zh-CN".to_owned(),
            vec![block("b0", "Cached.")],
            2,
            10_000,
        )
        .await;
    let mut refused = codex_scope("owner", "acct-a", None);
    refused.refusal = Some(TranslateError::AccountUnavailable);
    let response = coordinator
        .translate_blocks(
            Some(store),
            route,
            refused,
            "zh-CN".to_owned(),
            vec![block("b0", "Cached."), block("b1", "Not cached.")],
            2,
            10_000,
        )
        .await;
    assert!(response.results[0].cached);
    assert_eq!(response.results[1].status, BlockStatus::Failed);
    assert_eq!(
        response.results[1].failure_code.as_deref(),
        Some("account_unavailable")
    );
    assert_eq!(
        response.degraded_reason.as_deref(),
        Some("account_unavailable")
    );
    assert_eq!(machine.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn machine_refusals_map_to_closed_degraded_reasons() {
    assert_eq!(
        error_for("portable_usage_authentication_required", "Pika"),
        TranslateError::SignInRequired("Pika".to_owned())
    );
    assert!(
        error_for("portable_usage_authentication_required", "Pika")
            .message()
            .contains("Pika")
    );
    for (code, reason) in [
        ("account_blocked", "account_unavailable"),
        ("account_binding_changed", "account_unavailable"),
        ("machine_usage_update_required", "machine_update_required"),
        (
            "portable_translation_unsupported",
            "machine_update_required",
        ),
        ("portable_usage_machine_unavailable", "machine_unavailable"),
        ("runtime_not_allowed", "machine_not_allowed"),
    ] {
        assert_eq!(error_for(code, "x").degraded_code(), Some(reason), "{code}");
    }
    // A failed turn is a per-block reason, not a degraded route.
    let failed = error_for("portable_translation_failed", "x");
    assert_eq!(failed.degraded_code(), None);
    assert_eq!(failed.failure_code(), "upstream");
    // The retired code and its advice are gone.
    for err in [
        TranslateError::SignInRequired("x".into()),
        TranslateError::AccountUnavailable,
        TranslateError::MachineUpdateRequired,
        TranslateError::MachineUnavailable,
        TranslateError::MachineNotAllowed,
        TranslateError::MissingApiKey("openai".into()),
        TranslateError::InvalidApiKey("openai".into()),
        TranslateError::DailyBudgetExceeded,
    ] {
        assert_ne!(err.degraded_code(), Some("auth_refresh_required"));
        assert!(!err.message().contains("resume a Codex session"));
    }
}

#[tokio::test]
async fn a_pinned_machine_never_fails_over_and_automatic_moves_once() {
    let attempts = std::sync::Mutex::new(Vec::new());
    let machines = vec!["ovh".to_owned(), "hawk".to_owned(), "falcon".to_owned()];
    let busy = |machine: String| {
        attempts.lock().unwrap().push(machine);
        async { Err::<(), _>(TranslationFailure::unsent("account_busy")) }
    };
    // Automatic: one failover on a local retryable refusal, then stop.
    assert_eq!(
        with_failover(&machines, false, busy).await,
        Err("account_busy")
    );
    assert_eq!(*attempts.lock().unwrap(), vec!["ovh", "hawk"]);
    attempts.lock().unwrap().clear();
    // Pinned: never fails over.
    assert_eq!(
        with_failover(&machines[..1], true, busy).await,
        Err("account_busy")
    );
    assert_eq!(*attempts.lock().unwrap(), vec!["ovh"]);
    attempts.lock().unwrap().clear();
    // Authentication never fails over.
    let auth = |machine: String| {
        attempts.lock().unwrap().push(machine);
        async {
            Err::<(), _>(TranslationFailure::unsent(
                "portable_usage_authentication_required",
            ))
        }
    };
    assert_eq!(
        with_failover(&machines, false, auth).await,
        Err("portable_usage_authentication_required")
    );
    assert_eq!(*attempts.lock().unwrap(), vec!["ovh"]);
    attempts.lock().unwrap().clear();
    // A replica pending on the first Machine is served by the second.
    let pending_then_ok = |machine: String| {
        attempts.lock().unwrap().push(machine.clone());
        async move {
            if machine == "ovh" {
                Err(TranslationFailure::unsent("portable_usage_replica_pending"))
            } else {
                Ok(machine)
            }
        }
    };
    assert_eq!(
        with_failover(&machines, false, pending_then_ok).await,
        Ok(("hawk".to_owned(), "hawk".to_owned()))
    );
}

#[tokio::test]
async fn a_turn_that_may_have_run_never_moves_to_another_machine() {
    let machines = vec!["ovh".to_owned(), "hawk".to_owned()];
    // Every code that fails over when the turn certainly did not start.
    for code in [
        "portable_usage_machine_unavailable",
        "machine_connection_changed",
        "account_busy",
        "portable_usage_busy",
        "portable_usage_replica_pending",
        "portable_usage_temporarily_unavailable",
    ] {
        let attempts = std::sync::Mutex::new(Vec::new());
        let consumed = |machine: String| {
            attempts.lock().unwrap().push(machine);
            let started = true;
            async move { Err::<(), _>(TranslationFailure { started, code }) }
        };
        assert_eq!(with_failover(&machines, false, consumed).await, Err(code));
        assert_eq!(*attempts.lock().unwrap(), vec!["ovh"], "{code}");
    }
}

#[tokio::test]
async fn an_openai_compatible_401_is_an_invalid_api_key() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let _ = rustls::crypto::ring::default_provider().install_default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 8192];
        let _ = stream.read(&mut request).await;
        let _ = stream
            .write_all(
                b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
    });
    let route = RouteIdentity::from_preferences(&DocTranslationPreferences {
        provider: "openai-compatible".to_owned(),
        base_url: Some(format!("http://127.0.0.1:{}/v1", address.port())),
        ..DocTranslationPreferences::default()
    });
    let error = super::openai_compat::translate_at(
        &route,
        &format!("http://{address}/v1/chat/completions"),
        "sk-fixture",
        "zh-CN",
        &[block("b0", "x")],
    )
    .await
    .unwrap_err();
    assert_eq!(
        error,
        TranslateError::InvalidApiKey("openai-compatible".to_owned())
    );
    assert_eq!(error.degraded_code(), Some("invalid_api_key"));
}

#[test]
fn parses_plain_and_fenced_translation_json() {
    let parsed = parse_translations_json(
        "```json\n{\"translations\":[{\"id\":\"b0\",\"translated_md\":\"你好\"}]}\n```",
    )
    .unwrap();
    assert_eq!(parsed.get("b0").map(String::as_str), Some("你好"));
}

#[tokio::test]
async fn unverified_blocks_are_not_cached_and_single_flight_dedupes() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let gate = Arc::new(Notify::new());
    let mut outputs = HashMap::new();
    outputs.insert("b_ok".to_owned(), "客户端 MUST 保持只读。".to_owned());
    outputs.insert("b_bad".to_owned(), "客户端必须保持只读。".to_owned());

    let stub = Arc::new(StubTranslator {
        calls: AtomicUsize::new(0),
        delay: Some(Arc::clone(&gate)),
        outputs,
        tokens: 120,
    });
    let coordinator = Arc::new(TranslationCoordinator::with_upstream(stub.clone()));
    let route = RouteIdentity::from_preferences(&DocTranslationPreferences::default());
    let req_blocks = vec![
        BlockInput {
            id: "b_ok".to_owned(),
            block_hash: "h1".to_owned(),
            en_markdown: "Client MUST remain read-only.".to_owned(),
        },
        BlockInput {
            id: "b_bad".to_owned(),
            block_hash: "h2".to_owned(),
            en_markdown: "Client MUST NOT write files.".to_owned(),
        },
    ];

    let c1 = Arc::clone(&coordinator);
    let c2 = Arc::clone(&coordinator);
    let s1 = Some(store.clone());
    let s2 = Some(store.clone());
    let r1 = route.clone();
    let r2 = route.clone();
    let b1 = req_blocks.clone();
    let b2 = req_blocks.clone();

    let t1 = tokio::spawn(async move {
        c1.translate_blocks(
            s1,
            r1,
            api_scope("owner"),
            "zh-CN".to_owned(),
            b1,
            2,
            10_000,
        )
        .await
    });
    tokio::task::yield_now().await;
    let t2 = tokio::spawn(async move {
        c2.translate_blocks(
            s2,
            r2,
            api_scope("owner"),
            "zh-CN".to_owned(),
            b2,
            2,
            10_000,
        )
        .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    gate.notify_waiters();

    let (res1, res2) = tokio::join!(t1, t2);
    let res1 = res1.unwrap();
    let res2 = res2.unwrap();
    assert_eq!(stub.calls.load(Ordering::SeqCst), 1);
    assert_eq!(res1.results[0].status, BlockStatus::Verified);
    assert_eq!(res1.results[1].status, BlockStatus::Unverified);
    assert_eq!(res2.results[0].status, BlockStatus::Verified);
    assert_eq!(res2.results[1].status, BlockStatus::Unverified);

    // Only the verified block landed in persistent cache; unverified did not.
    let stats = store.doc_translation_cache_stats().await.unwrap();
    assert_eq!(stats.total_rows, 1);

    // Next request with budget 0 still serves cached verified block and fails uncached block.
    let res3 = coordinator
        .translate_blocks(
            Some(store.clone()),
            route,
            api_scope("owner"),
            "zh-CN".to_owned(),
            req_blocks,
            2,
            0,
        )
        .await;
    assert_eq!(res3.results[0].status, BlockStatus::Verified);
    assert!(res3.results[0].cached);
    assert_eq!(res3.results[1].status, BlockStatus::Failed);
    assert_eq!(
        res3.degraded_reason.as_deref(),
        Some(TranslateError::DailyBudgetExceeded.degraded_code().unwrap())
    );
}

#[test]
fn disabled_preference_is_default_and_route_label_remains_stable() {
    let prefs = DocTranslationPreferences::default();
    assert!(!prefs.enabled);
    let route = RouteIdentity::from_preferences(&prefs);
    assert_eq!(route.provider_model_label(), "codex/gpt-6-luna:low");
}

#[tokio::test]
async fn a_trim_stops_on_shutdown_and_does_not_start_after_it() {
    let (stop, shutdown) = tokio::sync::watch::channel(false);
    let done = super::service::until_shutdown(shutdown.clone(), async { 7 }).await;
    assert_eq!(done, Some(7));

    let running = tokio::spawn(super::service::until_shutdown(
        shutdown.clone(),
        std::future::pending::<()>(),
    ));
    stop.send(true).unwrap();
    assert_eq!(running.await.unwrap(), None);
    let late = super::service::until_shutdown(shutdown, async {
        panic!("a trim must not start during shutdown");
    });
    assert_eq!(late.await, None::<()>);
}
