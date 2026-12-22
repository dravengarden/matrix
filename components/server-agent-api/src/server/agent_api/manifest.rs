//! Canonical operation catalog for the resident Matrix MCP tools. Internal
//! read operations are not resident MCP tools; the manifest binds them and
//! the validated, name-sorted Blitz v2 tool discovery snapshot to the same
//! schema revision, filtered for the session's capability exposure.

use super::*;
use crate::agent_api::{HelpExposure, disabled_topic};
use blitz_security::lockfile::snapshot_digest;
use std::sync::LazyLock;

use crate::agent_api::{INVOKE_OPERATIONS, MAX_CALLS, MAX_REPLY_BYTES, READ_OPERATIONS};

struct Manifest {
    revision: String,
    snapshot: Value,
}

static COWBOY_MANIFEST: LazyLock<Manifest> = LazyLock::new(|| build_manifest(None));

fn manifest() -> &'static Manifest {
    &COWBOY_MANIFEST
}

fn filtered_manifest(exposure: &HelpExposure) -> Arc<Manifest> {
    static CACHE: LazyLock<
        parking_lot::Mutex<std::collections::HashMap<HelpExposure, Arc<Manifest>>>,
    > = LazyLock::new(|| parking_lot::Mutex::new(std::collections::HashMap::new()));
    CACHE
        .lock()
        .entry(*exposure)
        .or_insert_with(|| Arc::new(build_manifest(Some(exposure))))
        .clone()
}

fn filtered_revision(exposure: &HelpExposure) -> String {
    filtered_manifest(exposure).revision.clone()
}

/// The action dispatch catalog is identical to the manifest's unfiltered set.
pub(super) fn is_declared_action(action: &str) -> bool {
    operations(manifest())
        .iter()
        .any(|op| op["kind"] == "action" && op["name"] == action)
}

fn operations(m: &Manifest) -> &[Value] {
    m.snapshot["operations"]
        .as_array()
        .expect("built-in operation catalog")
}

/// Bounded opaque operation ID, identical to the managed-call wire contract.
pub(super) fn validate_operation_id(raw: &str) -> bool {
    crate::managed_calls::valid_id(raw)
}

/// 1..=64 lowercase ASCII bytes, starting with a letter.
pub(super) fn validate_receipt_domain(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    (1..=64).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes.iter().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-')
        })
}

/// Complete canonical snapshot with a compact topic index and a read SDK.
/// The snapshot is hashable using the Blitz v2 lockfile canonical JSON.
pub(super) fn blitz_help(exposure: &HelpExposure) -> Value {
    let m = &filtered_manifest(exposure);
    let mut topics = std::collections::BTreeMap::<&str, (usize, usize)>::new();
    for op in operations(m) {
        let name = op["name"].as_str().expect("operation name");
        let counts = topics
            .entry(name.split('.').next().unwrap_or(name))
            .or_default();
        if op["kind"] == "read" {
            counts.0 += 1;
        } else {
            counts.1 += 1;
        }
    }
    let index: Vec<_> = topics
        .into_iter()
        .map(|(topic, (reads, actions))| json!({"topic":topic,"reads":reads,"actions":actions}))
        .collect();
    json!({
        "api": crate::agent_api::API_VERSION,
        "manifest_revision": m.revision,
        "revision": crate::agent_api::revision_for(exposure),
        "help": {"index":index,"manifest":m.snapshot},
        "sdk": crate::agent_api::help("read",exposure).expect("read help")["types"],
    })
}

fn action_meta(name: &str) -> (&'static str, bool, bool, bool) {
    // (domain, requires_confirmation, long_running, external_effects)
    match name {
        "calls.start" | "review.start" => ("calls", false, true, true),
        "calls.cancel" => ("calls", false, false, true),
        "commands.start" => ("commands", false, true, true),
        "commands.stop" | "commands.read" => ("commands", false, false, true),
        "subagents.start" | "subagents.send" => ("subagents", false, true, true),
        "subagents.define" | "subagents.read" | "subagents.stop" | "subagents.kill" => {
            ("subagents", false, false, true)
        }
        "automations.check" => ("automations", false, false, false),
        "automations.stage"
        | "automations.pause"
        | "automations.run_now"
        | "automations.mark_seen"
        | "automations.report_outcome" => ("automations", false, false, true),
        "swarm.add" => ("swarm", false, true, true),
        op if op.starts_with("swarm.") => ("swarm", false, false, true),
        "workflows.start" => ("workflows", false, true, true),
        op if op.starts_with("workflows.") => ("workflows", false, false, true),
        "control.apply" => ("control", true, false, true),
        "documents.mutate" => ("documents", false, false, false),
        "docs.present" => ("docs", false, false, false),
        "widgets.publish" | "widgets.update" => ("widgets", false, false, false),
        "preferences.update" => ("preferences", false, false, false),
        "superagent.follow_up" | "superagent.propose" => ("superagent", false, true, true),
        "code.check" | "code.post_edit" => ("code", false, true, true),
        "receipts.get" => ("receipts", false, false, false),
        op if op.starts_with("accounts.") => ("accounts", true, true, true),
        _ => ("default", false, false, false),
    }
}

