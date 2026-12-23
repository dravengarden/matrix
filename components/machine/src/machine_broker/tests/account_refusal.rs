//! What a refused account means for the choice of a worker generation. The
//! worker is a script that counts its starts; nothing here is a Provider.
use super::*;
use crate::provider_behavior::PROVIDER_AUTH_REQUIRED_PREFIX;
use std::os::unix::fs::PermissionsExt as _;

/// How often a cutover to `gen-2` starts a worker when each start ends with
/// `detail`, and how the cutover ends.
async fn cut_over(detail: &str) -> (Arc<Broker>, Vec<String>, String) {
    let temp = tempfile::tempdir().unwrap();
    let starts = temp.path().join("starts");
    let mut commands = HashMap::new();
    for generation in ["gen-1", "gen-2"] {
        let worker = temp.path().join(generation);
        let script =
            format!("#!/bin/sh\necho {generation} >> \"$TEST_STARTS\"\nsleep 0.3\nexit 1\n");
        std::fs::write(&worker, script).unwrap();
        std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o700)).unwrap();
        commands.insert(generation.to_owned(), worker);
    }
    let broker = Arc::new(Broker::new(MachineBrokerArgs {
        socket: PathBuf::from("/tmp/unused.sock"),
        worker_command: commands["gen-2"].clone(),
        desired_generation: "gen-2".into(),
        spawn_mode: SpawnMode::Direct,
        worker_environment: BTreeMap::from([(
            "TEST_STARTS".into(),
            starts.to_string_lossy().into_owned(),
        )]),
        provider_store: test_provider_store(),
        worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
        configured_workspaces: None,
        worker_ready_timeout: Duration::from_secs(10),
        call_context_root: None,
        memory_relay: None,
        host_ipv4_only_egress: None,
    }));
    *broker.generation_commands.lock() = commands;
    let session: StartSession = serde_json::from_value(serde_json::json!({
        "session_id": "sess-refused", "provider": "codex", "cwd": temp.path(),
        "agent_session_id": null, "system": false, "generation": "gen-2",
    }))
    .unwrap();
    // What each worker says before it exits.
    let (says, detail) = (Arc::clone(&broker), detail.to_owned());
    let worker = tokio::spawn(async move {
        loop {
            says.startup_failures
                .lock()
                .insert("sess-refused".into(), detail.clone());
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    let ended = broker
        .spawn_with_fallback(session, Some("gen-1".into()))
        .await
        .expect_err("no worker became ready");
    worker.abort();
    let starts = std::fs::read_to_string(&starts).unwrap();
    let starts = starts.lines().map(str::to_owned).collect();
    (broker, starts, format!("{ended:#}"))
}

fn failed(kind: &str) -> String {
    format!("acp connection: Internal error: no reply.: {{\n  \"errorKind\": \"{kind}\"\n}}")
}

#[tokio::test]
async fn a_refused_account_is_not_asked_again_by_another_generation() {
    use crate::claude_refusal::{ClaudeRefusal, classify};
    for (detail, refusal) in [
        (
            format!("acp connection: {PROVIDER_AUTH_REQUIRED_PREFIX}sign in"),
            ClaudeRefusal::Login,
        ),
        (failed("oauth_org_not_allowed"), ClaudeRefusal::Login),
        (
            failed("verification_required"),
            ClaudeRefusal::Person("verification_required"),
        ),
        (
            failed("account_on_hold"),
            ClaudeRefusal::Person("account_on_hold"),
        ),
    ] {
        let (broker, starts, ended) = cut_over(&detail).await;
        assert_eq!(starts, ["gen-2"], "{detail}");
        // The Controller still reads the refusal from what the Machine says.
        assert_eq!(classify(&ended), Some(refusal), "{ended}");
        // The refusal says nothing about the generation.
        assert!(broker.unhealthy_generations.lock().is_empty());
        assert!(broker.fallback_pins.lock().is_empty());
    }
}

#[tokio::test]
async fn any_other_failed_start_still_falls_back() {
    for detail in [
        failed("authentication_failed"),
        failed("invalid_request"),
        "acp connection: it said verification_required".to_owned(),
    ] {
        let (broker, starts, ended) = cut_over(&detail).await;
        assert_eq!(starts, ["gen-2", "gen-1"], "{detail}");
        assert!(ended.starts_with("fallback after generation launch failed: "));
        assert_eq!(broker.fallback_pins.lock()["sess-refused"], "gen-1");
    }
}
