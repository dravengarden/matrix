use super::*;

fn child(id: &str) -> SessionRegistration {
    let binding = crate::execution_environment::ManagedChildV1 {
        schema: 1,
        phase: "managed_child".into(),
        session_id: id.into(),
        parent_session_id: "parent".into(),
        machine_id: "hawk".into(),
        workspace_id: "project".into(),
        cwd: "/owned/managed/child/workspace".into(),
        profile: cowboy_provider_sdk::ManagedRuntimeProfile::ReadOnlyV1,
    };
    SessionRegistration {
        id: id.to_owned(),
        provider: "codex".to_owned(),
        provider_version: "3.4.0".to_owned(),
        provider_generation_digest: "generation".to_owned(),
        provider_account_id: crate::provider_account::ProviderAccountId::default(),
        provider_auth_generation: None,
        provider_behavior: None,
        machine_id: "hawk".to_owned(),
        workspace_id: None,
        workspace_name: None,
        workspace_source_path: None,
        execution_binding: Some(crate::execution_environment::ExecutionBinding::from_record(
            serde_json::to_value(binding).unwrap(),
        )),
        cwd: "/owned/managed/child/workspace".to_owned(),
        title: "child".to_owned(),
        origin: SessionOrigin::Api,
        system: false,
        owner_user_id: None,
        owner_username: None,
    }
}

fn update(kind: &str, text: &str) -> Event {
    Event::Update {
        update: serde_json::json!({"sessionUpdate": kind, "content": {"type":"text","text": text}}),
    }
}

#[test]
fn a_bound_session_settles_on_its_surviving_workers_release_before_acceptance() {
    let hub = Hub::new();
    let registration = child("bound");
    let binding = registration.execution_binding.clone();
    hub.create_session(registration);
    hub.set_agent_session_id("bound", "native-thread".to_owned());
    let meta = hub.session_info("bound").unwrap().meta;
    let mut worker = super::runtime_reconciliation_tests::worker_snapshot("bound", "epoch-1");
    worker.agent_session_id.clone_from(&meta.agent_session_id);
    worker.launch = Some(crate::runtime_wire::StartSession {
        account_scope: None,
        agent_no: None,
        session_id: meta.id.clone(),
        provider: meta.provider.clone(),
        provider_version: "3.3.0".to_owned(),
        provider_generation_digest: "older-generation".to_owned(),
        provider_account_id: meta.provider_account_id.clone(),
        provider_auth_generation: meta.provider_auth_generation,
        provider_credential_auth_generation: None,
        provider_behavior: None,
        cwd: meta.cwd.clone(),
        agent_session_id: meta.agent_session_id.clone(),
        system: false,
        context_window: None,
        auto_compact_token_limit: None,
        cache_protection: None,
        generation: "worker-generation".to_owned(),
        fallback_for: None,
        adopt_only: false,
        execution_binding: None,
        extensions: None,
        mcp_plan: None,
        native_fork: None,
        subagent_policy: None,
        swarm_policy: None,
        workflow_agent_policy: None,
        delegation_launch: None,
        initial_config_preferences: None,
    });
    // An owner on another placement is neither adopted nor reconciled.
    hub.reconcile_provider_release(&worker);
    assert_eq!(
        hub.session_info("bound").unwrap().meta.provider_version,
        "3.4.0"
    );
    assert!(!hub.accept_runtime_snapshot(&worker, false));

    // The record ran ahead of the live worker; its owner defines the
    // release, and only then does the acceptance fence admit it.
    worker.launch.as_mut().unwrap().execution_binding = binding;
    assert!(!hub.accept_runtime_snapshot(&worker, false));
    hub.reconcile_provider_release(&worker);
    let settled = hub.session_info("bound").unwrap().meta;
    assert_eq!(settled.provider_version, "3.3.0");
    assert_eq!(settled.provider_generation_digest, "older-generation");
    assert!(hub.accept_runtime_snapshot(&worker, false));
}

