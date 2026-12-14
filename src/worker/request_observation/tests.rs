use super::*;
use crate::{agent_sink::AgentSink as _, provider, worker::RemoteSink};

pub(super) fn fixture_input(provider: &str) -> (WorkerArgs, PreparedLaunch) {
    let mut spec = provider::remote_generation(provider).unwrap();
    spec.package_remove_env_prefixes.extend([
        "OTEL_".into(),
        "BETA_TRACING_".into(),
        "ENABLE_BETA_TRACING_DETAILED".into(),
        "CLAUDE_CODE_ENABLE_TELEMETRY".into(),
    ]);
    spec.remove_env.extend([
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "NODE_DEBUG",
        "NODE_DEBUG_NATIVE",
    ]);
    spec.env
        .insert("CODEX_PATH".into(), "/fixture/codex".into());
    let args = WorkerArgs {
        launch_scope: None,
        mcp_plan: None,
        socket: "/fixture/broker".into(),
        session_id: "fixture-session".into(),
        provider: provider.into(),
        provider_version: "test".into(),
        provider_generation_digest: "fixture-signed-generation".into(),
        provider_auth_generation: None,
        provider_credential_auth_generation: None,
        provider_account_id: Default::default(),
        cwd: "/fixture/workspace".into(),
        resume: None,
        native_fork: None,
        system: false,
        generation: "test".into(),
        worker_epoch: None,
        fallback_for: None,
        execution_binding: None,
        subagent_policy: None,
        swarm_policy: None,
        workflow_agent_policy: None,
        delegation_launch: None,
        initial_config_preferences: None,
    };
    (
        args,
        PreparedLaunch {
            spec,
            sidecars: Vec::new(),
            execution_jsonrpc: false,
            mcp_bindings: false,
            codex_request_observation: false,
            preset_options: Default::default(),
        },
    )
}

fn client() -> reqwest::Client {
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap()
}

#[tokio::test]
async fn claude_routes_both_standard_signals_to_one_private_listener() {
    let (args, prepared) = fixture_input("claude-code");
    let mut spec = prepared.spec.clone();
    let _collector = Collector::start(&mut spec, &args, &prepared, "test")
        .await
        .unwrap();
    let base = &spec.env["BETA_TRACING_ENDPOINT"];
    let client = client();
    for (signal, endpoint) in [
        ("logs", &spec.env["OTEL_EXPORTER_OTLP_LOGS_ENDPOINT"]),
        ("traces", &spec.env["OTEL_EXPORTER_OTLP_TRACES_ENDPOINT"]),
    ] {
        assert_eq!(endpoint, &format!("{base}/v1/{signal}"));
        let response = client.post(endpoint).body("{}").send().await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }
}

#[tokio::test]
async fn codex_uses_a_signed_adapter_binding_without_exporter_overrides_or_argv_secrets() {
    let (mut args, mut prepared) = fixture_input("codex");
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join(".codex");
    std::fs::create_dir(&project).unwrap();
    let explicit_policy = "[otel]\nexporter = \"none\"\n";
    std::fs::write(project.join("config.toml"), explicit_policy).unwrap();
    args.cwd = root.path().into();
    let mut spec = prepared.spec.clone();
    spec.args
        .extend(["-c".into(), "approval_policy=never".into()]);
    let argv = spec.args.clone();
    assert!(
        Collector::start(&mut spec, &args, &prepared, "test")
            .await
            .is_none()
    );
    assert!(!spec.env.contains_key(CODEX_REQUEST_OBSERVATION_ENV));

    prepared.codex_request_observation = true;
    let collector = Collector::start(&mut spec, &args, &prepared, "test")
        .await
        .unwrap();
    assert_eq!(spec.args, argv);
    assert!(spec.env.keys().all(|key| !key.starts_with("OTEL_")));
    assert_eq!(
        std::fs::read_to_string(project.join("config.toml")).unwrap(),
        explicit_policy
    );
    let binding = serde_json::from_str::<Value>(&spec.env[CODEX_REQUEST_OBSERVATION_ENV]).unwrap();
    let key = binding["header_value"].as_str().unwrap();
    let endpoint = binding["logs_endpoint"].as_str().unwrap();
    assert!(!endpoint.contains(key));
    let header = binding["header_name"].as_str().unwrap();
    let client = client();
    let post = || client.post(endpoint).body("{}");
    for (request, expected) in [
        (post(), StatusCode::UNAUTHORIZED),
        (post().header(header, "wrong"), StatusCode::UNAUTHORIZED),
        (
            post().header(header, key).header(header, "wrong"),
            StatusCode::UNAUTHORIZED,
        ),
        (post().header(header, key), StatusCode::OK),
    ] {
        assert_eq!(request.send().await.unwrap().status(), expected);
        assert_eq!(
            collector.observations.as_ref().unwrap().lock().attached,
            expected == StatusCode::OK
        );
    }
}

