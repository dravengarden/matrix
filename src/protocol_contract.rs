//! Cross-language wire discriminant contract.

use std::collections::BTreeSet;

fn snake_case(name: &str) -> String {
    let mut output = String::new();
    for (index, character) in name.chars().enumerate() {
        if character.is_uppercase() {
            if index > 0 {
                output.push('_');
            }
            output.extend(character.to_lowercase());
        } else {
            output.push(character);
        }
    }
    output
}

fn rust_tags(enum_name: &str) -> BTreeSet<String> {
    let file = syn::parse_file(include_str!("core.rs")).expect("core.rs parses");
    file.items
        .iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == enum_name => Some(
                item.variants
                    .iter()
                    .map(|variant| snake_case(&variant.ident.to_string()))
                    .collect(),
            ),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing Rust enum {enum_name}"))
}

fn typescript_tags(type_name: &str, end_marker: &str) -> BTreeSet<String> {
    let source = include_str!("../web/src/protocol.ts");
    let start = format!("export type {type_name} =");
    let section = source
        .split_once(&start)
        .unwrap_or_else(|| panic!("missing TypeScript union {type_name}"))
        .1
        .split_once(end_marker)
        .unwrap_or_else(|| panic!("missing end marker for TypeScript union {type_name}"))
        .0;
    section
        .match_indices("type: \"")
        .filter_map(|(index, marker)| {
            let rest = &section[index + marker.len()..];
            rest.split_once('"').map(|(tag, _)| tag.to_owned())
        })
        .collect()
}

#[test]
fn inbound_tags_match_typescript() {
    assert_eq!(
        rust_tags("Inbound"),
        typescript_tags("Inbound", "// End of Inbound wire union.")
    );
}

#[test]
fn outbound_tags_match_typescript() {
    assert_eq!(
        rust_tags("Outbound"),
        typescript_tags("Outbound", "export interface SessionBootstrapResponse")
    );
}

#[test]
fn event_field_serialization_matches_typescript_fixtures() {
    use crate::core::{Event, Status};

    let events = vec![
        Event::Update {
            update: serde_json::json!({
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "hello"}
            }),
        },
        Event::PermissionRequest {
            request_id: "p1".to_owned(),
            tool_call: serde_json::json!({"title": "Shell"}),
            options: serde_json::json!([]),
        },
        Event::PermissionResolved {
            request_id: "p1".to_owned(),
            option_id: None,
        },
        Event::Lifecycle {
            status: Status::Running,
            detail: None,
        },
        Event::TurnEnd {
            usage: None,
            stop_reason: "end_turn".to_owned(),
        },
    ];
    let values = events
        .into_iter()
        .map(|event| serde_json::to_value(event).expect("serialize event"))
        .collect::<Vec<_>>();
    assert_eq!(values[1]["request_id"], "p1");
    assert!(values[2]["option_id"].is_null());
    assert_eq!(values[3]["status"], "running");
    assert_eq!(values[4]["stop_reason"], "end_turn");
}

#[test]
fn session_meta_owner_fields_are_optional_on_the_wire() {
    let mut meta = sample_session_meta();
    let absent = serde_json::to_value(&meta).expect("serialize unowned session");
    assert!(absent.get("owner_user_id").is_none());
    assert!(absent.get("owner_username").is_none());

    meta.owner_user_id = Some("0123456789abcdef0123456789abcdef".to_owned());
    meta.owner_username = Some("draven".to_owned());
    let present = serde_json::to_value(&meta).expect("serialize owned session");
    assert_eq!(present["owner_user_id"], "0123456789abcdef0123456789abcdef");
    assert_eq!(present["owner_username"], "draven");

    let source = include_str!("../web/src/protocol.ts");
    assert!(source.contains("owner_user_id?: string;"));
    assert!(source.contains("owner_username?: string;"));
}