#[test]
fn a_crashed_managed_child_is_never_reloaded_onto_another_provider_release() {
    // 2026-10-29: Provider updates restarted failed review children whose
    // Hawk execution lifetimes were lost; each replacement only crashed.
    let hub = Hub::new();
    hub.create_session(child("crashed-child"));
    hub.set_status("crashed-child", Status::Crashed, Some("lost".to_owned()));
    let before = hub.session_info("crashed-child").unwrap().meta;
    let behavior = crate::provider::legacy_behavior("codex");

    let error = hub
        .begin_provider_reload(&before, "3.5.0", "newer", &behavior, false, None)
        .expect_err("a managed child keeps its release");

    assert!(error.contains("managed child"), "{error}");
    let after = hub.session_info("crashed-child").unwrap().meta;
    assert_eq!(after.status, Status::Crashed);
    assert_eq!(after.provider_version, "3.4.0");
    assert_eq!(after.provider_generation_digest, "generation");
}

#[test]
fn an_exited_worker_never_undoes_a_dormant_re_pin() {
    let hub = Hub::new();
    let registration = child("dormant");
    let binding = registration.execution_binding.clone();
    hub.create_session(registration);
    hub.set_agent_session_id("dormant", "native-thread".to_owned());
    let meta = hub.session_info("dormant").unwrap().meta;
    let mut worker = super::runtime_reconciliation_tests::worker_snapshot("dormant", "epoch-1");
    worker.state = WorkerState::Exited;
    worker.agent_session_id.clone_from(&meta.agent_session_id);
    worker.launch = Some(crate::runtime_wire::StartSession {
        account_scope: None,
        agent_no: None,
        session_id: meta.id.clone(),
        provider: meta.provider.clone(),
        provider_version: "3.3.0".to_owned(),
        provider_generation_digest: "older-generation".to_owned(),
        provider_account_id: meta.provider_account_id.clone(),
        provider_auth_generation: meta.provider_auth_generation,
        provider_credential_auth_generation: None,
        provider_behavior: None,
        cwd: meta.cwd.clone(),
        agent_session_id: meta.agent_session_id.clone(),
        system: false,
        context_window: None,
        auto_compact_token_limit: None,
        cache_protection: None,
        generation: "worker-generation".to_owned(),
        fallback_for: None,
        adopt_only: false,
        execution_binding: binding,
        extensions: None,
        mcp_plan: None,
        native_fork: None,
        subagent_policy: None,
        swarm_policy: None,
        workflow_agent_policy: None,
        delegation_launch: None,
        initial_config_preferences: None,
    });

    hub.reconcile_provider_release(&worker);
    assert_eq!(
        hub.session_info("dormant").unwrap().meta.provider_version,
        "3.4.0"
    );
    worker.state = WorkerState::Crashed;
    hub.reconcile_provider_release(&worker);
    assert_eq!(
        hub.session_info("dormant").unwrap().meta.provider_version,
        "3.4.0"
    );
}

#[test]
fn client_entry_points_cannot_prompt_a_managed_child() {
    let hub = Hub::new();
    hub.create_session(child("child"));
    hub.submit(
        "child",
        "injected".into(),
        Vec::new(),
        Some("client-1".into()),
        &crate::prompt_origin::RequestCaller::Person,
    );
    assert!(!hub.force_submit(
        "child",
        "forced".into(),
        Vec::new(),
        None,
        true,
        &crate::prompt_origin::RequestCaller::Person
    ));
    hub.add_draft(
        "child",
        "draft".into(),
        Vec::new(),
        None,
        &crate::prompt_origin::RequestCaller::Person,
    );
    hub.activate_all_drafts("child", &crate::prompt_origin::RequestCaller::Person);
    let turn = hub.managed_turn("child", 0).unwrap();
    assert!(!turn.prompted);
    hub.submit_managed_prompt("child", "call-1", "review".into());
    assert!(hub.managed_turn("child", 0).unwrap().prompted);
}

