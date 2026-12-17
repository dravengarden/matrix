//! Servers of revision 2026-07-28, which have no handshake, and the fallback
//! for every earlier revision.
use super::*;
use crate::machine_plugins::{McpProcess, McpSessions, NeverSent};
use serde_json::Value;

/// Logs each start and each received line, then answers from `cases`.
async fn server(cases: &str) -> (MachinePluginStore, ProcessProfile, tempfile::TempDir) {
    let cases = cases.to_owned();
    installed_server(|root| {
        format!(
            r#"#!/bin/sh
if [ "$1" = --version ]; then echo fixture; exit 0; fi
echo "$$" >> '{root}/starts'
while IFS= read -r line; do
printf '%s\n' "$line" >> '{root}/received'
case "$line" in
{cases}
esac
done
"#,
            root = root.display()
        )
    })
    .await
}

fn lines(root: &tempfile::TempDir, name: &str) -> Vec<String> {
    std::fs::read_to_string(root.path().join(name))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn received(root: &tempfile::TempDir) -> Vec<Value> {
    lines(root, "received")
        .iter()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

async fn open(
    store: &MachinePluginStore,
    profile: &ProcessProfile,
) -> (
    McpProcess,
    PluginExecutionScope,
    crate::machine_plugins::McpOwner,
) {
    let scope = PluginExecutionScope::new(Some(&profile.service_id), "hawk");
    let (invocation, owner) = scope.mcp(profile.clone()).unwrap();
    (
        store.open_mcp(invocation, None).await.unwrap(),
        scope,
        owner,
    )
}

fn initialize() -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{}}})
}

fn call(id: u64) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"fixture_read","arguments":{}}})
}

const DISCOVERED: &str = r#"*server/discover*) echo '{"jsonrpc":"2.0","id":"matrix-discover","result":{"resultType":"complete","ttlMs":60000,"cacheScope":"public","supportedVersions":["2026-07-28"],"capabilities":{"tools":{}},"_meta":{"io.modelcontextprotocol/serverInfo":{"name":"stateless-fixture","version":"2.0.0"}}}}' ;;"#;
const HANDSHAKE: &str = r#"*'"initialize"'*) echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{},"serverInfo":{"name":"earlier","version":"1"}}}' ;;
*tools/call*) echo '{"jsonrpc":"2.0","id":3,"result":{"content":[]}}' ;;"#;