#[test]
fn session_meta_sidebar_parent_fields_are_optional_on_the_wire() {
    use crate::model::SessionParentRelation;

    let mut meta = sample_session_meta();
    let legacy = serde_json::to_value(&meta).unwrap();
    for field in [
        "parent_session_id",
        "sidebar_parent_id",
        "trashed_with",
        "trash_kept",
        "parent_relation",
        "delegation_task_id",
        "startup_failed",
        "history_unavailable",
        "sidebar_detached",
    ] {
        assert!(legacy.get(field).is_none(), "{field}");
    }
    let restored: crate::model::SessionMeta = serde_json::from_value(legacy).unwrap();
    assert!(restored.parent_session_id.is_none());
    assert!(restored.sidebar_parent_id.is_none());
    assert!(restored.trashed_with.is_none());
    assert!(restored.parent_relation.is_none());
    assert!(restored.delegation_task_id.is_none());
    assert!(!restored.startup_failed);
    assert!(!restored.sidebar_detached);

    meta.parent_session_id = Some("planner".into());
    meta.sidebar_parent_id = Some("continuation".into());
    meta.trashed_with = Some("batch-root".into());
    meta.trash_kept = true;
    meta.parent_relation = Some(SessionParentRelation::Delegation);
    meta.delegation_task_id = Some("t1".into());
    meta.sidebar_detached = true;
    meta.forked_from = Some("fork-source".into());
    let wire = serde_json::to_value(meta.clone().for_client()).unwrap();
    assert_eq!(wire["parent_session_id"], "planner");
    assert_eq!(wire["sidebar_parent_id"], "continuation");
    assert_eq!(wire["trashed_with"], "batch-root");
    assert_eq!(wire["trash_kept"], true);
    assert_eq!(wire["parent_relation"], "delegation");
    assert_eq!(wire["delegation_task_id"], "t1");
    assert_eq!(wire["sidebar_detached"], true);
    assert_eq!(wire["forked_from"], "fork-source");
    let restored: crate::model::SessionMeta = serde_json::from_value(wire).unwrap();
    assert_eq!(restored.parent_relation, meta.parent_relation);
    assert_eq!(restored.sidebar_parent_id, meta.sidebar_parent_id);
    assert_eq!(restored.trashed_with, meta.trashed_with);
    assert!(restored.sidebar_detached);
    meta.forked_from = None;
    meta.status = crate::core::Status::Crashed;
    meta.startup_failed = true;
    let wire = serde_json::to_value(meta.clone().for_client()).unwrap();
    assert_eq!(wire["startup_failed"], true);
    assert!(
        serde_json::from_value::<crate::model::SessionMeta>(wire)
            .unwrap()
            .startup_failed
    );
    meta.parent_relation = Some(SessionParentRelation::Spawned);
    assert_eq!(
        serde_json::to_value(meta).unwrap()["parent_relation"],
        "spawned"
    );
}

#[test]
fn session_meta_creation_stamp_is_optional_and_round_trips() {
    let mut meta = sample_session_meta();
    let legacy = serde_json::to_value(&meta).unwrap();
    assert!(legacy.get("created_at_ms").is_none());
    assert!(
        serde_json::from_value::<crate::model::SessionMeta>(legacy)
            .unwrap()
            .created_at_ms
            .is_none()
    );
    meta.created_at_ms = Some(1_700_000_000_123);
    let value = serde_json::to_value(meta.for_client()).unwrap();
    assert_eq!(value["created_at_ms"], 1_700_000_000_123_i64);
    assert_eq!(
        serde_json::from_value::<crate::model::SessionMeta>(value)
            .unwrap()
            .created_at_ms,
        Some(1_700_000_000_123)
    );
}

#[test]
fn session_meta_passive_background_tasks_are_optional_on_the_wire() {
    let mut meta = sample_session_meta();
    let legacy = serde_json::to_value(&meta).unwrap();
    assert!(legacy.get("passive_background_tasks").is_none());
    assert_eq!(
        serde_json::from_value::<crate::model::SessionMeta>(legacy)
            .unwrap()
            .passive_background_tasks,
        0
    );

    meta.background_tasks = 2;
    meta.passive_background_tasks = 1;
    let wire = serde_json::to_value(meta.for_client()).unwrap();
    assert_eq!(wire["background_tasks"], 2);
    assert_eq!(wire["passive_background_tasks"], 1);
    let restored = serde_json::from_value::<crate::model::SessionMeta>(wire).unwrap();
    assert_eq!(restored.background_tasks, 2);
    assert_eq!(restored.passive_background_tasks, 1);
}