#[test]
fn a_withdrawn_managed_prompt_never_reaches_a_worker() {
    let hub = Hub::new();
    hub.create_session(child("child"));
    hub.set_status("child", Status::Running, None);
    hub.submit_managed_prompt("child", "call-1", "review".into());
    assert!(hub.managed_turn("child", 0).unwrap().prompted);
    assert_eq!(
        hub.queued_managed_calls(),
        [("child".to_owned(), "parent".to_owned(), "call-1".to_owned())]
    );
    // A client cannot edit it, and another call's id leaves it alone.
    let queued = hub.inner.sessions.lock()["child"].queue[0].id.clone();
    assert!(!hub.client_edit(
        "child",
        &queued,
        "other".into(),
        Vec::new(),
        &crate::prompt_origin::RequestCaller::Person
    ));
    assert!(!hub.client_edit(
        "child",
        &queued,
        String::new(),
        Vec::new(),
        &crate::prompt_origin::RequestCaller::Person
    ));
    assert!(!hub.discard_managed_prompt("child", "call-2"));
    assert!(hub.managed_turn("child", 0).unwrap().prompted);
    assert!(hub.discard_managed_prompt("child", "call-1"));
    assert!(!hub.managed_turn("child", 0).unwrap().prompted);
    assert!(hub.queued_managed_calls().is_empty());
    assert_eq!(
        hub.drain_decision_for("child", false, false),
        Some(crate::matrix_session_rules::queue::Decision::Empty)
    );
}

#[test]
fn a_dormant_managed_child_is_never_re_pinned() {
    let hub = Hub::new();
    hub.create_session(child("child"));
    hub.set_agent_session_id("child", "native-thread".to_owned());
    hub.set_status("child", Status::Exited, None);
    let before = hub.session_info("child").unwrap().meta;
    let behavior = crate::provider::legacy_behavior("codex");
    for missing in [false, true] {
        let refused = if missing {
            hub.note_provider_generation_missing("child");
            hub.repin_missing_provider(&before, "9.9.9", "newer", &behavior)
        } else {
            hub.repin_dormant_provider(&before, "9.9.9", "newer", &behavior, None)
        };
        assert!(refused.unwrap_err().contains("managed child"));
        let after = hub.session_info("child").unwrap().meta;
        assert_eq!(after.provider_version, "3.4.0");
        assert_eq!(after.provider_generation_digest, "generation");
    }
}

#[test]
fn managed_turn_returns_the_final_message_after_its_last_tool_update() {
    let hub = Hub::new();
    hub.create_session(child("child"));
    hub.push("child", update("agent_message_chunk", "previous call"));
    hub.push(
        "child",
        Event::TurnEnd {
            usage: None,
            stop_reason: "end_turn".into(),
        },
    );
    let cursor = hub.last_event_seq("child").unwrap();
    hub.push("child", update("user_message_chunk", "review"));
    hub.push("child", update("agent_message_chunk", "I will inspect"));
    hub.push(
        "child",
        Event::Update {
            update: serde_json::json!({"sessionUpdate":"tool_call","toolCallId":"t"}),
        },
    );
    hub.push("child", update("agent_message_chunk", "{\"verdict\":"));
    hub.push("child", update("agent_message_chunk", "\"approve\"}"));
    let running = hub.managed_turn("child", cursor).unwrap();
    assert!(running.prompted && running.stop_reason.is_none());
    hub.push(
        "child",
        Event::TurnEnd {
            usage: None,
            stop_reason: "end_turn".into(),
        },
    );
    let ended = hub.managed_turn("child", cursor).unwrap();
    assert_eq!(ended.stop_reason.as_deref(), Some("end_turn"));
    assert_eq!(ended.final_text, "{\"verdict\":\"approve\"}");
    assert!(hub.managed_turn("missing", 0).is_none());
}

