#[tokio::test]
async fn peer_wait_cancellation_ends_handling_and_leaves_started_replies_alone() {
    use super::*;
    let (cancel, receive) = tokio::sync::oneshot::channel();
    cancel.send(()).unwrap();
    assert_eq!(cancellable_reply(Some(receive), async { 1 }).await, None);
    let (cancel, receive) = tokio::sync::oneshot::channel();
    let (output, mut reader) = tokio::io::duplex(2);
    let reply = json!({"jsonrpc":"2.0","id":1,"result":"complete"});
    let expected = reply.clone();
    let writer = tokio::spawn(async move {
        let ready = cancellable_reply(Some(receive), async { reply })
            .await
            .unwrap();
        write_reply(&Mutex::new(output), &ready).await.unwrap();
    });
    // The pipe fits only two bytes, so the writer is mid-frame here.
    let mut frame = vec![0; 2];
    reader.read_exact(&mut frame).await.unwrap();
    assert!(cancel.send(()).is_err());
    reader.read_to_end(&mut frame).await.unwrap();
    writer.await.unwrap();
    assert_eq!(frame.last(), Some(&b'\n'));
    assert_eq!(serde_json::from_slice::<Value>(&frame).unwrap(), expected);
}

#[test]
fn binding_capability_probe_is_explicit_and_excludes_serving() {
    use clap::Parser as _;
    #[derive(clap::Parser)]
    struct Cli {
        #[command(flatten)]
        args: super::McpArgs,
    }
    let probe = Cli::try_parse_from(["mcp", "--binding-capabilities"]).unwrap();
    assert!(probe.args.binding_capabilities);
    assert!(probe.args.binding.is_none());
    assert!(
        Cli::try_parse_from([
            "mcp",
            "--binding-capabilities",
            "--binding",
            "/private/descriptor"
        ])
        .is_err()
    );
    let normal = Cli::try_parse_from(["mcp"]).unwrap();
    assert!(!normal.args.binding_capabilities);
}

use super::*;

#[test]
fn json_render_help_passes_the_shim_topic_grammar() {
    let help = action("cowboy_read", &json!({"help": "widgets.json_render"})).unwrap();
    assert!(matches!(
        help, Action::AgentRead { code, .. } if code.contains("widgets.json_render")
    ));
}

#[test]
fn a_help_read_keeps_the_callers_deadline() {
    let timeout = |args: Value| match action("cowboy_read", &args) {
        Ok(Action::AgentRead { timeout_ms, .. }) => Ok(timeout_ms),
        Ok(_) => panic!("not a read"),
        Err(message) => Err(message),
    };
    assert_eq!(
        timeout(json!({"help":"read","timeout_ms":100})),
        Ok(Some(100))
    );
    assert_eq!(timeout(json!({"help":"read"})), Ok(None));
    assert!(timeout(json!({"help":"read","timeout_ms":0})).is_err());
}

#[test]
fn startup_discovery_survives_pending_grants_without_ignoring_protocol_floors() {
    for code in ["gateway_unavailable", "permission_denied"] {
        let surface = startup_surface(&json!({"state":"error","error":{"code":code}}));
        assert!(surface.enabled && surface.actions);
    }
    for code in [
        "unsupported_capability",
        "invalid_context",
        "invalid_argument",
    ] {
        let surface = startup_surface(&json!({"state":"error","error":{"code":code}}));
        assert!(!surface.enabled && !surface.actions);
    }
    let older = startup_surface(&json!({"state":"ok","actions":false}));
    assert!(older.enabled && !older.actions);
    let current = startup_surface(&json!({"state":"ok","actions":true}));
    assert!(current.enabled && current.actions);
}

async fn rpc_exchange(input: Vec<u8>) -> Vec<Value> {
    let (mut client, output) = tokio::io::duplex(4096);
    let server = tokio::spawn(serve_io(
        std::io::Cursor::new(input),
        output,
        Surface::from(true),
    ));
    let mut bytes = Vec::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        client.read_to_end(&mut bytes),
    )
    .await
    .unwrap()
    .unwrap();
    server.await.unwrap().unwrap();
    bytes
        .split(|b| *b == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect()
}