#[test]
fn short_ids_and_legacy_ids_pass_existing_wire_validators() {
    for id in [
        "sess-1700000123456",
        "sess-abcde234",
        "sess-12345678",
        "asess_0123456789abcdef0123456789abcdef",
        "asess-abcde234",
    ] {
        assert!(crate::web_push::safe_session_id(id), "{id}");
        assert!(crate::managed_calls::valid_id(id), "{id}");
        assert!(
            crate::runtime_wire::SubagentLaunchPolicy {
                parent_session_id: id.to_owned(),
                enable_write_tools: false,
                enable_mcp_tools: false,
            }
            .validate()
            .is_ok(),
            "{id}"
        );
    }
    for id in [
        "call-0123456789abcdef01234567",
        "call-zzzzzzzz",
        "grant-0123456789abcdef01234567",
        "grant-01234567",
        "sub-0123456789abcdef0123456789abcdef",
        "sub-abcdefgh",
        "bg-0123456789abcdef0123456789abcdef",
        "bg-23456789",
        "auto_0123456789abcdef0123456789abcdef",
        "auto-abc123",
        "arun_0123456789abcdef0123456789abcdef",
        "arun-abcde23456",
        "f-1eea4d47-17ad-4f45-acfb-314159265358",
        "f-zw1234",
        "op-1eea4d47-17ad-4f45-acfb-314159265358",
        "op-0123456789",
    ] {
        assert!(crate::managed_calls::valid_id(id), "{id}");
    }
}

/// An unowned session as the Controller lists it.
fn sample_session_meta() -> crate::model::SessionMeta {
    use crate::core::{SessionMeta, SessionOrigin, Status};

    SessionMeta {
        active_agent_no: 1,
        agent_count: 1,
        continued_from: None,
        handoff_resumed: false,
        forked_from: None,
        parent_session_id: None,
        sidebar_parent_id: None,
        trashed_with: None,
        trash_kept: false,
        parent_relation: None,
        delegation_task_id: None,
        startup_failed: false,
        history_unavailable: None,
        sidebar_detached: false,
        trigger: None,
        id: "sess-1".to_owned(),
        created_at_ms: None,
        provider: "codex".to_owned(),
        provider_version: String::new(),
        provider_generation_digest: String::new(),
        provider_account_id: crate::provider_account::ProviderAccountId::default(),
        provider_auth_generation: None,
        provider_behavior: None,
        machine_id: "local".to_owned(),
        workspace_id: None,
        workspace_name: None,
        workspace_source_path: None,
        execution_binding: None,
        cwd: "/tmp".to_owned(),
        title: "owner stamp".to_owned(),
        status: Status::Starting,
        origin: SessionOrigin::Web,
        agent_session_id: None,
        paused: false,
        closing: false,
        system: false,
        subagent_parent_id: None,
        subagent_policy: None,
        swarm_id: None,
        swarm_coordinator_id: None,
        swarm_member_id: None,
        swarm_member_name: None,
        swarm_policy: None,
        workflow_id: None,
        workflow_parent_id: None,
        workflow_agent_id: None,
        workflow_agent_policy: None,
        context_used: 0,
        context_size: 0,
        usage: None,
        awaiting: None,
        attention: Default::default(),
        background_tasks: 0,
        passive_background_tasks: 0,
        worker_pinned: false,
        supports_current_turn: false,
        btw: None,
        wrap_up_steering: false,
        recoverable_live_worker: false,
        provider_update: None,
        provider_update_available: None,
        resource_wait: None,
        resource_wait_kind: None,
        resource_wait_action: None,
        prompts_held_since_ms: None,
        next_schedule_ms: None,
        owner_user_id: None,
        owner_username: None,
        trashed_at_ms: None,
    }
}

/// A session whose start the Machine refused, as a client gets it.
fn refused_start() -> crate::model::SessionMeta {
    use crate::core::wait_reason::{OTHER_RELEASE, action, kind};
    let mut meta = sample_session_meta();
    meta.status = crate::core::Status::Exited;
    meta.resource_wait = Some(OTHER_RELEASE.to_owned());
    meta.resource_wait_kind = kind(OTHER_RELEASE);
    meta.resource_wait_action = action(OTHER_RELEASE);
    meta
}