#[test]
fn managed_turn_does_not_prepend_commentary_to_a_distinct_final_message() {
    let hub = Hub::new();
    hub.create_session(child("child"));
    for (message_id, text) in [
        (Some("progress"), "The probes confirm the defect.\n"),
        (Some("answer"), "{\"verdict\":"),
        (Some("answer"), "\"needs-attention\""),
        // Some adapters omit an ID on subsequent chunks of the same message.
        (None, "}"),
    ] {
        hub.push(
            "child",
            Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": "agent_message_chunk",
                    "messageId": message_id,
                    "content": {"type": "text", "text": text},
                }),
            },
        );
        hub.push("child", update("agent_thought_chunk", "internal"));
    }
    hub.push(
        "child",
        Event::TurnEnd {
            usage: None,
            stop_reason: "end_turn".into(),
        },
    );
    // A later turn must never replace this call's result.
    hub.push("child", update("agent_message_chunk", "next turn"));
    let turn = hub.managed_turn("child", 0).unwrap();
    assert_eq!(turn.final_text, "{\"verdict\":\"needs-attention\"}");
    assert!(serde_json::from_str::<serde_json::Value>(&turn.final_text).is_ok());
}

#[test]
fn managed_turn_keeps_its_final_message_across_a_trailing_notice() {
    let hub = Hub::new();
    hub.create_session(child("child"));
    hub.push("child", update("user_message_chunk", "review"));
    hub.push(
        "child",
        update("agent_message_chunk", "{\"verdict\":\"approve\"}"),
    );
    hub.push(
        "child",
        Event::Update {
            update: serde_json::json!({
                "sessionUpdate": "notice",
                "severity": "warning",
                "title": "Model fallback",
            }),
        },
    );
    hub.push(
        "child",
        Event::TurnEnd {
            usage: None,
            stop_reason: "end_turn".into(),
        },
    );
    let turn = hub.managed_turn("child", 0).unwrap();
    assert_eq!(turn.final_text, "{\"verdict\":\"approve\"}");
}

#[test]
fn managed_turn_usage_is_scoped_to_the_first_end_after_its_cursor() {
    let hub = Hub::new();
    hub.create_session(child("child"));
    let usage = crate::agent_model::TurnUsage::from_acp(
        &agent_client_protocol::v1::schema::Usage::new(100, 90, 10),
    )
    .unwrap();
    let end = |usage| Event::TurnEnd {
        stop_reason: "end_turn".into(),
        usage,
    };
    hub.push("child", end(Some(usage)));
    let cursor = hub.last_event_seq("child").unwrap();
    // A missing usage report stays unknown; never borrow an adjacent turn.
    hub.push("child", end(None));
    let next_cursor = hub.last_event_seq("child").unwrap();
    hub.push("child", end(Some(usage)));
    assert_eq!(hub.managed_turn("child", cursor).unwrap().usage, None);
    assert_eq!(
        hub.managed_turn("child", next_cursor).unwrap().usage,
        Some(usage)
    );
}

#[tokio::test]
async fn a_managed_prompt_is_never_an_owner_send() {
    // An explicit dispatch clears an account's ended rate limit for every
    // session; only an owner's send may do that.
    let hub = Hub::new();
    hub.create_session(child("child"));
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    hub.set_dispatch_tx(tx);
    hub.set_status("child", Status::Running, None);
    hub.submit_managed_prompt("child", "call-1", "question".into());
    let req = rx.try_recv().expect("an idle child dispatches at once");
    assert!(!req.explicit);
}

#[test]
fn managed_turn_keeps_its_final_message_across_a_marked_late_tool_event() {
    for (provider, version, marked, kept) in [
        ("antigravity", "0.2.15", true, true),
        ("antigravity", "0.2.15", false, false),
        // 0.2.14 forwards native metadata unstripped: no marker is trusted.
        ("antigravity", "0.2.14", true, false),
        // Only Antigravity's proxy may mark an event.
        ("codex", "3.6.19", true, false),
    ] {
        let mut late = serde_json::json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "late",
            "status": "completed",
        });
        if marked {
            late["_meta"] = serde_json::json!({"cowboy.dev/afterAnswer": true});
        }
        let hub = Hub::new();
        let mut registration = child("child");
        registration.provider = provider.to_owned();
        registration.provider_version = version.to_owned();
        hub.create_session(registration);
        hub.push("child", update("user_message_chunk", "review"));
        hub.push(
            "child",
            update("agent_message_chunk", "{\"verdict\":\"approve\"}"),
        );
        hub.push("child", Event::Update { update: late });
        hub.push(
            "child",
            Event::TurnEnd {
                usage: None,
                stop_reason: "end_turn".into(),
            },
        );
        let turn = hub.managed_turn("child", 0).unwrap();
        // Unmarked, a tool event still ends the answer before it.
        let expected = if kept {
            "{\"verdict\":\"approve\"}"
        } else {
            ""
        };
        assert_eq!(turn.final_text, expected, "{provider} marked={marked}");
    }
}