#[tokio::test]
async fn oversized_frames_cannot_turn_their_suffix_into_another_request() {
    let mut input = vec![b' '; MAX_MESSAGE_BYTES + 1];
    input.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":\"suffix\",\"method\":\"ping\"}\n");
    input.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":\"next\",\"method\":\"ping\"}\n");
    let replies = rpc_exchange(input).await;
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0]["error"]["code"], -32600);
    assert_eq!(replies[1], json!({"jsonrpc":"2.0","id":"next","result":{}}));
}

#[tokio::test]
async fn malformed_requests_reply_and_notifications_stay_silent() {
    let mut input = b"{broken\n".to_vec();
    for value in [
        json!([]),
        json!({"id":1,"method":"ping"}),
        json!({"jsonrpc":"2.0","id":null,"method":"ping"}),
        json!({"jsonrpc":"2.0","id":{},"method":"ping"}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"ping","params":[]}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"unknown"}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"cowboy_read","arguments":{}}}),
    ] {
        input.extend(serde_json::to_vec(&value).unwrap());
        input.push(b'\n');
    }
    let replies = rpc_exchange(input).await;
    assert_eq!(replies.len(), 8);
    assert_eq!(replies[0]["error"]["code"], -32700);
    assert_eq!(
        replies
            .iter()
            .filter(|r| r["error"]["code"] == -32600)
            .count(),
        4
    );
    for id in [2, 3] {
        assert_eq!(
            replies.iter().find(|r| r["id"] == id).unwrap()["error"]["code"],
            -32602
        );
    }
    let result = &replies.iter().find(|r| r["id"] == 4).unwrap()["result"];
    assert_eq!(result["isError"], true);
    let value: Value =
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(value["error"]["code"], "invalid_argument");
}

#[tokio::test]
async fn pipelined_requests_keep_every_response_under_backpressure() {
    let mut input = Vec::new();
    for id in 0..MAX_IN_FLIGHT * 4 {
        input
            .extend(serde_json::to_vec(&json!({"jsonrpc":"2.0","id":id,"method":"ping"})).unwrap());
        input.push(b'\n');
    }
    let mut replies = rpc_exchange(input).await;
    replies.sort_by_key(|v| v["id"].as_u64().unwrap());
    assert_eq!(replies.len(), MAX_IN_FLIGHT * 4);
    for (id, reply) in replies.iter().enumerate() {
        assert_eq!(reply, &json!({"jsonrpc":"2.0","id":id,"result":{}}));
    }
    let init = handle("initialize", &json!({"protocolVersion":"2025-11-25"}), true)
        .await
        .unwrap();
    assert_eq!(init["protocolVersion"], "2025-11-25");
    assert_eq!(
        handle("resources/templates/list", &json!({}), true)
            .await
            .unwrap(),
        json!({"resourceTemplates":[]})
    );
}

#[test]
fn rejected_reads_name_the_broken_rule() {
    let message = |arguments: Value| action("cowboy_read", &arguments).unwrap_err();
    assert!(
        message(json!({"code": "return 1", "timeout_ms": 65000}))
            .contains("timeout_ms must be an integer from 1 to 60000")
    );
    assert!(message(json!({"code": "return 1", "language": "py"})).contains("ts or js"));
    assert!(message(json!({"code": "  "})).contains("code is empty"));
}

#[test]
fn tool_arguments_become_validated_gateway_actions() {
    assert!(matches!(
        action("cowboy_status", &Value::Null),
        Ok(Action::AgentStatus {})
    ));
    assert!(matches!(
        action(
            "cowboy_read",
            &json!({"code": "return 1", "timeout_ms": 5000})
        ),
        Ok(Action::AgentRead { .. })
    ));
    for (name, arguments) in [
        ("cowboy_read", json!({})),
        (
            "cowboy_read",
            json!({"code": "return 1", "timeout_ms": 60001}),
        ),
        ("cowboy_read", json!({"code": "return 1", "language": "py"})),
        ("cowboy_read", json!({"code": "return 1", "kind": "start"})),
        ("cowboy_read", json!({"code": "x".repeat(32 * 1024 + 1)})),
        ("cowboy_status", json!({"parent_session_id": "victim"})),
        ("other", json!({})),
    ] {
        assert!(action(name, &arguments).is_err(), "{name} {arguments}");
    }
}