#[test]
fn fork_callback_updates_attribution_and_keeps_its_existing_wire_event() {
    let (mut shared, _notify) = crate::worker::shared();
    let (observer, facts) = Observer::new(Some("source".into()));
    Arc::get_mut(&mut shared).unwrap().request_observer = Some(observer);
    let sink = RemoteSink {
        shared: Arc::clone(&shared),
    };
    sink.set_forked_agent_session_id("sess-1", "fork".into());
    assert_eq!(facts.native_id.borrow().as_deref(), Some("fork"));
    assert!(matches!(
        shared.outbox.lock().get(&1),
        Some(crate::runtime_wire::RuntimeEvent::AgentSessionId {
            agent_session_id,
            materialized: true,
        }) if agent_session_id == "fork"
    ));
}

#[tokio::test]
async fn antigravity_collector_attaches_without_opening_listener_or_mutating_env() {
    let (args, prepared) = fixture_input("antigravity");
    let mut spec = prepared.spec.clone();
    let original_env = spec.env.clone();
    let collector = Collector::start(&mut spec, &args, &prepared, "epoch-1")
        .await
        .expect("signed antigravity worker attaches proxy diagnostic recorder");
    assert_eq!(spec.env, original_env);
    assert!(collector.observations.is_none());
    assert!(collector.antigravity.is_some());
    collector.observer.prompt_started(1_700_000_000_000);
    collector.observer.observe_config_options(
        &serde_json::json!([{"id": "model", "currentValue": "gemini-4-neon"}]),
    );
    let meta = serde_json::json!({
        "cowboy": {
            "antigravity_backend": { "class": "ok", "successes": 3, "transient": 0 }
        }
    });
    collector.observer.record_prompt_observation(
        "EndTurn",
        Some(crate::agent_model::TurnUsage {
            total_tokens: 1000,
            input_tokens: 900,
            output_tokens: 100,
            cached_input_tokens: Some(700),
            uncached_input_tokens: Some(200),
            cache_write_tokens: None,
            reasoning_tokens: Some(40),
        }),
        meta.as_object(),
    );
}

#[test]
fn launch_prefix_fingerprint_is_deterministic_and_sensitive_to_memory_and_structural_changes() {
    let (mut a, prep_a) = fixture_input("codex");
    let mut b = a.clone();
    let mut spec_a = prep_a.spec;
    spec_a.remove_env.push("COWBOY_SESSION_EXTENSIONS");
    let mut spec_b = spec_a.clone();
    a.mcp_plan = Some(Box::new(crate::mcp_binding::NativeLaunchPlan {
        schema: 1,
        command: "/bin/cowboy".into(),
        bindings: vec![
            crate::mcp_binding::NativeLaunchBinding {
                name: "zeta".into(),
                descriptor: "/tmp/z".into(),
            },
            crate::mcp_binding::NativeLaunchBinding {
                name: "alpha".into(),
                descriptor: "/tmp/a".into(),
            },
        ],
    }));
    b.mcp_plan = Some(Box::new(crate::mcp_binding::NativeLaunchPlan {
        schema: 1,
        command: "/bin/cowboy".into(),
        bindings: vec![
            crate::mcp_binding::NativeLaunchBinding {
                name: "alpha".into(),
                descriptor: "/tmp/other-descriptor-path".into(),
            },
            crate::mcp_binding::NativeLaunchBinding {
                name: "zeta".into(),
                descriptor: "/tmp/other-path-2".into(),
            },
        ],
    }));
    let fp_a = metadata::compute_launch_prefix_fingerprint(&a, &spec_a);
    let fp_b = metadata::compute_launch_prefix_fingerprint(&b, &spec_b);
    assert_eq!(fp_a.len(), 16);
    assert!(fp_a.bytes().all(|ch| ch.is_ascii_hexdigit()));
    assert_eq!(fp_a, fp_b);

    // Zion enrollment changes the launch signature without hashing paths or credentials.
    let root = tempfile::tempdir().unwrap();
    let descriptor = root.path().join("extensions.json");
    std::fs::write(
        &descriptor,
        r#"{"schema":1,"memory":{"plugin":{"id":"zion"},"protocol":"zion_http_v1"}}"#,
    )
    .unwrap();
    spec_b.env.insert(
        "COWBOY_SESSION_EXTENSIONS".into(),
        descriptor.display().to_string(),
    );
    let fp_mem = metadata::compute_launch_prefix_fingerprint(&b, &spec_b);
    assert_ne!(fp_a, fp_mem);

    b.provider_version = "3.6.99".into();
    assert_ne!(
        fp_mem,
        metadata::compute_launch_prefix_fingerprint(&b, &spec_b)
    );
}

