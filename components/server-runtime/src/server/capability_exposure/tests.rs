use super::test_support::register;
use super::*;
use crate::config::{Scope, check_text};
use crate::execution_environment::{ExecutionBinding, ManagedChildV1};
use cowboy_provider_sdk::ManagedRuntimeProfile;

#[test]
fn default_matrix_matches_exact_provider_and_run_mode() {
    let hub = Hub::new();
    let config = Config::defaults(Scope::Service);
    for provider in [
        "codex",
        "codex-deepseek",
        "claude-code",
        "claude-deepseek",
        "antigravity",
        "grok",
        "xai",
    ] {
        for remote in [false, true] {
            let meta = register(&hub, &format!("{provider}-{remote}"), provider, remote);
            let policy = CapabilityPolicy::defaults(&config, &meta);
            let antigravity_remote = provider == "antigravity" && remote;
            assert_eq!(policy.commands, antigravity_remote);
            assert!(!policy.swarm);
            assert!(!policy.code_reads && !policy.code_extras);
            assert_eq!(policy.post_edit, PostEditMode::Off);
            assert_eq!(
                policy.run_mode.as_str(),
                if remote { "remote" } else { "native" }
            );
        }
    }
}

#[test]
fn selectors_respect_both_axes_and_inject_implies_observe() {
    let config = check_text(
        Scope::Service,
        r#"
        schema = 1
        [capabilities]
        commands = ["codex:remote"]
        subagents = ["*:native"]
        swarm = ["codex:*"]
        workflows = ["*:*"]
        code_reads = ["codex:*"]
        code_extras = ["antigravity:*"]
        post_edit_observe = ["codex-deepseek:remote"]
        post_edit_inject = ["codex:remote"]
    "#,
        None,
    )
    .config
    .unwrap();
    let hub = Hub::new();
    let remote = CapabilityPolicy::defaults(&config, &register(&hub, "remote", "codex", true));
    assert!(!remote.commands && remote.swarm);
    assert!(remote.code_reads && !remote.code_extras);
    assert_eq!(remote.post_edit, PostEditMode::Inject);

    let native = CapabilityPolicy::defaults(&config, &register(&hub, "native", "codex", false));
    assert!(!native.commands && native.swarm);
    assert!(native.code_reads);
    assert_eq!(native.post_edit, PostEditMode::Off);

    let variant =
        CapabilityPolicy::defaults(&config, &register(&hub, "variant", "codex-deepseek", true));
    assert!(!variant.commands && !variant.swarm);
    assert!(!variant.code_reads);
    assert_eq!(variant.post_edit, PostEditMode::Shadow);

    let ag = CapabilityPolicy::defaults(&config, &register(&hub, "ag", "antigravity", false));
    assert!(ag.code_extras);
    assert!(!ag.commands && !ag.code_reads);
    assert_eq!(ag.post_edit, PostEditMode::Off);
}