/// The waits as clients read them that were released before
/// `resource_wait_action`. Frozen: one value that is not here costs such a
/// client the whole session list, and nobody can update them all at once.
#[test]
fn released_clients_read_every_session_beside_a_refused_start() {
    #[derive(serde::Deserialize, Debug, PartialEq)]
    #[serde(rename_all = "snake_case")]
    enum ReleasedKind {
        StartTurn,
        Transient,
        Stopped,
    }
    #[derive(serde::Deserialize)]
    struct ReleasedWait {
        #[serde(default)]
        resource_wait: Option<String>,
        #[serde(default)]
        resource_wait_kind: Option<ReleasedKind>,
    }
    use crate::core::wait_reason::OTHER_RELEASE;
    let list = serde_json::to_value([sample_session_meta(), refused_start()]).unwrap();
    let read: Vec<ReleasedWait> = serde_json::from_value(list.clone()).unwrap();
    assert_eq!(read.len(), 2);
    assert_eq!(read[1].resource_wait.as_deref(), Some(OTHER_RELEASE));
    assert_eq!(
        read[1].resource_wait_kind, None,
        "each kind says a falsehood"
    );

    // Whatever else such a client reads is as before.
    let mut rest = list[1].clone();
    let added = rest.as_object_mut().unwrap().remove("resource_wait_action");
    assert_eq!(added, Some(serde_json::json!("reload")));
    let mut plain = refused_start();
    plain.resource_wait_action = None;
    assert_eq!(rest, serde_json::to_value(plain).unwrap());

    // From now on a later value costs no more than itself.
    let mut later = list;
    later[1]["resource_wait_kind"] = "later".into();
    later[1]["resource_wait_action"] = "later".into();
    let read: Vec<crate::model::SessionMeta> = serde_json::from_value(later).unwrap();
    assert_eq!(read[1].resource_wait.as_deref(), Some(OTHER_RELEASE));
    assert!(read[1].resource_wait_kind.is_none() && read[1].resource_wait_action.is_none());
}

/// Rust-serialized wire fixtures for the web's hand-written protocol types.
/// `tools/generate-protocol-fixtures.ts` turns the checked-in JSON into a
/// module whose literals must satisfy `web/src/protocol.ts`, so the web
/// typecheck rejects a field, tag or nullability the TypeScript mirror lacks.
/// Every variant appears with each optional field present, absent and null.
/// Regenerate with `COWBOY_UPDATE_CONTRACTS=1 cargo test protocol_fixtures`.
fn event_fixtures() -> Vec<(&'static str, crate::core::Event)> {
    use crate::core::{Event, Status};
    let mut fixtures = vec![
        (
            "update",
            Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "hello"}
                }),
            },
        ),
        (
            "permission_request",
            Event::PermissionRequest {
                request_id: "p1".to_owned(),
                tool_call: serde_json::json!({"title": "Shell"}),
                options: serde_json::json!([
                    {"optionId": "allow", "name": "Allow", "kind": "allow_once"}
                ]),
            },
        ),
        (
            "permission_resolved_selected",
            Event::PermissionResolved {
                request_id: "p1".to_owned(),
                option_id: Some("allow".to_owned()),
            },
        ),
        (
            "permission_resolved_cancelled",
            Event::PermissionResolved {
                request_id: "p1".to_owned(),
                option_id: None,
            },
        ),
        (
            "turn_end_without_usage",
            Event::TurnEnd {
                stop_reason: "end_turn".to_owned(),
                usage: None,
            },
        ),
        (
            "turn_end_with_usage",
            Event::TurnEnd {
                stop_reason: "end_turn".to_owned(),
                usage: Some(crate::agent_model::TurnUsage {
                    total_tokens: 1200,
                    input_tokens: 1000,
                    output_tokens: 200,
                    cached_input_tokens: Some(900),
                    uncached_input_tokens: Some(100),
                    cache_write_tokens: None,
                    reasoning_tokens: Some(50),
                }),
            },
        ),
    ];
    for (name, status) in [
        ("lifecycle_starting", Status::Starting),
        ("lifecycle_running", Status::Running),
        ("lifecycle_busy", Status::Busy),
        ("lifecycle_exited", Status::Exited),
        ("lifecycle_interrupted", Status::Interrupted),
    ] {
        fixtures.push((
            name,
            Event::Lifecycle {
                status,
                detail: None,
            },
        ));
    }
    fixtures.push((
        "lifecycle_crashed_with_detail",
        Event::Lifecycle {
            status: Status::Crashed,
            detail: Some("worker exited".to_owned()),
        },
    ));
    fixtures
}

/// Every Outbound variant as the Controller serializes it, with optional
/// fields present and absent.
fn outbound_fixtures() -> Vec<(&'static str, crate::core::Outbound)> {
    let mut fixtures = outbound_session_fixtures();
    fixtures.extend(outbound_control_fixtures());
    fixtures
}

