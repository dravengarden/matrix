//! The exact launch of a Claude worker, recorded. A runtime migration must not
//! change it (req-ev1a05, req-ev1a10). `tools/check-claude-boundary.ts` watches
//! the sources that produce it; this test watches the result. The fixed
//! `systemd-run` arguments are part of `spawn_worker`, which only that check
//! covers.
use super::claude_launch;

/// Update this only together with a reviewed change of the Claude launch.
const ARGUMENTS: &[&str] = &[
    "--socket",
    "$STATE/broker.sock",
    "--session-id",
    "claude-session",
    "--provider",
    "claude-code",
    "--provider-version",
    "$RELEASE",
    "--provider-generation-digest",
    "signed",
    "--cwd",
    "/runtime/claude-session",
    "--generation",
    "worker",
    "--provider-auth-generation",
    "1",
    "--execution-binding",
    "$BINDING",
];
const ENVIRONMENT: &[(&str, &str)] = &[
    ("COWBOY_PROVIDER_PACKAGE_PATH", "$STATE/provider.json"),
    ("COWBOY_PROVIDER_ENTRYPOINT", "/runtime/bin/claude"),
    ("HOME", "$STATE/home"),
];
const UNIT: &[&str] = &["--property=RestrictAddressFamilies=AF_INET AF_UNIX AF_NETLINK"];
const FLOOR_UNIT: &[&str] = &[
    "--property=RestrictAddressFamilies=AF_INET AF_UNIX AF_NETLINK",
    "--property=UnsetEnvironment=HTTP_PROXY HTTPS_PROXY ALL_PROXY NO_PROXY http_proxy https_proxy all_proxy no_proxy FTP_PROXY ftp_proxy CLAUDE_CODE_HTTP_PROXY CLAUDE_CODE_HTTPS_PROXY ANTHROPIC_BASE_URL ANTHROPIC_CUSTOM_HEADERS NODE_TLS_REJECT_UNAUTHORIZED",
];

fn binding() -> serde_json::Value {
    serde_json::json!({
        "schema": 1, "id": "11111111111111111111111111111111", "revision": 1,
        "runtime": {"machine_id": "runtime", "cwd": "/runtime/claude-session"},
        "environment": {"machine_id": "target", "id": "22222222222222222222222222222222",
            "incarnation": "33333333333333333333333333333333",
            "executor_digest": format!("sha256:{}", "a".repeat(64)), "protocol": 1},
        "workspace": {"id": "matrix", "worktree_id": "claude-session",
            "source_path": "/source", "cwd": "/worktrees/claude-session"},
        "access": "project",
    })
}

/// The Provider release stamp changes with every packaging of the same client.
fn release() -> String {
    let source: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../plugins/claude-code/provider.json"
    ))
    .unwrap();
    source["version"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn claude_launch_matches_the_recorded_baseline() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().display().to_string();
    let release = release();
    let normal = |value: &str| {
        value
            .replace(&state, "$STATE")
            .replace(&release, "$RELEASE")
    };
    let (arguments, environment, unit) = claude_launch(root.path(), &binding()).await;
    let mut arguments: Vec<_> = arguments
        .iter()
        .map(|value| normal(value.to_str().unwrap()))
        .collect();
    // Session data, except that the plugin names the executor it accepts.
    let last = arguments.last_mut().unwrap();
    let mut sent: serde_json::Value = serde_json::from_str(last).unwrap();
    sent["environment"]["executor_digest"] = binding()["environment"]["executor_digest"].clone();
    assert_eq!(sent, binding());
    "$BINDING".clone_into(last);
    let environment: Vec<_> = environment
        .iter()
        .map(|(name, value)| (*name, normal(value)))
        .collect();
    let recorded: Vec<_> = ENVIRONMENT
        .iter()
        .map(|(name, value)| (*name, (*value).to_owned()))
        .collect();
    // One comparison, so that a failure shows every difference.
    let unit: Vec<_> = unit.iter().map(|value| value.to_str().unwrap()).collect();
    assert_eq!(
        (arguments, environment, unit),
        (
            ARGUMENTS.iter().map(|value| (*value).to_owned()).collect(),
            recorded,
            UNIT.to_vec()
        )
    );
}

/// Where a Machine floor admits Anthropic, the unit also drops proxy and
/// endpoint overrides, whatever the plugin declares.
#[tokio::test]
async fn claude_launch_under_a_machine_floor_matches_the_recorded_baseline() {
    let root = tempfile::tempdir().unwrap();
    let binding = binding();
    let launch = crate::machine_floor::TEST_ADMITTED_VENDOR
        .scope("claude-code", claude_launch(root.path(), &binding));
    assert_eq!(launch.await.2, FLOOR_UNIT);
}