/// Calls whose child has moved read the turn from the transcript instead.
#[tokio::test]
async fn the_stored_turn_reads_like_the_one_in_memory() {
    use rand::{Rng as _, SeedableRng as _, rngs::StdRng};
    let store = crate::store::Store::connect("sqlite::memory:", std::env::temp_dir())
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let usage = crate::agent_model::TurnUsage::from_acp(
        &agent_client_protocol::v1::schema::Usage::new(100, 90, 10),
    );
    let (mut ended, mut images, mut answers) = (0, 0, 0);
    for seed in 0..80 {
        let id = format!("child-{seed}");
        let hub = Hub::new();
        let mut meta = child(&id);
        if seed % 2 == 0 {
            meta.provider = "antigravity".into();
            meta.provider_version = "0.2.15".into();
        }
        let mut row = crate::store::fixtures::session(&id);
        row.provider.clone_from(&meta.provider);
        row.provider_version.clone_from(&meta.provider_version);
        hub.create_session(meta);
        store.insert_session(&row).await.unwrap();
        hub.push(&id, update("agent_message_chunk", "the turn before"));
        let mut rng = StdRng::seed_from_u64(seed);
        for step in 0..rng.gen_range(5..40) {
            let text = format!("{step} ");
            let event = match rng.gen_range(0..12) {
                0..=3 => update("agent_message_chunk", &text),
                4 | 5 => Event::Update {
                    update: serde_json::json!({
                        "sessionUpdate": "agent_message_chunk",
                        "messageId": (["a", "b"][rng.gen_range(0..2)]),
                        "content": {"type": "text", "text": text},
                    }),
                },
                6 => update("agent_thought_chunk", &text),
                7 => update("notice", &text),
                8 => Event::Update {
                    update: serde_json::json!({
                        "sessionUpdate": "tool_call_update", "toolCallId": "t",
                        "_meta": {"cowboy.dev/afterAnswer": true},
                    }),
                },
                9 => {
                    let mut image = serde_json::json!({
                        "sessionUpdate": "tool_call_update", "toolCallId": text,
                        "status": "completed",
                    });
                    image[crate::managed_calls::media::ARTIFACT_MARKER] = true.into();
                    Event::Update { update: image }
                }
                10 => update("user_message_chunk", &text),
                _ => Event::TurnEnd {
                    stop_reason: ["end_turn", "cancelled"][rng.gen_range(0..2)].into(),
                    usage: usage.filter(|_| rng.gen_bool(0.5)),
                },
            };
            hub.push(&id, event);
        }
        let log = hub.inspect_session(&id, |s| s.log.to_vec()).unwrap();
        store
            .upsert_event_batch(&log, &std::collections::HashMap::new())
            .await
            .unwrap();
        for after in 0..log.last().unwrap().seq {
            let memory = hub.managed_turn(&id, after).unwrap();
            let stored = store.call_turn(&id, after + 1).await.unwrap();
            assert_eq!(stored.stop_reason, memory.stop_reason, "{id} after {after}");
            assert_eq!(stored.final_text, memory.final_text, "{id} after {after}");
            assert_eq!(stored.generated_images, memory.generated_images);
            assert_eq!(stored.usage, memory.usage);
            ended += usize::from(stored.stop_reason.is_some());
            images += stored.generated_images.len();
            answers += usize::from(!stored.final_text.is_empty());
        }
    }
    assert!(ended > 50 && images > 50 && answers > 50);
}