/// Session list, bootstrap and transcript frames.
fn outbound_session_fixtures() -> Vec<(&'static str, crate::core::Outbound)> {
    use crate::core::{Envelope, Event, Outbound, Status};
    let envelope = |seq, event, cmid: Option<&str>| Envelope {
        session_id: "sess-1".to_owned(),
        seq,
        event,
        cmid: cmid.map(str::to_owned),
    };
    let mut owned = sample_session_meta();
    owned.owner_user_id = Some("0123456789abcdef0123456789abcdef".to_owned());
    owned.owner_username = Some("draven".to_owned());
    owned.awaiting = Some(crate::model::SessionAwaiting {
        delegations: 2,
        oldest_started_at_ms: 1_700_000_000_000,
        needs_owner: true,
        inputs: 3,
    });
    vec![
        (
            "auth_session",
            Outbound::AuthSession {
                session: serde_json::json!({"authenticated": true}),
            },
        ),
        (
            "client_capacity",
            Outbound::ClientCapacity {
                capacity: serde_json::json!({
                    "status": "waiting",
                    "position": 2,
                    "retry_after_ms": 5000,
                    "channel_limit": 4
                }),
            },
        ),
        (
            "sessions",
            Outbound::Sessions {
                sessions: vec![sample_session_meta(), owned],
            },
        ),
        (
            "sessions_with_a_refused_start",
            Outbound::Sessions {
                sessions: vec![
                    sample_session_meta(),
                    refused_start(),
                    sample_session_meta(),
                ],
            },
        ),
        (
            "session_updated",
            Outbound::SessionUpdated {
                session: Box::new(sample_session_meta()),
            },
        ),
        (
            "session_removed",
            Outbound::SessionRemoved {
                session_id: "sess-1".to_owned(),
            },
        ),
        (
            "machines",
            Outbound::Machines {
                revision: 7,
                machines: Vec::new(),
                resync: false,
            },
        ),
        ("bootstrap_complete", Outbound::BootstrapComplete),
        (
            "snapshot",
            Outbound::Snapshot {
                session_id: "sess-1".to_owned(),
                events: vec![envelope(
                    1,
                    Event::Lifecycle {
                        status: Status::Running,
                        detail: None,
                    },
                    None,
                )],
                reached_start: true,
            },
        ),
        (
            "event_with_cmid",
            Outbound::Event {
                envelope: envelope(
                    2,
                    Event::Update {
                        update: serde_json::json!({
                            "sessionUpdate": "user_message_chunk",
                            "content": {"type": "text", "text": "hi"}
                        }),
                    },
                    Some("cmid-1"),
                ),
            },
        ),
        (
            "event_without_cmid",
            Outbound::Event {
                envelope: envelope(
                    3,
                    Event::TurnEnd {
                        stop_reason: "end_turn".to_owned(),
                        usage: None,
                    },
                    None,
                ),
            },
        ),
    ]
}

/// Connection, sync, settings, usage and error frames.
fn outbound_control_fixtures() -> Vec<(&'static str, crate::core::Outbound)> {
    use crate::core::{CommandOutcome, Outbound};
    vec![
        (
            "btw_event",
            Outbound::BtwEvent {
                session_id: "s".into(),
                request_id: "r".into(),
                conversation_id: "c".into(),
                event: crate::runtime_wire::BtwEventPayload::Completed {
                    answer: "Because.".into(),
                    synthetic: false,
                },
            },
        ),
        ("ping", Outbound::Ping),
        ("connection_probe", Outbound::ConnectionProbe { nonce: 42 }),
        (
            "config_options",
            Outbound::ConfigOptions {
                session_id: "sess-1".to_owned(),
                options: serde_json::json!([]),
            },
        ),
        (
            "sync_patch",
            Outbound::SyncPatch {
                state: "queue:sess-1".to_owned(),
                version: 3,
                value: serde_json::json!({"queue": [], "drafts": []}),
                confirmed: vec!["cmid-1".to_owned()],
                resync: false,
            },
        ),
        (
            "settings",
            Outbound::Settings {
                settings: std::collections::HashMap::from([(
                    "theme".to_owned(),
                    serde_json::json!("dark"),
                )]),
            },
        ),
        (
            "usage",
            Outbound::Usage {
                snapshot: serde_json::json!({
                    "refreshed_at_ms": 1,
                    "next_refresh_at_ms": 2,
                    "refresh_interval_ms": 60000,
                    "providers": []
                }),
            },
        ),
        (
            "account_usage_changed",
            Outbound::AccountUsageChanged {
                owner_user_id: "0123456789abcdef0123456789abcdef".to_owned(),
            },
        ),
        (
            "call_approval_pending",
            Outbound::CallApproval {
                session_id: "sess-1".to_owned(),
                approval: Some(serde_json::json!({
                    "schema": 1,
                    "caller": "sess-1",
                    "reason": "policy_denied",
                    "requests": 1,
                    "agents": ["codex"],
                    "items": [{"agent": "codex", "purpose": "review", "summary": "Review the diff"}],
                    "ttl_ms": 60000
                })),
            },
        ),
        (
            "call_approval_cleared",
            Outbound::CallApproval {
                session_id: "sess-1".to_owned(),
                approval: None,
            },
        ),
        (
            "error_for_session",
            Outbound::Error {
                session_id: Some("sess-1".to_owned()),
                message: "command failed".to_owned(),
            },
        ),
        (
            "error_global",
            Outbound::Error {
                session_id: None,
                message: "bad inbound command".to_owned(),
            },
        ),
        (
            "command_result",
            Outbound::CommandResult {
                session_id: "sess-1".to_owned(),
                cmid: "cmid-1".to_owned(),
                outcome: CommandOutcome::Stale,
                message: "row already left the queue".to_owned(),
            },
        ),
    ]
}