#[test]
fn commands_cannot_widen_beyond_antigravity_remote() {
    let hub = Hub::new();
    let config = |selectors: &str| {
        check_text(
            Scope::Service,
            &format!("schema = 1\n[capabilities]\ncommands = {selectors}"),
            None,
        )
        .config
        .unwrap()
    };
    let broad = config(r#"["*:*"]"#);
    let disabled = config("[]");
    // Legacy explicit overrides may already exist or be inherited.
    let enable = decode(Some(json!({"schema":1,"revision":1,"commands":true}))).unwrap();
    let disable = decode(Some(json!({"schema":1,"revision":1,"commands":false}))).unwrap();
    for provider in [
        "antigravity",
        "antigravity-variant",
        "codex",
        "codex-deepseek",
        "claude-code",
        "claude-deepseek",
        "grok",
        "xai",
        "other",
    ] {
        for remote in [false, true] {
            let meta = register(&hub, &format!("{provider}-{remote}"), provider, remote);
            let supported = provider == "antigravity" && remote;
            let broad_defaults = CapabilityPolicy::defaults(&broad, &meta);
            assert_eq!(broad_defaults.commands, supported);
            for config in [&broad, &disabled] {
                let defaults = CapabilityPolicy::defaults(config, &meta);
                assert_eq!(
                    defaults.effective(Some(&enable), &meta, false).commands,
                    supported
                );
                assert!(!defaults.effective(Some(&disable), &meta, false).commands);
            }
        }
    }
}

#[test]
fn hard_invariants_override_creation_switches_only() {
    let hub = Hub::new();
    let meta = register(&hub, "parent", "antigravity", true);
    let defaults = CapabilityPolicy::defaults(&Config::defaults(Scope::Service), &meta);
    let update = decode(Some(json!({
        "schema":1,"revision":0,"commands":true,"subagents":true,"swarm":true,"workflows":true,
        "code_reads":true,"code_extras":true,"post_edit":"inject",
    })))
    .unwrap();
    let unfenced = defaults.effective(Some(&update), &meta, fenced(&hub, &meta));
    assert!(unfenced.commands && unfenced.swarm);
    let managed = ExecutionBinding::from_record(json!(ManagedChildV1 {
        schema: 1,
        phase: "managed_child".into(),
        session_id: "managed-child".into(),
        parent_session_id: meta.id.clone(),
        machine_id: "hawk".into(),
        workspace_id: "cowboy".into(),
        cwd: "/tasks/cowboy".into(),
        profile: ManagedRuntimeProfile::ReadOnlyV1,
    }));
    let mut child = meta.clone();
    child.id = "managed-child".into();
    child.execution_binding = Some(managed);
    assert!(hub.project_persisted_session(child.clone()));
    assert!(hub.is_managed_child(&child.id));

    for blocked in [
        SessionMeta {
            system: true,
            ..meta.clone()
        },
        SessionMeta {
            closing: true,
            ..meta.clone()
        },
        SessionMeta {
            trashed_at_ms: Some(1),
            ..meta.clone()
        },
        SessionMeta {
            subagent_parent_id: Some("p".into()),
            ..meta.clone()
        },
        SessionMeta {
            swarm_member_id: Some("s".into()),
            ..meta.clone()
        },
        SessionMeta {
            workflow_agent_id: Some("a".into()),
            ..meta.clone()
        },
        child,
    ] {
        assert!(fenced(&hub, &blocked));
        let policy = defaults.effective(Some(&update), &blocked, fenced(&hub, &blocked));
        assert!(!policy.commands && !policy.swarm);
        assert!(policy.code_reads && policy.code_extras);
        assert_eq!(policy.post_edit, PostEditMode::Inject);
    }
}

#[test]
fn partial_patch_preserves_other_fields_and_null_restores_defaults() {
    let hub = Hub::new();
    let meta = register(&hub, "native", "codex", false);
    let defaults = CapabilityPolicy::defaults(&Config::defaults(Scope::Service), &meta);
    let current = decode(Some(
        json!({"schema":1,"revision":3,"commands":true,"post_edit":"off","code_reads":false}),
    ))
    .unwrap();
    let update: Update = serde_json::from_value(
        json!({"revision":3,"values":{"commands":null,"swarm":false,"post_edit":null}}),
    )
    .unwrap();
    let proposed = update.apply(Some(&current)).unwrap();
    assert_eq!(
        json!(proposed),
        json!({"schema":1,"revision":3,"code_reads":false,"swarm":false})
    );
    let effective = defaults.effective(Some(&proposed), &meta, false);
    assert!(!effective.commands && !effective.swarm && !effective.code_reads);
    assert_eq!(effective.post_edit, PostEditMode::Off);
    assert!(!widens(defaults, Some(&current), &proposed, &meta, false));

    for invalid in [
        json!({"commands":"true"}),
        json!({"post_edit":"true"}),
        json!({"revision":2}),
        json!({"all":false}),
    ] {
        let update: Update =
            serde_json::from_value(json!({"revision":3,"values":invalid})).unwrap();
        assert_eq!(
            update.apply(Some(&current)).unwrap_err(),
            "invalid_argument"
        );
    }
}

#[test]
fn inheritance_copies_override_at_revision_zero_without_overwriting_edits() {
    use crate::core::{PersistenceHealth, StoreSink, StoreWrite};
    let (sink, mut writes) = StoreSink::channel(8, Arc::new(PersistenceHealth::default()));
    let hub = Hub::with_store(Some(sink));
    let document = json!({"schema":1,"revision":17,"commands":false,"post_edit":"inject"});
    hub.load_settings(vec![(key("source"), document.clone())]);
    inherit(&hub, "source", "target");
    assert_eq!(
        hub.setting(&key("target")),
        Some(json!({"schema":1,"revision":0,"commands":false,"post_edit":"inject"}))
    );
    assert_eq!(hub.setting(&key("source")), Some(document));
    assert!(matches!(
        writes.try_recv().unwrap(),
        StoreWrite::PutSetting { key: saved_key, value }
            if saved_key == key("target") && value["revision"] == 0
    ));
    hub.set_setting(
        key("target"),
        json!({"schema":1,"revision":2,"commands":true}),
    );
    inherit(&hub, "source", "target");
    assert_eq!(
        hub.setting(&key("target")),
        Some(json!({"schema":1,"revision":2,"commands":true}))
    );
    inherit(&hub, "missing", "other");
    assert!(hub.setting(&key("other")).is_none());
}

#[test]
fn fixed_refusals_use_native_family_and_mode() {
    let hub = Hub::new();
    for (provider, remote, command_pointer) in [
        ("codex", true, "exec_command"),
        ("codex-deepseek", false, "exec_command"),
        ("claude-code", true, "Bash"),
        ("claude-deepseek", false, "Bash"),
        ("antigravity", false, "run_command"),
    ] {
        let meta = register(&hub, provider, provider, remote);
        let (code, message) = refusal(Capability::Commands, &meta);
        assert_eq!(code, "native_background_preferred");
        assert!(message.contains(command_pointer));
    }
    for provider in ["antigravity", "grok", "other"] {
        let meta = register(&hub, &format!("disabled-{provider}"), provider, true);
        assert_eq!(
            refusal(Capability::Commands, &meta),
            (
                "capability_disabled",
                "Matrix background commands are disabled for this session."
            )
        );
        assert_eq!(
            refusal(Capability::Swarm, &meta),
            ("capability_disabled", "Swarm is disabled for this session.")
        );
    }
}

#[test]
fn retired_orchestration_settings_keep_the_session_restricted() {
    let hub = Hub::new();
    let meta = register(&hub, "old", "antigravity", true);
    let legacy = json!({"schema":1,"revision":4,"subagents":true,"workflows":true,"swarm":false});
    let current = decode(Some(legacy)).unwrap();
    assert_eq!(
        json!(current),
        json!({"schema":1,"revision":4,"swarm":false})
    );
    hub.set_setting(
        "session_workflow_agent_identity:old".into(),
        json!({"workflow_id":"w","parent_session_id":"parent","agent_id":"a"}),
    );
    hub.set_setting(
        "session_workflow_agent_policy:old".into(),
        json!({"workflow_id":"w","parent_session_id":"parent","agent_id":"a",
               "type_name":"self","enable_write_tools":true,"enable_mcp_tools":true}),
    );
    hub.restore_workflow_agent_identities();
    let child = hub.session_info(&meta.id).unwrap().meta;
    assert!(child.is_orchestrated_child());
    assert!(child.closing);
    assert!(child.workflow_agent_policy.is_none());
    assert!(fenced(&hub, &child));
    let defaults = CapabilityPolicy::defaults(&Config::defaults(Scope::Service), &child);
    let effective = defaults.effective(Some(&current), &child, fenced(&hub, &child));
    assert!(!effective.commands && !effective.swarm);
}

#[test]
fn retired_orchestration_preserves_explicit_off_across_edits() {
    let raw = json!({"schema":1,"revision":4,"subagents":false,"workflows":false});
    let current = decode(Some(raw.clone())).unwrap();
    let update: Update =
        serde_json::from_value(json!({"revision":4,"values":{"swarm":false}})).unwrap();
    let proposed = update.apply(Some(&current)).unwrap();
    let saved = stored_override(&proposed, Some(&raw));
    assert_eq!(
        saved,
        json!({"schema":1,"revision":4,"subagents":false,"workflows":false,"swarm":false})
    );
    for key in ["subagents", "workflows"] {
        let update: Update =
            serde_json::from_value(json!({"revision":4,"values":{(key):true}})).unwrap();
        assert!(update.apply(Some(&current)).is_err());
        assert!(json!(proposed).get(key).is_none());
    }
}