#[tokio::test]
async fn a_stateless_server_gets_its_version_with_every_request_and_no_handshake() {
    let (store, profile, root) = server(&format!(
        r#"{DISCOVERED}
*tools/list*) echo '{{"jsonrpc":"2.0","id":2,"result":{{"resultType":"complete","ttlMs":1,"cacheScope":"private","tools":[{{"name":"fixture_read"}},{{"name":"unsigned_execute"}}]}}}}' ;;
*tools/call*'"id":4'*|*'"id":4'*tools/call*) echo '{{"jsonrpc":"2.0","id":4,"result":{{"resultType":"input_required","inputRequests":{{}}}}}}' ;;
*tools/call*) echo '{{"jsonrpc":"2.0","id":3,"result":{{"resultType":"complete","content":[]}}}}' ;;"#
    ))
    .await;
    let (process, _scope, _owner) = open(&store, &profile).await;
    assert_eq!(
        process.request(initialize()).await.unwrap(),
        json!({"jsonrpc":"2.0","id":1,"result":{
            "protocolVersion":"2025-11-25","capabilities":{"tools":{}},
            "serverInfo":{"name":"stateless-fixture","version":"2.0.0"}}})
    );
    process
        .request(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
        .await
        .unwrap();
    assert_eq!(
        process
            .request(json!({"jsonrpc":"2.0","id":9,"method":"ping"}))
            .await
            .unwrap()["result"],
        json!({})
    );
    assert_eq!(
        process
            .request(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}))
            .await
            .unwrap()["result"],
        json!({"tools":[{"name":"fixture_read"}]})
    );
    assert_eq!(
        process.request(call(3)).await.unwrap()["result"],
        json!({"content":[]})
    );
    // A server that asks for input did not finish: an error, not a result.
    assert_eq!(
        process.request(call(4)).await.unwrap()["error"]["code"],
        -32603
    );
    let received = received(&root);
    assert_eq!(
        received
            .iter()
            .map(|message| message["method"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["server/discover", "tools/list", "tools/call", "tools/call"]
    );
    for message in &received {
        let meta = &message["params"]["_meta"];
        assert_eq!(
            meta["io.modelcontextprotocol/protocolVersion"],
            "2026-07-28"
        );
        assert!(meta["io.modelcontextprotocol/clientCapabilities"].is_object());
        assert!(meta["io.modelcontextprotocol/clientInfo"]["name"].is_string());
    }
    assert_eq!(lines(&root, "starts").len(), 1);
}

#[tokio::test]
async fn an_earlier_server_keeps_its_process_and_is_probed_once() {
    for refusal in [
        r#"{"code":-32601,"message":"Method not found"}"#,
        r#"{"code":-32022,"message":"Unsupported","data":{"supported":["2025-06-18"],"requested":"2026-07-28"}}"#,
    ] {
        let (store, profile, root) = server(&format!(
            "*server/discover*) echo '{{\"jsonrpc\":\"2.0\",\"id\":\"matrix-discover\",\"error\":{refusal}}}' ;;\n{HANDSHAKE}"
        ))
        .await;
        for _ in 0..2 {
            let (process, _scope, _owner) = open(&store, &profile).await;
            let reply = process.request(initialize()).await.unwrap();
            assert_eq!(reply["result"]["serverInfo"]["name"], "earlier");
            process.request(call(3)).await.unwrap();
        }
        let methods: Vec<_> = received(&root)
            .iter()
            .map(|message| message["method"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            methods,
            [
                "server/discover",
                "initialize",
                "tools/call",
                "initialize",
                "tools/call"
            ]
        );
        // Requests of the earlier revision are not rewritten.
        assert!(received(&root)[2]["params"].get("_meta").is_none());
        assert_eq!(lines(&root, "starts").len(), 2);
    }
}

#[tokio::test]
async fn a_server_that_is_silent_exits_or_garbles_the_probe_gets_a_fresh_process() {
    for probe in [
        "*server/discover*) : ;;",
        "*server/discover*) exit 1 ;;",
        "*server/discover*) echo 'not json' ;;",
        // A late reply on the old process would be taken for the handshake's.
        "*server/discover*) /run/current-system/sw/bin/sleep 6; echo late ;;",
    ] {
        let (store, profile, root) = server(&format!("{probe}\n{HANDSHAKE}")).await;
        let (process, _scope, _owner) = open(&store, &profile).await;
        let reply = process.request(initialize()).await.unwrap();
        assert_eq!(reply["result"]["serverInfo"]["name"], "earlier", "{probe}");
        let starts = lines(&root, "starts");
        assert_eq!(starts.len(), 2, "{probe}");
        gone(starts[0].parse().unwrap()).await;
    }
}

#[tokio::test]
async fn a_server_without_a_common_version_is_an_error() {
    let (store, profile, root) = server(&format!(
        "*server/discover*) echo '{{\"jsonrpc\":\"2.0\",\"id\":\"matrix-discover\",\"error\":{{\"code\":-32022,\"message\":\"Unsupported\",\"data\":{{\"supported\":[\"2027-03-30\"]}}}}}}' ;;\n{HANDSHAKE}"
    ))
    .await;
    let (process, _scope, _owner) = open(&store, &profile).await;
    assert!(process.request(initialize()).await.is_err());
    assert_eq!(received(&root).len(), 1);
    gone(lines(&root, "starts")[0].parse().unwrap()).await;
}

#[tokio::test]
async fn an_idle_process_stops_and_its_handle_reports_an_unsent_request() {
    let (store, profile, root) = server(&format!("{DISCOVERED}\n{HANDSHAKE}")).await;
    let scope = std::sync::Arc::new(PluginExecutionScope::new(Some(&profile.service_id), "hawk"));
    let sessions = McpSessions::new(&scope);
    let idle = Some(Duration::from_secs(2));
    let handle = sessions.open(&store, profile.clone(), idle).await.unwrap();
    sessions.request(&handle, initialize()).await.unwrap();
    // A request restarts the interval; a renewal does not.
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_millis(900)).await;
        sessions.request(&handle, call(3)).await.unwrap();
        sessions.renew(&handle, &profile).unwrap();
    }
    let pid = lines(&root, "starts")[0].parse().unwrap();
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_millis(900)).await;
        let _ = sessions.renew(&handle, &profile);
    }
    gone(pid).await;
    let sent = received(&root).len();
    let error = sessions.request(&handle, call(3)).await.unwrap_err();
    assert!(error.is::<NeverSent>(), "{error:#}");
    assert_eq!(received(&root).len(), sent);
    assert!(sessions.renew(&handle, &profile).is_err());
    let next = sessions.open(&store, profile, None).await.unwrap();
    sessions.request(&next, initialize()).await.unwrap();
    assert_eq!(lines(&root, "starts").len(), 2);
}

#[tokio::test]
async fn a_stateless_server_that_exited_answers_no_ping() {
    let once = DISCOVERED.replace(" ;;", "; exit 0 ;;");
    let (store, profile, root) = server(&format!("{once}\n{HANDSHAKE}")).await;
    let (process, _scope, _owner) = open(&store, &profile).await;
    let reply = process.request(initialize()).await.unwrap();
    assert_eq!(reply["result"]["serverInfo"]["name"], "stateless-fixture");
    // The exit itself is asynchronous; a zombie still has its /proc entry.
    let stat = format!("/proc/{}/stat", lines(&root, "starts")[0]);
    while !std::fs::read_to_string(&stat).is_ok_and(|stat| stat.contains(") Z ")) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let ping = json!({"jsonrpc":"2.0","id":9,"method":"ping"});
    let error = process.request(ping.clone()).await.unwrap_err();
    assert!(error.to_string().contains("exited"), "{error:#}");
    // The handle ended with it, and no second process was started.
    let error = process.request(ping).await.unwrap_err();
    assert!(error.is::<NeverSent>(), "{error:#}");
    assert_eq!(lines(&root, "starts").len(), 1);
}
