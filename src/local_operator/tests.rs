use super::*;
use clap::Parser;
use std::os::unix::fs::{PermissionsExt as _, symlink};

#[test]
fn host_grant_is_explicit_private_revocable_and_epoch_bound() {
    let root = tempfile::tempdir().unwrap();
    let dir = directory(root.path()).unwrap();
    let live = Arc::new(AtomicBool::new(true));
    assert!(Grant::capture(&dir, uid(), live.clone()).is_err());
    enable(&dir).unwrap();
    assert!(Grant::capture(&dir, uid().saturating_add(1), live.clone()).is_err());
    let grant = Grant::capture(&dir, uid(), live.clone()).unwrap();
    assert!(grant.current());
    assert_eq!(
        grant.actor(),
        crate::plugin_operation::Actor::Admin {
            account: format!("unix-uid:{}", uid())
        }
    );
    enable(&dir).unwrap();
    assert!(
        !grant.current(),
        "a replacement policy cannot renew an existing operation"
    );
    let fresh = Grant::capture(&dir, uid(), live.clone()).unwrap();
    std::fs::set_permissions(dir.join(GRANT_NAME), std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!fresh.current());
    assert!(Grant::capture(&dir, uid(), live.clone()).is_err());
    std::fs::set_permissions(dir.join(GRANT_NAME), std::fs::Permissions::from_mode(0o600)).unwrap();
    live.store(false, Ordering::Release);
    assert!(!fresh.current());
    assert!(Grant::capture(&dir, uid(), live).is_err());
}