/// Discovery of these small read operations is useful to callers without
/// loading a workflow itself. All live configuration remains owner scoped.
fn skill_read_input(name: &str) -> Option<Value> {
    let (key, args) = match name {
        "skills.list" => return Some(json!({"type":"object","additionalProperties":false})),
        "skills.get" | "skills.read" => ("uri", false),
        "skills.config" => ("group", false),
        "skills.load" => ("id", false),
        "skills.prompt" => ("name", true),
        _ => return None,
    };
    let mut properties = json!({(key):{"type":"string"}});
    if args {
        properties["args"] = json!({"type":"object","additionalProperties":false,
            "properties":{"request":{"type":"string"}}});
    }
    Some(
        json!({"type":"object","additionalProperties":false,"properties":properties,"required":[key]}),
    )
}

// Validate and pin the v2 discovery document once, independently of the
// Controller's capability-filtered internal SDK operation inventory.
fn resident_discovery() -> &'static Value {
    static LIST: LazyLock<Value> = LazyLock::new(|| {
        let tools = cowboy::agent_mcp::resident_tools();
        let catalog = blitz_discovery::ToolCatalog::from_wire(
            tools.as_array().expect("resident definitions"),
            cowboy::agent_mcp::RESIDENT_BUDGET,
        )
        .expect("valid resident discovery");
        blitz_protocol::to_json(
            &catalog.list(300_000, blitz_protocol::rmcp::model::CacheScope::Private),
        )
        .expect("resident tool discovery serializes")
    });
    &LIST
}

fn build_manifest(exposure: Option<&HelpExposure>) -> Manifest {
    let enabled = |name: &str| {
        exposure.is_none_or(|e| name != "code.post_edit" && disabled_topic(name, e).is_none())
    };
    let mut operations = Vec::with_capacity(READ_OPERATIONS.len() + INVOKE_OPERATIONS.len());
    let open_obj = json!({"type": "object", "additionalProperties": true});

    for &name in READ_OPERATIONS {
        if !enabled(name) {
            continue;
        }
        let resource = name.split('.').next().unwrap_or("cowboy");
        operations.push(json!({
            "name": name,
            "kind": "read",
            "summary": format!("Read Matrix {name} state."),
            "input": skill_read_input(name).unwrap_or_else(|| open_obj.clone()),
            "output": open_obj,
            "numeric": {},
            "scope": {"resource": resource},
            "budgets": {
                "max_rows": 2000,
                "max_bytes": if name == "skills.load" { crate::store::preferences::skills::catalog::MAX_LOAD_BYTES as u64 } else { MAX_REPLY_BYTES as u64 },
                "timeout_ms": 60_000
            }
        }));
    }

    for &name in INVOKE_OPERATIONS {
        if !enabled(name) {
            continue;
        }
        // `commands.read` is also in READ_OPERATIONS; manifest operation names
        // are globally unique, so skip duplicating an operation already declared
        // as a read (its execute entrypoint is read-only passthrough).
        if READ_OPERATIONS.contains(&name) {
            continue;
        }
        let (domain, requires_confirmation, long_running, external_effects) = action_meta(name);
        operations.push(json!({
            "name": name,
            "kind": "action",
            "summary": format!("Execute scoped Matrix action {name}."),
            "input": open_obj,
            "output": open_obj,
            "numeric": {},
            "scope": {"resource": domain},
            "budgets": {
                "max_rows": MAX_CALLS as u64,
                "max_bytes": MAX_REPLY_BYTES as u64,
                "timeout_ms": 60_000
            },
            "action": {
                "guarantee": "none",
                "domain": domain,
                "staged": false,
                "requires_confirmation": requires_confirmation,
                "long_running": long_running,
                "external_effects": external_effects
            }
        }));
    }

    operations.sort_unstable_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    assert!(
        operations
            .windows(2)
            .all(|pair| pair[0]["name"] != pair[1]["name"])
    );
    let snapshot = json!({
        "manifest_version": "2",
        "api": crate::agent_api::API_VERSION,
        "protocol_version": blitz_protocol::VERSION,
        "server": {
            "name": "matrix",
            "revision": exposure.map_or_else(|| crate::agent_api::revision().to_owned(), crate::agent_api::revision_for),
        },
        // This is the actual Blitz v2 resident tool catalog, not another MCP
        // tool per internal SDK operation.
        "resident_discovery": resident_discovery(),
        "operations": operations,
    });
    let revision = snapshot_digest(&snapshot)
        .expect("built-in Matrix manifest is canonical JSON")
        .into_string();
    Manifest { revision, snapshot }
}