fn check_contract(file: &str, fixtures: Vec<(&'static str, serde_json::Value)>) {
    let fixtures: Vec<serde_json::Value> = fixtures
        .into_iter()
        .map(|(name, value)| serde_json::json!({"name": name, "value": value}))
        .collect();
    let rendered = format!(
        "{}\n",
        serde_json::to_string_pretty(&fixtures).expect("render fixtures")
    );
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("contracts/protocol")
        .join(file);
    if std::env::var_os("COWBOY_UPDATE_CONTRACTS").is_some() {
        std::fs::create_dir_all(path.parent().expect("contract directory"))
            .expect("create contract directory");
        std::fs::write(&path, &rendered).expect("write contract");
        return;
    }
    let checked_in = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        checked_in == rendered,
        "{} is out of date: run COWBOY_UPDATE_CONTRACTS=1 cargo test protocol_fixtures, then bun tools/generate-protocol-fixtures.ts",
        path.display()
    );
}

fn serialized<T: serde::Serialize>(
    fixtures: Vec<(&'static str, T)>,
) -> Vec<(&'static str, serde_json::Value)> {
    fixtures
        .into_iter()
        .map(|(name, value)| {
            (
                name,
                serde_json::to_value(value).expect("serialize fixture"),
            )
        })
        .collect()
}

#[test]
fn protocol_fixtures_match_the_checked_in_contract() {
    check_contract("event.json", serialized(event_fixtures()));
    check_contract("outbound.json", serialized(outbound_fixtures()));
}

/// Every web-authored Inbound frame (`web/src/protocol.inbound.fixtures.ts`,
/// kept in `contracts/protocol/inbound.json` by its web test) must parse, and must not
/// lose a field the web sets: serde ignores unknown keys, so a renamed field
/// would otherwise be dropped silently.
#[test]
fn web_inbound_fixtures_parse_without_dropping_fields() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("contracts/protocol/inbound.json");
    let fixtures: Vec<serde_json::Value> =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("read inbound fixtures"))
            .expect("inbound fixtures are JSON");
    let mut tags = std::collections::BTreeSet::new();
    for fixture in &fixtures {
        let name = fixture["name"].as_str().expect("fixture name");
        let value = &fixture["value"];
        let parsed: crate::core::Inbound = serde_json::from_value(value.clone())
            .unwrap_or_else(|error| panic!("{name}: Controller rejects the web frame: {error}"));
        let round_trip = serde_json::to_value(&parsed).expect("serialize inbound");
        for (key, field) in value.as_object().expect("frame object") {
            if field.is_null() {
                continue;
            }
            assert_eq!(
                round_trip.get(key),
                Some(field),
                "{name}: the Controller drops or changes field {key}"
            );
        }
        tags.insert(value["type"].as_str().expect("frame tag").to_owned());
    }
    assert_eq!(
        tags,
        rust_tags("Inbound"),
        "every Inbound variant needs a web fixture"
    );
}