#[test]
fn host_policy_refuses_symlinks_hardlinks_wrong_schema_and_shared_directories() {
    let root = tempfile::tempdir().unwrap();
    let dir = directory(root.path()).unwrap();
    enable(&dir).unwrap();
    let path = dir.join(GRANT_NAME);
    let original = dir.join("original.json");
    std::fs::rename(&path, &original).unwrap();
    symlink(&original, &path).unwrap();
    assert!(policy(&dir).is_err());
    std::fs::remove_file(&path).unwrap();
    std::fs::hard_link(&original, &path).unwrap();
    assert!(policy(&dir).is_err());
    std::fs::remove_file(&path).unwrap();
    enable(&dir).unwrap();
    std::fs::write(&path, br#"{"schema":2,"generation":"untrusted"}"#).unwrap();
    assert!(policy(&dir).is_err());
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(directory(root.path()).is_err());
}

#[derive(Parser)]
struct TestCli {
    #[command(flatten)]
    args: OperatorArgs,
}

#[test]
fn install_cli_requires_a_version_digest_and_durable_operation_identity() {
    assert!(
        TestCli::try_parse_from([
            "operator",
            "install",
            "--machine",
            "hawk",
            "--plugin",
            "claude-code"
        ])
        .is_err()
    );
    let args = TestCli::try_parse_from([
        "operator",
        "upgrade",
        "--machine",
        "hawk",
        "--plugin",
        "claude-code",
        "--version",
        "3.1.24",
        "--digest",
        &format!("sha256:{}", "a".repeat(64)),
        "--operation-id",
        "reviewed-operation-1",
    ])
    .unwrap();
    assert!(
        matches!(args.args.command, OperatorCommand::Install { operation_id, .. } if operation_id == "reviewed-operation-1")
    );
    assert!(TestCli::try_parse_from(["operator", "shell", "anything"]).is_err());
}

#[test]
fn durable_state_cli_names_exactly_one_machine_and_nothing_else() {
    assert!(TestCli::try_parse_from(["operator", "durable-state"]).is_err());
    assert!(
        TestCli::try_parse_from(["operator", "durable-state", "--machine", "hawk", "--all"])
            .is_err()
    );
    let args = TestCli::try_parse_from(["operator", "durable-state", "--machine", "hawk"]).unwrap();
    assert!(
        matches!(args.args.command, OperatorCommand::DurableState { machine } if machine == "hawk")
    );
}

#[test]
fn installation_reconciliation_cli_requires_the_exact_fenced_identity() {
    assert!(
        TestCli::try_parse_from([
            "operator",
            "reconcile-install",
            "--machine",
            "macbook-air",
            "--plugin",
            "claude-code",
        ])
        .is_err()
    );
    let args = TestCli::try_parse_from([
        "operator",
        "reconcile-install",
        "--machine",
        "macbook-air",
        "--plugin",
        "claude-code",
        "--operation-id",
        "macbook-air-claude-code-3-1-30-converge",
    ])
    .unwrap();
    assert!(matches!(
        args.args.command,
        OperatorCommand::ReconcileInstall { operation_id, .. }
            if operation_id == "macbook-air-claude-code-3-1-30-converge"
    ));
}

#[test]
fn a_broken_session_is_deleted_only_with_the_confirmation() {
    let verb = ["operator", "delete-broken-session", "--session", "s"];
    assert!(TestCli::try_parse_from(verb).is_err());
    let args = verb.iter().chain(&["--lose-unstored-output"]);
    let args = TestCli::try_parse_from(args).unwrap().args;
    assert!(matches!(
        args.command,
        OperatorCommand::DeleteBrokenSession { session, lose_unstored_output: true }
            if session == "s"
    ));
}

#[test]
fn old_copies_are_erased_only_with_their_number() {
    let command = |args: &[&str]| {
        let args = ["operator"].iter().chain(args);
        TestCli::try_parse_from(args).map(|cli| cli.args.command)
    };
    let counted = command(&["deleted-drafts"]);
    assert!(matches!(counted, Ok(OperatorCommand::DeletedDrafts)));
    assert!(command(&["erase-deleted-drafts"]).is_err());
    let erase = command(&["erase-deleted-drafts", "--drafts", "2"]);
    assert!(matches!(
        erase,
        Ok(OperatorCommand::EraseDeletedDrafts { drafts: 2 })
    ));
    let (method, path, body, _) = deleted_drafts(None);
    assert_eq!((method, body), (reqwest::Method::GET, None));
    assert_eq!(path, ["deleted-drafts"]);
    let (method, path, body, _) = deleted_drafts(Some(2));
    assert_eq!(method, reqwest::Method::POST);
    assert_eq!(path, ["deleted-drafts", "erase"]);
    assert_eq!(body, Some(json!({"drafts": 2})));
}

#[test]
fn transcripts_move_only_with_a_place() {
    let request = |args: &[&str]| {
        let args = ["operator", "transcript-moves"].iter().chain(args);
        let cli = TestCli::try_parse_from(args).ok()?;
        let OperatorCommand::TranscriptMoves {
            to,
            sessions,
            count,
            stop,
        } = cli.args.command
        else {
            panic!("transcript-moves");
        };
        let (method, path, body, _) = moves("transcript-moves", to, sessions, count, stop);
        Some((method, path.join("/"), body))
    };
    let (get, post) = (reqwest::Method::GET, reqwest::Method::POST);
    assert_eq!(request(&[]), Some((get, "transcript-moves".into(), None)));
    let start = |body| Some((post.clone(), "transcript-moves/start".into(), Some(body)));
    assert_eq!(
        request(&["--to", "home", "--count", "3"]),
        start(json!({"to": "home", "sessions": [], "count": 3}))
    );
    assert_eq!(
        request(&["--to", "main", "--session", "a", "--session", "b"]),
        start(json!({"to": "main", "sessions": ["a", "b"]}))
    );
    let stop = (post.clone(), "transcript-moves/stop".into(), None);
    assert_eq!(request(&["--stop"]), Some(stop));
    for wrong in [
        &["--count", "3"][..],
        &["--session", "a"],
        &["--to", "home", "--stop"],
        &["--to", "home", "--session", "a", "--count", "1"],
    ] {
        assert_eq!(request(wrong), None, "{wrong:?}");
    }
}

#[test]
fn a_held_session_is_settled_only_with_a_side() {
    let request = |args: &[&str]| {
        let args = ["operator"].iter().chain(args);
        let cli = TestCli::try_parse_from(args).ok()?;
        let (method, path, body, _) = match cli.args.command {
            OperatorCommand::HeldSession { session, keep } => {
                shown_or_kept(vec!["sessions".into(), session, "held".into()], keep)
            }
            OperatorCommand::SessionHold(hold) => hold.request(),
            _ => panic!("another command"),
        };
        Some((method, path.join("/"), body))
    };
    let (get, post) = (reqwest::Method::GET, reqwest::Method::POST);
    let session = ["held-session", "--session", "a"];
    let path = "sessions/a/held".to_owned();
    assert_eq!(request(&session), Some((get.clone(), path.clone(), None)));
    for side in ["hub", "actor"] {
        let args = [&session[..], &["--keep", side]].concat();
        let body = Some(json!({"keep": side}));
        assert_eq!(request(&args), Some((post.clone(), path.clone(), body)));
    }
    let hold = "session-hold".to_owned();
    assert_eq!(request(&["session-hold"]), Some((get, hold.clone(), None)));
    let body = Some(json!({"keep": "hub"}));
    assert_eq!(
        request(&["session-hold", "--keep", "hub"]),
        Some((post.clone(), hold, body))
    );
    let release = ["session-hold", "--release", "restore:7"];
    for (which, sessions, all) in [
        (&["--all"][..], json!([]), true),
        (
            &["--session", "a", "--session", "b"],
            json!(["a", "b"]),
            false,
        ),
    ] {
        let args = [&release[..], which].concat();
        let body = Some(json!({"hold": "restore:7", "sessions": sessions, "all": all}));
        let path = "session-hold/release".to_owned();
        assert_eq!(request(&args), Some((post.clone(), path, body)));
    }
    for wrong in [
        &["held-session"][..],
        &["held-session", "--keep", "hub"],
        &["held-session", "--session", "a", "--keep", "both"],
        &["session-hold", "--keep", "actor"],
        &release,
        &["session-hold", "--all"],
        &["session-hold", "--session", "a"],
        &[&release[..], &["--all", "--session", "a"]].concat(),
        &[&release[..], &["--all", "--keep", "hub"]].concat(),
    ] {
        assert_eq!(request(wrong), None, "{wrong:?}");
    }
}

#[test]
fn sessions_move_only_with_a_place() {
    let request = |args: &[&str]| {
        let args = ["operator", "session-moves"].iter().chain(args);
        let cli = TestCli::try_parse_from(args).ok()?;
        let OperatorCommand::SessionMoves {
            to,
            sessions,
            count,
            stop,
            begin,
        } = cli.args.command
        else {
            panic!("session-moves");
        };
        let begin = begins(&begin).ok()?;
        let request = begin.unwrap_or_else(|| moves("session-moves", to, sessions, count, stop));
        let (method, path, body, _) = request;
        Some((method, path.join("/"), body))
    };
    let (get, post) = (reqwest::Method::GET, reqwest::Method::POST);
    assert_eq!(request(&[]), Some((get, "session-moves".into(), None)));
    let start = |body| Some((post.clone(), "session-moves/start".into(), Some(body)));
    assert_eq!(
        request(&["--to", "home", "--count", "3"]),
        start(json!({"to": "home", "sessions": [], "count": 3}))
    );
    assert_eq!(
        request(&["--to", "main", "--session", "a", "--session", "b"]),
        start(json!({"to": "main", "sessions": ["a", "b"]}))
    );
    let stop = (post.clone(), "session-moves/stop".into(), None);
    assert_eq!(request(&["--stop"]), Some(stop));
    let begin = |on: bool| {
        let body = json!({"provider": "codex", "on": on});
        Some((post.clone(), "session-moves/begin".into(), Some(body)))
    };
    assert_eq!(request(&["--begin", "codex", "on"]), begin(true));
    assert_eq!(request(&["--begin", "codex", "off"]), begin(false));
    for wrong in [
        &["--begin", "codex"][..],
        &["--begin", "codex", "maybe"],
        &["--begin", "codex", "on", "--stop"],
        &["--begin", "codex", "on", "--to", "home", "--count", "1"],
        &["--count", "3"],
        &["--session", "a"],
        &["--to", "home", "--stop"],
        &["--to", "home", "--session", "a", "--count", "1"],
    ] {
        assert_eq!(request(wrong), None, "{wrong:?}");
    }
}