#[test]
fn results_are_one_compact_text_block() {
    let ok = tool_result(json!({"schema":1,"state":"ok","value":{"a":1}}));
    assert_eq!(
        ok,
        json!({"content":[{"type":"text","text":"{\"a\":1}"}],"isError":false})
    );
    let logged = tool_result(json!({"schema":1,"state":"ok","value":1,"logs":"x\n"}));
    let text: Value = serde_json::from_str(logged["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(text, json!({"value":1,"logs":"x\n"}));
    let failed = tool_result(json!({"schema":1,"state":"error","error":{"code":"timeout"}}));
    assert_eq!(failed["isError"], true);
    let text: Value = serde_json::from_str(failed["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(text["state"], "error");
    assert_eq!(text["error"]["code"], "timeout");
    assert!(text["error"]["message"].as_str().unwrap().contains("60000"));
}

#[tokio::test]
async fn outside_a_session_nothing_is_advertised() {
    let list = handle("tools/list", &Value::Null, false).await.unwrap();
    assert_eq!(list, json!({"tools": []}));
    let init = handle("initialize", &json!({"protocolVersion":"2025-03-26"}), true)
        .await
        .unwrap();
    assert_eq!(init["protocolVersion"], "2025-03-26");
    assert!(
        handle("resources/read", &json!({"uri": SDK_URI}), false)
            .await
            .is_err()
    );
    assert!(
        handle("tools/call", &json!({"name":"cowboy_status"}), false)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn discovery_uses_the_controller_and_older_machines_keep_only_read_tools() {
    let old = Surface {
        enabled: true,
        actions: false,
        commands: false,
        orchestrator_accepted: false,
        swarm_enabled: false,
        launch_profile: LaunchProfile::default(),
    };
    let init_old = handle("initialize", &json!({}), old.clone()).await.unwrap();
    assert_eq!(
        init_old["capabilities"]["experimental"]["cowboyCommands"]["enabled"],
        false
    );
    assert_eq!(
        init_old["capabilities"]["experimental"]["cowboyOrchestrator"]["accepted"],
        false
    );
    assert_eq!(
        init_old["capabilities"]["experimental"]["cowboySwarm"]["enabled"],
        false
    );
    let with_cmd = startup_surface(&json!({
        "state": "ok",
        "actions": true,
        "commands": {"enabled": true},
        "orchestrator_accepted": true,
        "subagents": {"enabled": true, "worktrees": true},
        "swarm": {"enabled": true},
        "workflows": {"enabled": true}
    }));
    assert!(with_cmd.commands);
    assert!(with_cmd.orchestrator_accepted);
    assert!(with_cmd.swarm_enabled);
    let init_cmd = handle("initialize", &json!({}), with_cmd).await.unwrap();
    assert_eq!(
        init_cmd["capabilities"]["experimental"]["cowboyCommands"]["enabled"],
        true
    );
    assert_eq!(
        init_cmd["capabilities"]["experimental"]["cowboyOrchestrator"]["accepted"],
        true
    );
    assert_eq!(
        init_cmd["capabilities"]["experimental"]["cowboySwarm"]["enabled"],
        true
    );
    for key in ["cowboySubagents", "cowboyWorkflows"] {
        assert!(init_old["capabilities"]["experimental"].get(key).is_none());
        assert!(init_cmd["capabilities"]["experimental"].get(key).is_none());
    }
    let list = handle("tools/list", &Value::Null, old.clone())
        .await
        .unwrap();
    assert_eq!(list["tools"].as_array().unwrap().len(), 4);
    let modern = handle("tools/list", &Value::Null, true).await.unwrap();
    assert_eq!(modern["tools"].as_array().unwrap().len(), 8);
    let bytes = serde_json::to_vec(&modern["tools"]).unwrap().len() + INSTRUCTIONS.len();
    assert!(
        bytes < RESIDENT_BUDGET,
        "resident definitions: {bytes} UTF-8 bytes"
    );
    eprintln!("Cowboy resident definitions and instructions: {bytes} UTF-8 bytes (not tokens)");
    let help = action("cowboy_read", &json!({"help":"future_topic"})).unwrap();
    assert!(
        matches!(help, Action::AgentRead {code,..} if code == "return await cowboy.api.help(\"future_topic\");")
    );
    // Agents attach timeout_ms to every read; help still runs, and
    // malformed reads say what was wrong instead of a bare code.
    assert!(action("cowboy_read", &json!({"help":"calls","timeout_ms":15000})).is_ok());
    let err = action("cowboy_read", &json!({"code":"return 1","revision":"abc"})).unwrap_err();
    assert!(err.contains("revision is not accepted"), "{err}");
    let err = action("cowboy_read", &json!({})).unwrap_err();
    assert!(err.contains("code is required"), "{err}");
    let unavailable = handle("tools/call", &json!({"name":"cowboy_execute","arguments":{"action":"review.start","arguments":{},"operation":"test"}}), old).await.unwrap();
    assert_eq!(unavailable["isError"], true);
    for arguments in [
        json!({"help":"actions","code":"return 1"}),
        json!({"help":"x\"); return process.env; //"}),
    ] {
        assert_eq!(
            handle(
                "tools/call",
                &json!({"name":"cowboy_read","arguments":arguments}),
                true
            )
            .await
            .unwrap()["isError"],
            true
        );
    }
    assert!(matches!(
        action(
            "cowboy_execute",
            &json!({"action":"review.start","arguments":{},"operation":"review-1"})
        ),
        Ok(Action::AgentInvoke {
            operation: Some(_),
            ..
        })
    ));
    assert!(matches!(
        action(
            "cowboy_receipt",
            &json!({"domain":"documents","operation":"edit-1"})
        ),
        Ok(Action::AgentInvoke {
            operation: None,
            ..
        })
    ));
    for arguments in [
        json!({"action":"shell/exec","arguments":{},"operation":"x"}),
        json!({"action":"review.start","arguments":{},"operation":"../x"}),
        json!({"action":"review.start","arguments":[],"operation":"x"}),
    ] {
        assert!(action("cowboy_execute", &arguments).is_err());
    }
    assert!(
        action(
            "cowboy_execute",
            &json!({"action":"future.operation","arguments":{},"operation":"x"})
        )
        .is_ok()
    );
    assert!(
        action(
            "cowboy_receipt",
            &json!({"domain":"future","operation":"x"})
        )
        .is_ok()
    );
    assert!(matches!(
        action(
            "cowboy_execute",
            &json!({"action":"accounts.login_start","arguments":{},"operation":"login-1"})
        ),
        Ok(Action::AgentInvoke {
            operation: Some(_),
            ..
        })
    ));
    assert!(matches!(
        action(
            "cowboy_receipt",
            &json!({"domain":"logins","operation":"login-1"})
        ),
        Ok(Action::AgentInvoke {
            operation: None,
            ..
        })
    ));
    assert!(matches!(
        action(
            "cowboy_execute",
            &json!({"action":"accounts.login_cancel","arguments":{},"operation":"login-1"})
        ),
        Ok(Action::AgentInvoke { action, operation: Some(operation), .. })
            if action == "accounts.login_cancel" && operation == "login-1"
    ));
}

#[test]
fn revocation_retry_uses_existing_execute_tool() {
    assert!(matches!(
        action("cowboy_execute", &json!({
            "action":"accounts.reconcile", "arguments":{}, "operation":"revoke-1"
        })),
        Ok(Action::AgentInvoke { action, operation: Some(operation), .. })
            if action == "accounts.reconcile" && operation == "revoke-1"
    ));
    for name in ["accounts.transition_plan", "accounts.transition_reconcile"] {
        assert!(matches!(
            action("cowboy_execute", &json!({
                "action":name,"arguments":{},"operation":"move-1"
            })),
            Ok(Action::AgentInvoke { action, operation: Some(operation), .. })
                if action == name && operation == "move-1"
        ));
    }
}

#[tokio::test]
async fn launch_descriptor_v2_compact_profile_survives_gateway_outage_and_comma_help() {
    let mut surface = Surface::from(true);
    surface.launch_profile = LaunchProfile {
        profile: Some("v2_compact".to_owned()),
        catalog_digest: Some("sha256:digest123".to_owned()),
        min_shim_version: Some("0.1.0".to_owned()),
    };
    assert!(surface.launch_profile.validate_shim_version());

    let init = handle(
        "initialize",
        &json!({"protocolVersion":"2025-06-18"}),
        surface.clone(),
    )
    .await
    .unwrap();
    assert_eq!(init["instructions"], INSTRUCTIONS);
    assert_eq!(
        init["capabilities"]["experimental"]["cowboyMcpProfile"]["profile"],
        "v2_compact"
    );
    let listed = handle("tools/list", &json!({}), surface).await.unwrap();
    let read_tool = listed["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "cowboy_read")
        .unwrap();
    assert_eq!(read_tool["description"], READ_DESCRIPTION);

    // Comma-batched help topic passes validation cleanly.
    assert!(matches!(
        action("cowboy_read", &json!({"help": "calls,review"})),
        Ok(Action::AgentRead { code, .. }) if code.contains("calls,review")
    ));
}

#[tokio::test]
async fn stateless_discovery_and_historical_initialize_use_one_surface() {
    let default = Surface::from(true);
    for protocol in PROTOCOL_VERSIONS {
        let mut historical = Surface::from(true);
        historical.launch_profile.profile = Some("v1_current".into());
        let init = handle(
            "initialize",
            &json!({"protocolVersion":protocol}),
            historical.clone(),
        )
        .await
        .unwrap();
        assert_eq!(init["protocolVersion"], *protocol);
        assert_eq!(init["instructions"], INSTRUCTIONS);
        assert_eq!(
            handle("tools/list", &Value::Null, historical)
                .await
                .unwrap(),
            handle("tools/list", &Value::Null, default.clone())
                .await
                .unwrap(),
        );
    }
    let meta = json!({"_meta":{"io.modelcontextprotocol/protocolVersion":blitz_protocol::VERSION,
        "io.modelcontextprotocol/clientCapabilities":{}}});
    let discovered = handle("server/discover", &meta, default.clone())
        .await
        .unwrap();
    assert_eq!(discovered["instructions"], INSTRUCTIONS);
    assert_eq!(
        discovered["supportedVersions"],
        json!([blitz_protocol::VERSION])
    );
    let tools = handle("tools/list", &meta, default.clone()).await.unwrap();
    blitz_protocol::profile::check("core", "ListToolsResult", &tools).unwrap();
    assert_eq!(tools["cacheScope"], "private");
    assert!(tools["ttlMs"].as_u64().unwrap() > 0);
    assert_eq!(tools["tools"], resident_tools());
    let err = handle(
        "tools/call",
        &json!({"name":"cowboy_execute","_meta":{"traceparent":"invalid"}}),
        default,
    )
    .await
    .unwrap_err();
    assert_eq!(
        err,
        (
            -32602,
            "invalid trace context; omit the optional trace metadata or supply a valid traceparent"
                .into()
        )
    );
}

#[test]
fn structured_tool_results_match_the_advertised_output_schema() {
    for (name, reply) in [
        (
            "cowboy_status",
            json!({"schema":1,"state":"ok","revision":"abc","session":{"id":"s"},"calls":{"enabled":true}}),
        ),
        (
            "cowboy_receipt",
            json!({"schema":1,"state":"ok","value":{"status":"unknown"}}),
        ),
    ] {
        let result = tool_result_for(name, reply);
        assert!(result["structuredContent"].is_object());
        assert_eq!(result["content"], json!([]));
        let tools = resident_tools();
        let tool = tools
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap();
        assert_eq!(tool["outputSchema"]["type"], "object");
        blitz_protocol::profile::application_schema(&tool["outputSchema"]).unwrap();
    }
}

#[test]
fn overflow_links_are_only_controller_envelope_metadata() {
    let uri = "cowboy://overflow/00000000-0000-0000-0000-000000000001";
    let link = json!({"type":"resource_link","uri":uri,"name":"Full result","mimeType":"application/json","size":20000});
    let reply = json!({"schema":1,"state":"ok","value":{"overflow":true,"resource_uri":uri},"resource_link":link});
    let result = tool_result_for("cowboy_read", reply);
    assert_eq!(result["content"][1], link);
    assert_eq!(result["content"][0]["type"], "text");
    let guest = tool_result_for(
        "cowboy_read",
        json!({"schema":1,"state":"ok","value":{"resource_link":link}}),
    );
    assert_eq!(guest["content"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn shim_errors_point_to_discovery_and_receipts_without_echoing_values() {
    let unknown = handle("tools/call", &json!({"name":"other-tool"}), true)
        .await
        .unwrap_err();
    assert_eq!(unknown.0, -32602);
    for tool in [
        "matrix_status",
        "matrix_read",
        "matrix_execute",
        "matrix_receipt",
        "cowboy_status",
        "cowboy_read",
        "cowboy_execute",
        "cowboy_receipt",
    ] {
        assert!(unknown.1.contains(tool));
    }
    let old = Surface {
        enabled: true,
        actions: false,
        ..Surface::default()
    };
    let reply = handle("tools/call", &json!({"name":"cowboy_execute"}), old)
        .await
        .unwrap();
    let error: Value = serde_json::from_str(reply["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(error["error"]["code"], "unsupported_capability");
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("matrix_status")
    );
    let overflow = handle(
        "resources/read",
        &json!({"uri":"cowboy://overflow/invalid"}),
        true,
    )
    .await
    .unwrap_err();
    assert_eq!(overflow.0, -32002);
    assert!(overflow.1.contains("expired") && overflow.1.contains("narrower projection"));

    let failed = tool_result(
        json!({"schema":1,"state":"error","error":{"code":"outcome_unknown","admission":"unknown"}}),
    );
    let error: Value =
        serde_json::from_str(failed["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(error["error"]["code"], "outcome_unknown");
    assert_eq!(error["error"]["admission"], "unknown");
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("matrix_receipt")
    );
    assert!(
        problems::error("context_unavailable")["error"]["message"]
            .as_str()
            .unwrap()
            .contains("connected Matrix session")
    );

    const PRIVATE: &str = "private-value-never-echo";
    for args in [
        json!({"action": [PRIVATE], "arguments":{}, "operation":"x"}),
        json!({"action":"control.apply", "operation":PRIVATE, "peer_wait_ms":PRIVATE}),
        json!({"action":"control.apply", "arguments": [PRIVATE], "operation":"x"}),
    ] {
        let message = action("cowboy_execute", &args).unwrap_err();
        assert!(!message.contains(PRIVATE), "{message}");
        assert!(message.contains("help:\"actions\""), "{message}");
    }
}

#[test]
fn matrix_and_cowboy_tools_share_validation_and_peer_wait_classification() {
    for (suffix, arguments) in [
        ("status", json!({})),
        ("status", json!({"unexpected":true})),
        (
            "read",
            json!({"code":"return await matrix.session.info();","timeout_ms":1000}),
        ),
        ("read", json!({"help":"calls,review"})),
        ("read", json!({"code":"return 1","timeout_ms":60001})),
        (
            "execute",
            json!({"action":"preferences.update","arguments":{},"operation":"fixture-op"}),
        ),
        (
            "execute",
            json!({"action":"preferences.update","arguments":[],"operation":"fixture-op"}),
        ),
        (
            "receipt",
            json!({"domain":"preferences","operation":"fixture-op"}),
        ),
        (
            "receipt",
            json!({"domain":"preferences","operation":"bad op"}),
        ),
    ] {
        assert_eq!(
            action(&format!("matrix_{suffix}"), &arguments),
            action(&format!("cowboy_{suffix}"), &arguments),
            "{suffix}"
        );
    }
    for prefix in ["matrix", "cowboy"] {
        assert!(cancellable_call(
            "tools/call",
            &json!({
                "name": format!("{prefix}_execute"),
                "arguments": {
                    "action": "control.apply",
                    "arguments": {"name":"sessions.delegate","input":{"wait_ms_before_async":100}},
                    "operation":"fixture-op"
                }
            })
        ));
    }
}

// A subprocess supplies private, synthetic local gateway wiring so the tests
// never alter the parallel test process's environment or contact a real session.
#[tokio::test]
async fn matrix_and_cowboy_tools_route_through_one_gateway_child() {
    if std::env::var_os("COWBOY_TEST_DUAL_TOOLS").is_none() {
        return;
    }
    let surface = available();
    if std::env::var_os("COWBOY_TEST_INVALID_MATRIX_CONTEXT").is_some() {
        assert!(!surface.enabled);
        assert!(matches!(wiring(), Err("invalid_context")));
        return;
    }
    assert!(surface.enabled && surface.actions);
    assert_eq!(
        surface.launch_profile.profile.as_deref(),
        Some("v2_compact")
    );
    let socket_path = std::env::var_os("COWBOY_TEST_DUAL_TOOLS").unwrap();
    let listener = tokio::net::UnixListener::bind(socket_path).unwrap();
    let (uri, cap) = (
        "cowboy://overflow/00000000-0000-0000-0000-000000000001",
        "a".repeat(64),
    );
    let replies = [
        (
            "status",
            json!({}),
            json!({"schema":1,"state":"ok","revision":"fixture","session":{"id":"s"},"actions":true}),
        ),
        (
            "read",
            json!({"code":"return await matrix.sessions.list({limit:1});"}),
            json!({"schema":1,"state":"ok","value":{"sessions":[{"id":"s"}],"next":"s"}}),
        ),
        (
            "read",
            json!({"help":"index"}),
            json!({"schema":1,"state":"ok","value":{"revision":"fixture"}}),
        ),
        (
            "read",
            json!({"code":"return 1;"}),
            json!({"schema":1,"state":"ok","value":{"overflow":true,"resource_uri":uri},"resource_link":{"type":"resource_link","uri":uri,"mimeType":"application/json","name":"Full result"}}),
        ),
        (
            "execute",
            json!({"action":"preferences.update","arguments":{},"operation":"fixture-op"}),
            json!({"schema":1,"state":"ok","value":{"operation":"fixture-op","status":"applied"}}),
        ),
        (
            "receipt",
            json!({"domain":"preferences","operation":"fixture-op"}),
            json!({"schema":1,"state":"ok","value":{"operation":"fixture-op","status":"applied"}}),
        ),
        (
            "execute",
            json!({"action":"preferences.update","arguments":{},"operation":"fixture-op"}),
            json!({"schema":1,"state":"error","error":{"code":"operation_conflict","admission":"not_submitted"}}),
        ),
    ];
    for (suffix, arguments, reply) in replies {
        let expected = action(&format!("cowboy_{suffix}"), &arguments).unwrap();
        let mut results = Vec::new();
        // Every request must carry exactly the same validated action and
        // original operation regardless of the advertised tool spelling.
        for prefix in ["matrix", "cowboy"] {
            let serve = async {
                let (stream, _) = listener.accept().await.unwrap();
                let (read, mut write) = stream.into_split();
                let mut line = String::new();
                BufReader::new(read).read_line(&mut line).await.unwrap();
                let request =
                    crate::managed_calls::protocol::LocalRequest::parse(line.as_bytes()).unwrap();
                assert_eq!(request.capability, cap);
                assert_eq!(request.action, expected);
                let mut bytes = serde_json::to_vec(&reply).unwrap();
                bytes.push(b'\n');
                write.write_all(&bytes).await.unwrap();
            };
            let params = json!({"name":format!("{prefix}_{suffix}"),"arguments":arguments});
            let (_, result) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                tokio::join!(serve, handle("tools/call", &params, surface.clone()))
            })
            .await
            .unwrap();
            results.push(result.unwrap());
        }
        assert_eq!(results[0], results[1], "{suffix}");
        if suffix == "status" || suffix == "receipt" {
            assert!(results[0]["structuredContent"].is_object());
        }
        if reply.get("resource_link").is_some() {
            assert_eq!(results[0]["content"][1], reply["resource_link"]);
        }
        if reply["state"] == "error" {
            assert_eq!(results[0]["isError"], true);
            assert!(
                results[0]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("operation_conflict")
            );
            assert!(
                results[0]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("receipt")
            );
        }
    }
    // Leave the gateway read open. Both an explicit cancellation and EOF
    // must close its one-shot socket without waiting for a server response.
    for cancel in [true, false] {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let (mut client, input) = tokio::io::duplex(4096);
            let server = tokio::spawn(serve_io(input, tokio::io::sink(), surface.clone()));
            let call = json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
                "params":{"name":"matrix_read","arguments":{"code":"while(true){}"}}});
            client.write_all(format!("{call}\n").as_bytes()).await.unwrap();
            let (socket, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(socket);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            assert!(line.contains("agent_read"));
            if cancel {
                let stop = json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":9}});
                client.write_all(format!("{stop}\n").as_bytes()).await.unwrap();
            } else {
                client.shutdown().await.unwrap();
            }
            assert_eq!(reader.read_line(&mut line).await.unwrap(), 0);
            drop(client);
            server.await.unwrap().unwrap();
        }).await.expect("gateway socket still held by the read program");
    }
    let mut read_only = surface;
    read_only.actions = false;
    for prefix in ["matrix", "cowboy"] {
        for suffix in ["execute", "receipt"] {
            let result = handle(
                "tools/call",
                &json!({"name":format!("{prefix}_{suffix}")}),
                read_only.clone(),
            )
            .await
            .unwrap();
            assert_eq!(result["isError"], true);
            assert!(
                result["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("unsupported_capability")
            );
        }
    }
}

#[test]
fn matrix_and_cowboy_context_env_admit_identical_tool_calls() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("context.json");
    let socket = root.path().join("gateway.sock");
    std::fs::write(
        &path,
        json!({
            "schema":1,"socket":socket,"capability":"a".repeat(64),
            "cowboy_mcp_profile":"v2_compact"
        })
        .to_string(),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    for env_name in ["COWBOY_CALL_CONTEXT", "MATRIX_CALL_CONTEXT"] {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "agent_mcp::tests::matrix_and_cowboy_tools_route_through_one_gateway_child",
                "--nocapture",
            ])
            .env_remove("MATRIX_CALL_CONTEXT")
            .env_remove("COWBOY_CALL_CONTEXT")
            .env_remove("MATRIX_SESSION_EXTENSIONS")
            .env_remove("COWBOY_SESSION_EXTENSIONS")
            .env("COWBOY_TEST_DUAL_TOOLS", &socket)
            .env(env_name, &path);
        if env_name == "MATRIX_CALL_CONTEXT" {
            // Matrix is authoritative even if an older descriptor was left
            // behind during a worker-generation transition.
            command.env("COWBOY_CALL_CONTEXT", "invalid-relative-legacy");
        }
        let result = command.output().unwrap();
        assert!(
            result.status.success(),
            "{env_name}: {} {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        std::fs::remove_file(&socket).unwrap();
    }
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "agent_mcp::tests::matrix_and_cowboy_tools_route_through_one_gateway_child",
        ])
        .env("COWBOY_TEST_DUAL_TOOLS", &socket)
        .env("COWBOY_TEST_INVALID_MATRIX_CONTEXT", "1")
        .env("MATRIX_CALL_CONTEXT", "invalid-relative-primary")
        .env("COWBOY_CALL_CONTEXT", &path)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
}

#[test]
fn rows_with_logs_keep_metadata_and_validate_shapes() {
    use super::*;
    let encode = |items: Value| {
        tool_result(json!({"state":"ok","value":{"encoding":"rows","items":items},"logs":["ok"]}))
    };
    let value = encode(json!([{"id":0},{"id":false}]));
    let body: Value = serde_json::from_str(value["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        body,
        json!({"value":{"columns":["id"],"rows":[[0],[false]]},"logs":["ok"]})
    );
    assert_eq!(encode(json!([{"id":0},{}]))["isError"], true);
}

#[test]
fn program_cancel_only_tracks_reads_and_existing_peer_waits() {
    use super::*;
    for prefix in ["matrix", "cowboy"] {
        let read = json!({"name":format!("{prefix}_read"),"arguments":{"code":"return 1"}});
        assert!(cancellable_call("tools/call", &read));
        assert!(!cancellable_call("tools/list", &read));
        let write = json!({"name":format!("{prefix}_execute"),"arguments":{"action":"preferences.update","operation":"write"}});
        assert!(!cancellable_call("tools/call", &write));
    }
}
