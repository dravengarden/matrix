//! Exercise the installed command words against a synthetic worker socket.
#![allow(clippy::disallowed_methods)]
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::{fs::PermissionsExt, net::UnixListener},
    process::Command,
};

#[test]
fn legacy_commands_share_worker_protocol_and_operation_ids() {
    let dir = std::env::temp_dir().join(format!("matrix-words-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("context");
    let socket = dir.join("sock");
    let listener = UnixListener::bind(&socket).unwrap();
    std::fs::write(
        &path,
        json!({"schema":1,"capability":"b".repeat(64),"socket":socket}).to_string(),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let file = dir.join("request");
    std::fs::write(&file,json!({"schema":1,"purpose":"analysis","request_id":"job","instruction":"read","access":"read-only","context":{"scope":"current-worktree"},"conversation":{"mode":"fresh"}}).to_string()).unwrap();
    for (cmd, action) in [
        (
            "session prompt s text --notify --operation op",
            "control.apply",
        ),
        (
            "session new codex --machine m --operation op",
            "sessions.create",
        ),
        ("session info s", "sessions.info"),
        ("session clear s --yes --operation op", "sessions.reset"),
        ("session delete s --yes --operation op", "sessions.delete"),
        (
            "session queue-policy s --mode tool_boundary --revision 2 --operation op",
            "queue.policy_set",
        ),
        ("call result c", "calls.result"),
        ("calls wait c --timeout-ms 0", "calls.wait"),
        ("codex --request-file request --notify", "calls.start"),
        ("review --risk routine --notify", "review.start"),
    ] {
        let server = listener.try_clone().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let v: Value = serde_json::from_str(&line).unwrap();
            let body = &v["action"];
            let name = match body["action"].as_str() {
                Some("control.apply") if action != "control.apply" => {
                    assert_eq!(body["operation"], "op");
                    &body["arguments"]["name"]
                }
                _ => &body["action"],
            };
            assert_eq!(*name, action);
            let input = &body["arguments"]["input"];
            if action == "sessions.create" {
                assert_eq!(
                    *input,
                    json!({"body":{"provider":"codex","machine_id":"m"}})
                );
            }
            if action == "queue.policy_set" {
                let chosen = json!({"session_id":"s","mode":"tool_boundary","revision":2});
                assert_eq!(*input, chosen);
            }
            if action == "review.start" {
                assert!(body["arguments"].get("root").is_none());
            }
            if action == "control.apply" {
                assert_eq!(body["operation"], "op");
                assert_eq!(body["arguments"]["input"]["notify"], true);
                assert_eq!(body["arguments"]["name"], "queue.submit");
            }
            if action == "calls.start" {
                assert_eq!(body["operation"], "job");
                assert_eq!(body["arguments"]["provider"], "codex");
            }
            writeln!(stream,"{}",json!({"schema":1,"state":"ok","value":{"call_id":"c","state":"running","status":"accepted"}})).unwrap();
        });
        let out = Command::new(env!("CARGO_BIN_EXE_matrix"))
            .current_dir(&dir)
            .env("MATRIX_CALL_CONTEXT", &path)
            .args(cmd.split_whitespace())
            .output()
            .unwrap();
        assert!(out.status.success(), "{cmd} {out:?}");
        handle.join().unwrap();
        assert!(!String::from_utf8_lossy(&out.stdout).contains(&"b".repeat(64)));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_command_for_people_leads_only_to_the_new_system() {
    let run = |args: &[&str], context: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_matrix-next"));
        command
            .args(args)
            .env_remove("MATRIX_CALL_CONTEXT")
            .env_remove("COWBOY_CALL_CONTEXT");
        if context {
            command.env("MATRIX_CALL_CONTEXT", "/absent");
        }
        let out = command.output().unwrap();
        assert!(!out.status.success(), "{args:?} {out:?}");
        String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned()
    };
    let old = "a session of the old Matrix";
    for args in [
        ["session", "show", "sess-hp1abcd4"],
        ["history", "sess-hp1abcd4", "--endpoint=http://127.0.0.1:9"],
    ] {
        assert!(run(&args, false).contains(old), "{args:?}");
    }
    assert!(!run(&["history", "sess-hp1abcd4x"], false).contains(old));
    assert!(run(&["session", "list"], false).contains("context_unavailable"));
    assert!(run(&["session", "list"], true).contains("inside a session"));
}
