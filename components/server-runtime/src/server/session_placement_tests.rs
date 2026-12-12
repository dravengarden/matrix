#[test]
fn matrix_pi_anthropic_runs_only_on_the_pinned_machine() {
    for (provider, pins, expected) in [
        ("matrix-pi-anthropic", vec![], None),
        (
            "matrix-pi-anthropic",
            vec!["matrix-pi-anthropic=ovh"],
            Some("ovh"),
        ),
        ("claude-code", vec!["claude-code=ovh"], Some("ovh")),
        (
            "antigravity",
            vec!["antigravity=hawk", "antigravity=falcon"],
            Some("hawk"),
        ),
    ] {
        let supervisor = supervisor_with_runtime_policy(&["*=@execution", "*=ovh"], &pins);
        let req = serde_json::from_value(json!({"provider":provider,"machine_id":"hawk"})).unwrap();
        let machines = ["hawk", "ovh"].map(|id| runtime_machine(id, provider));
        let selected = select_runtime(
            &req,
            &ResolvedDefaults::default(),
            None,
            &supervisor,
            &project_policy(None),
            &machines,
            &CandidateLiveness {
                connected: &|_| true,
                fenced: &|_| false,
                full: &|_| false,
            },
        );
        assert_eq!(selected.as_deref(), expected);
    }
}

#[test]
fn execution_required_provider_refuses_colocated_and_unbound() {
    let source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(include_str!(
        "../../../../plugins/matrix-pi-anthropic/provider.json"
    ))
    .unwrap();
    let runtime = source.compile().unwrap().runtime;
    for target in [Some("ovh"), None, Some("local")] {
        assert_eq!(
            runtime.check_execution_target("ovh", target),
            Err("execution_target_required")
        );
    }
    for target in ["hawk", "falcon"] {
        assert!(runtime.check_execution_target("ovh", Some(target)).is_ok());
    }
}