/// The compact status: no program, no runtime start.
pub(in crate::server) fn status(state: &Arc<AppState>, meta: &SessionMeta, grant: &Grant) -> Value {
    let Some(info) = state.hub.session_info(&meta.id) else {
        return error("not_found");
    };
    let meta = &info.meta;
    let exposure = exposure(state, meta);
    let mut value = status_view_exposed(
        &info,
        crate::server::agent_tools::effective(state, meta)
            .calls
            .enabled,
        grant,
        &exposure,
    );
    value["control"] = json!({"writes": control_supported(state,meta),"minimum_execution_protocol":crate::machine_protocol::AGENT_CONTROL_PROTOCOL_VERSION});
    if exposure.commands {
        value["commands"] = json!({"enabled": true});
    }
    if exposure.subagents {
        value["subagents"] = json!({
            "enabled": true,
            "worktrees": subagent_actions::subagents_worktrees(state, meta),
        });
    }
    if exposure.swarm {
        value["swarm"] = json!({"enabled": true});
    }
    if exposure.workflows {
        value["workflows"] = json!({"enabled": true});
    }
    if crate::server::session_configuration::antigravity_orchestrator_accepted(state, meta) {
        value["orchestrator_accepted"] = json!(true);
    }
    if let Some(delegation) = crate::server::sol_delegation::status(state, meta) {
        value["sol_delegation"] = delegation;
    }
    value
}

pub(super) fn control_supported(state: &AppState, meta: &SessionMeta) -> bool {
    state
        .runtime_router
        .runtime(&meta.machine_id)
        .and_then(|runtime| runtime.managed_call_authority(&state.service_id, meta).ok())
        .and_then(|authority| {
            state
                .machine_control
                .connection_protocol(&authority.placement().machine_id)
        })
        .is_some()
}

fn status_view_exposed(
    info: &SessionInfo,
    calls_enabled: bool,
    grant: &Grant,
    exposure: &HelpExposure,
) -> Value {
    json!({
        "schema": 1,
        "state": "ok",
        "api": API_VERSION,
        "revision": crate::agent_api::revision_for(exposure),
        "blitz_manifest_revision": filtered_revision(exposure),
        // The authenticated grant describes the execution Machine. The
        // session's runtime Machine can have a different protocol version.
        "actions": grant.agent_actions,
        "session": session_view(info),
        "calls": {"enabled": calls_enabled},
    })
}

#[cfg(test)]
pub(super) fn status_view(info: &SessionInfo, calls_enabled: bool, grant: &Grant) -> Value {
    status_view_exposed(info, calls_enabled, grant, &HelpExposure::ALL)
}

pub(super) fn exposure(state: &Arc<AppState>, meta: &SessionMeta) -> HelpExposure {
    let policy = crate::server::capability_exposure::policy(state, meta);
    HelpExposure {
        query: state.query_release() != cowboy::portolan::cards::Profile::OFF,
        commands: policy.commands && command_actions::commands_ready(state, meta),
        subagents: policy.subagents,
        swarm: policy.swarm && swarm_actions::swarm_ready(state, meta),
        workflows: policy.workflows && workflow_actions::workflows_ready(state, meta),
        code_reads: policy.code_reads,
        code_extras: policy.code_extras,
    }
}