#[tokio::test]
async fn codex_listener_declines_when_node_debug_is_set() {
    let (args, mut prepared) = fixture_input("codex");
    prepared.codex_request_observation = true;
    let mut spec = prepared.spec.clone();
    spec.env.insert("NODE_DEBUG".into(), "child_process".into());
    assert!(
        Collector::start(&mut spec, &args, &prepared, "test")
            .await
            .is_none()
    );
    assert!(!spec.env.contains_key(CODEX_REQUEST_OBSERVATION_ENV));
}

#[tokio::test]
async fn codex_split_listener_requires_signed_opt_in_and_respects_launch_policy() {
    let (mut args, mut prepared) = fixture_input("codex");
    args.execution_binding = Some(crate::execution_environment::fixture());
    prepared.spec.env.insert(
        "COWBOY_EXECUTION_DESCRIPTOR".into(),
        "/fixture/execution.json".into(),
    );
    let mut spec = prepared.spec.clone();
    assert!(
        Collector::start(&mut spec, &args, &prepared, "split")
            .await
            .is_none()
    );
    assert!(!spec.env.contains_key(CODEX_REQUEST_OBSERVATION_ENV));

    prepared.codex_request_observation = true;
    for (name, value) in [
        ("NODE_DEBUG", "child_process"),
        ("NODE_DEBUG_NATIVE", "http"),
        ("OTEL_EXPORTER_OTLP_ENDPOINT", "http://127.0.0.1:4318"),
        ("HTTPS_PROXY", "http://127.0.0.1:8080"),
        ("CODEX_PATH", "relative/codex"),
    ] {
        let mut spec = prepared.spec.clone();
        spec.env.insert(name.into(), value.into());
        assert!(
            Collector::start(&mut spec, &args, &prepared, "split")
                .await
                .is_none(),
            "{name} must decline observation"
        );
        assert!(!spec.env.contains_key(CODEX_REQUEST_OBSERVATION_ENV));
    }

    let mut unsigned = args.clone();
    unsigned.provider_generation_digest.clear();
    let mut spec = prepared.spec.clone();
    assert!(
        Collector::start(&mut spec, &unsigned, &prepared, "split")
            .await
            .is_none()
    );
    assert!(!spec.env.contains_key(CODEX_REQUEST_OBSERVATION_ENV));

    let _collector = Collector::start(&mut spec, &args, &prepared, "split")
        .await
        .expect("split Codex app-server can reach its local listener");
    let binding: Value = serde_json::from_str(&spec.env[CODEX_REQUEST_OBSERVATION_ENV]).unwrap();
    let endpoint = binding["logs_endpoint"].as_str().unwrap();
    assert!(endpoint.starts_with("http://127.0.0.1:"));
    let response = client()
        .post(endpoint)
        .header(
            launch::CODEX_HEADER,
            binding["header_value"].as_str().unwrap(),
        )
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[test]
fn heartbeat_publishes_provider_specific_routes_and_cache_write_evidence() {
    use crate::runtime_wire::RuntimeEvent;
    use crate::store::cache_events::{Attempt as Evidence, UPDATE};
    use sha2::{Digest as _, Sha256};

    let (shared, _notify) = crate::worker::shared();
    let mut attempt = Attempt {
        id: "attempt-1".into(),
        thread: "native".into(),
        turn: Some("native-turn".into()),
        role: "parent",
        model: None,
        native_release: None,
        start_ms: 1_000,
        end_ms: 1_100,
        start_source: "span",
        outcome: "usage",
        tokens: Tokens {
            input: Some(2_000),
            read: Some(1_600),
            ..Tokens::default()
        },
        cost: None,
        status: Some(200),
        overage: None,
        retention: "unknown",
        usage_source: "log",
    };
    let openai = "https://responses.example.test/v1";
    let anthropic = "https://messages.example.test";
    for (producer, provider, prefix, route_values) in [
        (Producer::Codex, "codex", "codex", vec![openai]),
        (
            Producer::Claude,
            "claude-code",
            "messages",
            vec![anthropic, "0", "0", "0", "", ""],
        ),
    ] {
        let (mut args, mut prepared) = fixture_input(provider);
        args.execution_binding = Some(crate::execution_environment::fixture());
        for (name, value) in [
            ("OPENAI_BASE_URL", openai),
            ("ANTHROPIC_BASE_URL", anthropic),
            ("CLAUDE_CODE_USE_BEDROCK", "0"),
            ("CLAUDE_CODE_USE_VERTEX", "0"),
            ("CLAUDE_CODE_USE_FOUNDRY", "0"),
            ("AWS_REGION", ""),
            ("CLOUD_ML_REGION", ""),
        ] {
            prepared.spec.env.insert(name.into(), value.into());
        }
        let route_bytes: Vec<u8> = route_values
            .into_iter()
            .flat_map(|value| [value.len().to_le_bytes().as_slice(), value.as_bytes()].concat())
            .collect();
        let expected_route = format!("{prefix}:{:x}", Sha256::digest(route_bytes));
        let (_observer, facts) = Observer::new(None);
        let mut state = Observations::new(
            producer,
            &args,
            "split-epoch",
            "prefix".into(),
            facts,
            &prepared.spec,
        );
        attempt.tokens.cache_zero_is_unknown = producer == Producer::Codex;
        let zero = (producer == Producer::Claude).then_some(0);
        for (reported, expected) in [(Some(0), zero), (Some(12), Some(12)), (None, None)] {
            attempt.tokens.write = reported;
            state
                .heartbeat
                .record_to(&shared, &state, &attempt, Some(1), Some(false));
            let (_, RuntimeEvent::Update { update, cmid: None }) = shared
                .outbox
                .lock()
                .pop_first()
                .expect("published evidence")
            else {
                panic!("expected a cache request update");
            };
            assert_eq!(update["sessionUpdate"], UPDATE);
            let evidence: Evidence = serde_json::from_value(update["evidence"].clone()).unwrap();
            assert!(evidence.valid());
            assert_eq!(evidence.route, expected_route[..25]);
            assert_eq!(evidence.input, attempt.tokens.input);
            assert_eq!(evidence.read, attempt.tokens.read);
            assert_eq!(evidence.write, expected);
        }
        state.managed = true;
        state
            .heartbeat
            .record_to(&shared, &state, &attempt, Some(1), Some(false));
        assert!(shared.outbox.lock().is_empty());
    }
}

#[test]
fn launch_prefix_fingerprint_detects_session_extensions_memory_and_call_context() {
    let dir = tempfile::tempdir().unwrap();
    let ext_no_mem = dir.path().join("ext-no-mem.json");
    let ext_with_mem = dir.path().join("ext-with-mem.json");
    std::fs::write(&ext_no_mem, r#"{"schema":1,"memory":null}"#).unwrap();
    std::fs::write(
        &ext_with_mem,
        r#"{"schema":1,"memory":{"plugin":{"id":"zion"},"protocol":"zion_http_v1"}}"#,
    )
    .unwrap();

    let (args, prep) = fixture_input("codex");
    let mut s1 = prep.spec.clone();
    s1.env.insert(
        "COWBOY_SESSION_EXTENSIONS".into(),
        ext_no_mem.display().to_string(),
    );
    s1.remove_env.push("COWBOY_CALL_CONTEXT");
    let mut s2 = s1.clone();
    s2.env.insert(
        "COWBOY_SESSION_EXTENSIONS".into(),
        ext_with_mem.display().to_string(),
    );
    let fp1 = metadata::compute_launch_prefix_fingerprint(&args, &s1);
    let fp2 = metadata::compute_launch_prefix_fingerprint(&args, &s2);
    assert_ne!(fp1, fp2);

    let mut s3 = s2.clone();
    s3.env
        .insert("COWBOY_CALL_CONTEXT".into(), "/tmp/call-ctx.json".into());
    assert_ne!(fp2, metadata::compute_launch_prefix_fingerprint(&args, &s3));

    // Old enrollment variables do not enroll a session, even without a descriptor.
    let mut s1_legacy = s1.clone();
    s1_legacy.env.remove("COWBOY_SESSION_EXTENSIONS");
    s1_legacy.remove_env.push("COWBOY_SESSION_EXTENSIONS");
    s1_legacy.env.insert(
        "COWBOY_MATRIX_CONFIG".into(),
        "/tmp/legacy-matrix.json".into(),
    );
    assert_eq!(
        fp1,
        metadata::compute_launch_prefix_fingerprint(&args, &s1_legacy)
    );
    assert_ne!(
        fp2,
        metadata::compute_launch_prefix_fingerprint(&args, &s1_legacy)
    );
}

#[test]
fn codex_earliest_pending_start_subtracts_queued_start_duration() {
    let mut pending = codex::Pending::default();
    let rec = serde_json::json!({
        "timeUnixNano": "200000000000",
        "body": { "stringValue": "codex.api_request" },
        "attributes": [
            { "key": "event.name", "value": { "stringValue": "codex.api_request" } },
            { "key": "endpoint", "value": { "stringValue": "/responses" } },
            { "key": "conversation.id", "value": { "stringValue": "t1" } },
            { "key": "duration_ms", "value": { "intValue": "150000" } },
            { "key": "http.response.status_code", "value": { "intValue": "200" } }
        ]
    });
    assert_eq!(pending.ingest(&rec, 200_000), 0);
    // 200_000ms - 150_000ms duration = 50_000ms actual start
    assert_eq!(pending.earliest_pending_start_ms(), Some(50_000));
}

#[test]
fn epoch_ordering_stays_unknown_when_loss_precedes_first_or_earlier_request_is_pending() {
    let (args, prep) = fixture_input("claude-code");
    let (_obs, facts) = Observer::new(None);
    let mut state = Observations::new(
        Producer::Claude,
        &args,
        "ep-loss",
        metadata::compute_launch_prefix_fingerprint(&args, &prep.spec),
        facts,
        &prep.spec,
    );
    state.dropped = 1;
    state.flush(1_000, false);
    assert!(state.epoch_order_unproven);
    assert!(!state.epoch_first_claimed);

    let (_obs2, facts2) = Observer::new(None);
    let mut state2 = Observations::new(
        Producer::Claude,
        &args,
        "ep-pending",
        metadata::compute_launch_prefix_fingerprint(&args, &prep.spec),
        facts2,
        &prep.spec,
    );
    let later = Attempt {
        id: "late-1".into(),
        thread: "t1".into(),
        role: "parent",
        outcome: "usage",
        start_source: "span",
        usage_source: "log",
        retention: "unknown",
        start_ms: 200,
        end_ms: 250,
        tokens: Tokens::default(),
        overage: None,
        status: Some(200),
        cost: None,
        model: None,
        native_release: None,
        turn: None,
    };
    state2.record(later, Some(100));
    assert!(!state2.epoch_first_claimed);
    assert!(state2.epoch_order_unproven);
}

// Allowlisted projection of an actual 0.172.0 OTLP/JSON batch from app-server,
// using a loopback mock Responses SSE upstream and loopback log receiver.
// Keep the native timestamp values and mixed string/int attribute encoding.
fn captured_codex_records() -> Vec<Value> {
    serde_json::from_str(r#"[{"timeUnixNano":"0","observedTimeUnixNano":"1796451247040218805","attributes":[{"key":"event.name","value":{"stringValue":"codex.user_prompt"}},{"key":"conversation.id","value":{"stringValue":"01a244d6-a346-7a00-86a9-ca024086f84e"}},{"key":"app.version","value":{"stringValue":"0.172.0"}},{"key":"model","value":{"stringValue":"gpt-5.2"}}]},
{"timeUnixNano":"0","observedTimeUnixNano":"1796451247065167836","attributes":[{"key":"event.name","value":{"stringValue":"codex.api_request"}},{"key":"duration_ms","value":{"stringValue":"14"}},{"key":"http.response.status_code","value":{"intValue":"200"}},{"key":"endpoint","value":{"stringValue":"/responses"}},{"key":"conversation.id","value":{"stringValue":"01a244d6-a346-7a00-86a9-ca024086f84e"}},{"key":"app.version","value":{"stringValue":"0.172.0"}},{"key":"model","value":{"stringValue":"gpt-5.2"}}]},
{"timeUnixNano":"0","observedTimeUnixNano":"1796451247067447235","attributes":[{"key":"event.name","value":{"stringValue":"codex.sse_event"}},{"key":"event.kind","value":{"stringValue":"message"}},{"key":"duration_ms","value":{"stringValue":"0"}},{"key":"conversation.id","value":{"stringValue":"01a244d6-a346-7a00-86a9-ca024086f84e"}},{"key":"app.version","value":{"stringValue":"0.172.0"}},{"key":"model","value":{"stringValue":"gpt-5.2"}}]},
{"timeUnixNano":"0","observedTimeUnixNano":"1796451247067480242","attributes":[{"key":"event.name","value":{"stringValue":"codex.sse_event"}},{"key":"event.kind","value":{"stringValue":"message"}},{"key":"duration_ms","value":{"stringValue":"0"}},{"key":"conversation.id","value":{"stringValue":"01a244d6-a346-7a00-86a9-ca024086f84e"}},{"key":"app.version","value":{"stringValue":"0.172.0"}},{"key":"model","value":{"stringValue":"gpt-5.2"}}]},
{"timeUnixNano":"0","observedTimeUnixNano":"1796451247067741804","attributes":[{"key":"event.name","value":{"stringValue":"codex.sse_event"}},{"key":"event.kind","value":{"stringValue":"response.completed"}},{"key":"input_token_count","value":{"stringValue":"10"}},{"key":"output_token_count","value":{"stringValue":"2"}},{"key":"cached_token_count","value":{"intValue":"8"}},{"key":"cache_write_token_count","value":{"intValue":"0"}},{"key":"conversation.id","value":{"stringValue":"01a244d6-a346-7a00-86a9-ca024086f84e"}},{"key":"app.version","value":{"stringValue":"0.172.0"}},{"key":"model","value":{"stringValue":"gpt-5.2"}}]}]"#).unwrap()
}

#[test]
fn codex_captured_observed_timestamp_and_retry() {
    let records = captured_codex_records();
    let mut pending = codex::Pending::default();
    let mut unmatched = 0;
    let now = 1_796_451_247_100;
    for record in &records {
        assert_eq!(pending.ingest(record, now), 0);
    }
    let attempts = pending.drain(now, true, None, &mut unmatched);
    assert_eq!(unmatched, 0);
    assert_eq!(attempts.len(), 1);
    let attempt = &attempts[0];
    assert_eq!(attempt.outcome, "usage");
    assert_eq!(attempt.start_ms, 1_796_451_247_051);
    assert_eq!(attempt.end_ms, 1_796_451_247_067);
    assert_eq!(attempt.tokens.input, Some(10));
    assert_eq!(attempt.tokens.read, Some(8));
    assert_eq!(attempt.tokens.output, Some(2));
    assert_eq!(attempt.status, Some(200));
    assert_eq!(attempt.model.as_deref(), Some("gpt-5.2"));
    assert_eq!(attempt.native_release.as_deref(), Some("0.172.0"));
    assert!(attempt.turn.is_some());

    // Ignored SSE message records are not counted as drops.
    let dropped: u64 = records
        .iter()
        .map(|record| pending.ingest(record, now))
        .sum();
    assert_eq!(dropped, 3);
    assert!(pending.drain(now, true, None, &mut unmatched).is_empty());
    assert_eq!(unmatched, 0);
}

#[test]
fn codex_missing_timestamps_preserve_arrival_order_across_drains() {
    let mut records = captured_codex_records();
    for record in &mut records {
        let object = record.as_object_mut().unwrap();
        object.remove("timeUnixNano");
        object.remove("observedTimeUnixNano");
    }
    let mut pending = codex::Pending::default();
    let mut unmatched = 0;
    for now in [100, 99] {
        // Two complete streams arrive in one millisecond, including after
        // through_ms is set by the previous drain.
        for _ in 0..2 {
            for record in &records {
                assert_eq!(pending.ingest(record, now), 0);
            }
        }
        let attempts = pending.drain(now, true, None, &mut unmatched);
        assert_eq!(attempts.len(), 2);
        assert_eq!(unmatched, 0);
        assert_ne!(attempts[0].id, attempts[1].id);
        assert_ne!(attempts[0].turn, attempts[1].turn);
        for attempt in attempts {
            assert_eq!(attempt.outcome, "usage");
            assert_eq!(attempt.end_ms, 100);
            assert_eq!(attempt.tokens.input, Some(10));
        }
    }
}

#[test]
fn passive_pi_quota_is_scoped_and_filtered_before_transport() {
    use crate::runtime_wire::RuntimeEvent;
    use serde_json::json;

    let error = json!({"agent":{"quota":{
        "rate_limit":{"provider":"openai","status":429,"observed_at":"2026-12-14T00:00:00Z",
            "headers":{"x-ratelimit-remaining-tokens":"0","x-ratelimit-reset-requests":"2m3.5s",
                       "retry-after":"15","authorization":"private","x-ratelimit-reset-tokens":"private"}},
        "model_usage":[{"model":"openai/gpt-6.2-sol","token_count":{
            "inputTokens":120,"cachedInputTokens":80,"outputTokens":9,"private":"private"
        }}],
        "debug":"private"
    }}});
    let sink = RemoteSink::for_provider_test("matrix-pi-openai");
    sink.record_prompt_observation("another-session", "Error", None, error.as_object());
    assert!(sink.shared.outbox.lock().is_empty());
    sink.record_prompt_observation("sess-1", "Error", None, error.as_object());
    let outbox = sink.shared.outbox.lock();
    let RuntimeEvent::Update { update, .. } = &outbox[&1] else {
        panic!("expected transient observation")
    };
    assert!(!update.to_string().contains("private"));
    let quota = &update["_meta"]["quota"];
    assert_eq!(
        quota["rate_limit"]["headers"],
        json!({"x-ratelimit-remaining-tokens":"0",
        "x-ratelimit-reset-requests":"2m3.5s","retry-after":"15"})
    );
    let row = &quota["model_usage"][0]["token_count"];
    assert_eq!(row["cachedInputTokens"], 80);
    assert!(row.get("cache_write_5m_tokens").is_none());
    assert!(row.get("cache_write_1h_tokens").is_none());
    drop(outbox);
    for provider in ["claude-code", "codex", "matrix-pi-other"] {
        let other = RemoteSink::for_provider_test(provider);
        other.record_prompt_observation("sess-1", "Error", None, error.as_object());
        assert!(other.shared.outbox.lock().is_empty());
    }
}

#[test]
fn passive_gemini_carries_counts_without_an_api_snapshot() {
    use crate::runtime_wire::RuntimeEvent;
    let meta = serde_json::json!({"quota":{
        "model_usage":[{"model":"google/gemini","token_count":{"inputTokens":20,"cachedInputTokens":10,"outputTokens":2}}],
        "rate_limit":{"provider":"openai","status":200,"observed_at":"2026-12-14T00:00:00Z",
            "headers":{"x-ratelimit-remaining-requests":"50"}}
    }});
    let sink = RemoteSink::for_provider_test("matrix-pi-gemini");
    sink.record_prompt_observation("sess-1", "EndTurn", None, meta.as_object());
    let outbox = sink.shared.outbox.lock();
    let RuntimeEvent::Update { update, .. } = &outbox[&1] else {
        panic!("expected transient observation")
    };
    let quota = &update["_meta"]["quota"];
    assert_eq!(quota["model_usage"], meta["quota"]["model_usage"]);
    assert!(quota.get("rate_limit").is_none());
}