pub(super) fn help(
    args: &Value,
    exposure: &HelpExposure,
    meta: &SessionMeta,
) -> Result<Value, String> {
    only_keys(args, &["topic"])?;
    let topic = args["topic"].as_str().ok_or("invalid_help")?;
    let parts = cowboy::agent_mcp::help_topics(topic).ok_or("invalid_help")?;
    if let Some(capability) = crate::agent_api::disabled_topic(topic, exposure) {
        use crate::server::capability_exposure::{Capability, refusal};
        let capability = match capability {
            "query" => return Err("not_found".into()),
            "commands" => Capability::Commands,
            "subagents" => Capability::Subagents,
            "swarm" => Capability::Swarm,
            "workflows" => Capability::Workflows,
            "code_reads" => Capability::CodeReads,
            _ => Capability::CodeExtras,
        };
        let (code, message) = refusal(capability, meta);
        return Err(format!("{code}: {message}"));
    }
    if parts.len() > 1 {
        let topics = parts
            .into_iter()
            .map(|part| Ok((part.to_owned(), single_help(part, exposure)?)))
            .collect::<Result<Map<String, Value>, String>>()?;
        return Ok(json!({
            "api":API_VERSION, "profile":"v2_compact",
            "revision":crate::agent_api::revision_for(exposure), "topics":topics,
        }));
    }
    single_help(parts[0], exposure)
}

fn single_help(topic: &str, exposure: &HelpExposure) -> Result<Value, String> {
    // Model evidence ships with the Controller, not the shared SDK crate.
    if topic == "models" || (topic.starts_with("models.") && topic != "models.resolve") {
        let mut value = crate::server::model_catalog::topic_help(topic).ok_or("unknown_topic")?;
        if topic == "models" {
            value["catalog_revision"] = value["revision"].clone();
            value["types"] = crate::agent_api::help("models", exposure).unwrap()["types"].clone();
            value["revision"] = json!(crate::agent_api::revision_for(exposure));
        }
        return Ok(value);
    }
    if matches!(topic, "blitz" | "manifest") {
        return Ok(blitz_help(exposure));
    }
    let mut value = crate::agent_api::help(topic, exposure).ok_or("invalid_help")?;
    if topic == "index"
        && let Some(topics) = value["help"].as_array_mut()
    {
        topics.push(Value::from("blitz"));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cowboy_blitz_manifest_covers_every_read_and_invoke_operation() {
        let m = manifest();
        assert_eq!(m.snapshot["server"]["name"], "matrix");
        assert!(m.revision.starts_with("sha256:"));
        for &op in READ_OPERATIONS {
            assert!(
                operations(m)
                    .iter()
                    .any(|o| o["name"] == op && o["kind"] == "read"),
                "missing read op in Blitz manifest: {op}"
            );
        }
        for &op in INVOKE_OPERATIONS {
            if READ_OPERATIONS.contains(&op) {
                continue;
            }
            assert!(
                is_declared_action(op),
                "missing invoke action in Blitz manifest: {op}"
            );
        }
        assert_eq!(snapshot_digest(&m.snapshot).unwrap().as_str(), m.revision);
        let calls = operations(m)
            .iter()
            .find(|op| op["name"] == "calls.start")
            .unwrap();
        assert_eq!(calls["action"]["domain"], "calls");
        assert_eq!(calls["action"]["long_running"], true);
        assert_eq!(
            m.snapshot["resident_discovery"]["tools"]
                .as_array()
                .unwrap()
                .len(),
            8
        );
    }

    #[test]
    fn filtered_manifest_preserves_full_dispatch_catalog() {
        let disabled = HelpExposure::default();
        let filtered = filtered_manifest(&disabled);
        assert!(
            operations(&filtered).iter().all(|op| disabled_topic(
                op["name"].as_str().unwrap(),
                &disabled
            )
            .is_none())
        );
        assert!(
            !operations(&filtered)
                .iter()
                .any(|op| op["name"] == "code.post_edit")
        );
        assert!(is_declared_action("commands.start"));
        assert_ne!(filtered.revision, filtered_revision(&HelpExposure::ALL));
        assert_eq!(
            blitz_help(&disabled)["revision"],
            crate::agent_api::revision_for(&disabled)
        );
    }

    #[tokio::test]
    async fn native_first_defaults_hide_code_discovery_and_revision_tracks_opt_in() {
        use crate::core::settings_keys::SESSION_CAPABILITIES_PREFIX;
        use crate::server::capability_exposure::test_support::Fixture;
        let fixture = Fixture::new(Arc::new(crate::server::agent_api::Bridge)).await;
        let state = &fixture.state;
        let meta = fixture.add("native-discovery", "codex", false).await;
        let grant = Grant {
            grant_id: "grant".into(),
            parent_session_id: meta.id.clone(),
            agent_api: true,
            agent_actions: true,
            mcp: false,
        };
        let disabled = exposure(state, &meta);
        assert_eq!(disabled, HelpExposure::default());
        let before = status(state, &meta, &grant);
        let read_help =
            |topic: &str, e: &HelpExposure| help(&json!({"topic":topic}), e, &meta).unwrap();
        let index = read_help("index", &disabled);
        assert!(!index["help"].as_array().unwrap().contains(&json!("code")));
        assert!(
            !index["help"]
                .as_array()
                .unwrap()
                .contains(&json!("commands"))
        );
        for topic in ["index", "read", "actions", "blitz"] {
            let card = read_help(topic, &disabled);
            assert_eq!(card["revision"], before["revision"]);
            let text = card.to_string();
            for token in READ_OPERATIONS
                .iter()
                .chain(INVOKE_OPERATIONS)
                .copied()
                .filter(|op| op.starts_with("code.") || op.starts_with("commands."))
                .chain(["code:CodeApi", "interface CodeApi", "commands: {"])
            {
                assert!(!text.contains(token), "{topic} exposes {token}");
                assert!(
                    !before.to_string().contains(token),
                    "status exposes {token}"
                );
            }
        }
        let sdk = read_help("read", &disabled);
        let blitz = read_help("blitz", &disabled);
        // The stdio MCP resource cowboy://sdk/v1 returns precisely the
        // types from help("read"); the Blitz manifest carries the same SDK.
        assert_eq!(blitz["sdk"], sdk["types"]);
        assert_eq!(
            blitz["manifest_revision"],
            before["blitz_manifest_revision"]
        );
        assert!(!operations(&filtered_manifest(&disabled)).iter().any(|op| {
            let name = op["name"].as_str().unwrap();
            name.starts_with("code.") || name.starts_with("commands.")
        }));
        for op in READ_OPERATIONS
            .iter()
            .chain(INVOKE_OPERATIONS)
            .filter(|op| op.starts_with("code."))
        {
            assert!(
                help(&json!({"topic":op}), &disabled, &meta).is_err(),
                "{op}"
            );
        }

        // Operators may still opt in to the LSP reads and shadow observation.
        let selected = crate::config::check_text(
            crate::config::Scope::Service,
            "schema = 1\n[capabilities]\ncode_reads = [\"codex:native\"]\npost_edit_observe = [\"codex:native\"]",
            None,
        );
        state.service_config.reload(&selected).unwrap();
        let enabled = exposure(state, &meta);
        assert!(enabled.code_reads && !enabled.code_extras);
        let after = status(state, &meta, &grant);
        assert_ne!(before["revision"], after["revision"]);
        assert_ne!(
            before["blitz_manifest_revision"],
            after["blitz_manifest_revision"]
        );
        let index = read_help("index", &enabled);
        assert!(
            index["read"]
                .as_array()
                .unwrap()
                .contains(&json!("code.diagnostics"))
        );
        assert!(
            !index["read"]
                .as_array()
                .unwrap()
                .contains(&json!("code.search"))
        );
        assert!(!index.to_string().contains("code.post_edit"));
        let sdk = read_help("read", &enabled);
        assert!(sdk["types"].as_str().unwrap().contains("code:CodeApi"));
        let blitz = read_help("blitz", &enabled);
        assert_eq!(blitz["revision"], after["revision"]);
        assert_eq!(blitz["manifest_revision"], after["blitz_manifest_revision"]);
        assert_eq!(blitz["sdk"], sdk["types"]);
        assert!(!blitz.to_string().contains("code.post_edit"));
        state.hub.set_setting(
            format!("{SESSION_CAPABILITIES_PREFIX}{}", meta.id),
            json!({"schema":1,"revision":1,"code_reads":false,"post_edit":"off"}),
        );
        assert_eq!(exposure(state, &meta), disabled);
        let restored = status(state, &meta, &grant);
        assert_eq!(restored["revision"], before["revision"]);
        assert_eq!(
            restored["blitz_manifest_revision"],
            before["blitz_manifest_revision"]
        );
    }

    #[test]
    fn blitz_sdk_js_covers_every_read_namespace() {
        let sdk_js = include_str!("blitz_sdk.js");
        for &op in READ_OPERATIONS {
            let (ns, method) = op.split_once('.').expect("dotted op");
            assert!(
                sdk_js.contains(&format!("{ns}: namespace(\"{ns}\""))
                    || sdk_js.contains(&format!("{ns}: strict(")),
                "blitz_sdk.js missing namespace {ns} for {op}"
            );
            assert!(
                sdk_js.contains(&format!("{method}:")),
                "blitz_sdk.js missing method {method} for {op}"
            );
        }
    }

    #[test]
    fn bounded_operation_and_domain_validators_align_with_cowboy() {
        assert!(validate_operation_id("op-calls-123"));
        assert!(!validate_operation_id(""));
        assert!(!validate_operation_id("bad op with spaces"));
        assert!(validate_receipt_domain("calls"));
        assert!(validate_receipt_domain("commands"));
        assert!(!validate_receipt_domain("BAD DOMAIN"));
        assert!(validate_operation_id(&"a".repeat(128)));
        assert!(!validate_operation_id(&"a".repeat(129)));
        assert!(!validate_operation_id("x:y"));
        assert!(validate_receipt_domain(&"a".repeat(64)));
        for bad in ["", "9domain", "é", "a/b", &"a".repeat(65)] {
            assert!(!validate_receipt_domain(bad), "{bad}");
        }
    }

    /// Everything a session can be told that depends on its capabilities.
    fn told(state: &Arc<AppState>, meta: &SessionMeta) -> String {
        let grant = Grant {
            grant_id: "grant".into(),
            parent_session_id: meta.id.clone(),
            agent_api: true,
            agent_actions: true,
            mcp: false,
        };
        let exposure = exposure(state, meta);
        let mut all = status(state, meta, &grant).to_string();
        for topic in ["index", "read", "actions", "blitz", "swarm", "swarm.add"] {
            let help = help(&json!({"topic": topic}), &exposure, meta);
            all.push_str(&format!("\n{topic}: {help:?}"));
        }
        all
    }

    #[tokio::test]
    async fn swarm_never_changes_what_a_claude_session_is_told() {
        use crate::core::settings_keys::SESSION_CAPABILITIES_PREFIX;
        use crate::server::capability_exposure::test_support::Fixture;
        use crate::server::home_admission_http::startup::{netmap_fixture, open_from_config_json};
        let fixture = Fixture::new(Arc::new(crate::server::agent_api::Bridge)).await;
        let state = &fixture.state;
        let claude = fixture.add("claude", "claude-code", true).await;
        let codex = fixture.add("codex", "codex", true).await;
        let mut machines = Vec::new();
        for machine in ["ovh", "hawk"] {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let control = &state.machine_control;
            control.install(machine.into(), "epoch".into(), true, u16::MAX, tx);
            machines.push(rx);
        }
        let home = json!({
            "schema": "dravengarden.matrix.home-admission/v1", "home_id": "home",
            "daily_budget_cap_minor": 10, "state_dir": fixture._root.path().join("home"),
            "owner_keys": ["MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEYMV9VFi39S4cMH4XRVUja1BSVlK3Mbzk8ZDfRkLeLMECyUBdXRVhXRpCu9oKkQY05oA99a4VuwUtGA8M244fVg"],
            "netmap_verifier_keys": [netmap_fixture::pin()],
        });
        let home = open_from_config_json(home.to_string().as_bytes(), Arc::new(|_| Ok(())))
            .await
            .unwrap();
        let before = [&claude, &codex].map(|meta| told(state, meta));

        crate::server::swarms::offer_for_test(state, &home.service);
        let selector = crate::config::check_text(
            crate::config::Scope::Service,
            "schema = 1\n[capabilities]\nswarm = [\"*:*\"]",
            None,
        );
        state.service_config.reload(&selector).unwrap();
        assert!(exposure(state, &codex).swarm);
        assert_ne!(told(state, &codex), before[1]);
        assert_eq!(told(state, &claude), before[0]);

        let none = crate::config::check_text(crate::config::Scope::Service, "schema = 1", None);
        state.service_config.reload(&none).unwrap();
        assert_eq!(told(state, &codex), before[1]);
        for meta in [&claude, &codex] {
            state.hub.set_setting(
                format!("{SESSION_CAPABILITIES_PREFIX}{}", meta.id),
                json!({"schema": 1, "revision": 1, "swarm": true}),
            );
        }
        assert_ne!(told(state, &codex), before[1]);
        assert_eq!(told(state, &claude), before[0]);
        home.shutdown().await.unwrap();
    }
}
