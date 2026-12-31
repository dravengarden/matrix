use rusqlite::Connection;
use serde_json::Value;
use std::{fs, os::unix::fs::PermissionsExt, process::Command};
fn run(root: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_cutover"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}
#[test]
fn checked_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    Connection::open(path.join("seed"))
        .unwrap()
        .execute_batch(include_str!("old.sql"))
        .unwrap();
    fs::copy(path.join("seed"), path.join("main")).unwrap();
    fs::copy(path.join("seed"), path.join("actors")).unwrap();
    let before = fs::read(path.join("main")).unwrap();
    let args = [
        "export", "main", "actors", "owner", "key", "node", "scope", "8", "review",
    ];
    let out = run(path, &args);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(before, fs::read(path.join("main")).unwrap());
    assert_eq!(before, fs::read(path.join("actors")).unwrap());
    let file = path.join("review");
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    let text = fs::read_to_string(&file).unwrap();
    for wanted in [
        "queued text",
        "draft text",
        "possibly sent",
        "limit reached",
        "login-id",
        "hold reason",
        "owed-stop",
        "waiting",
        "turn-one",
    ] {
        assert!(text.contains(wanted), "{wanted}");
    }
    assert!(!text.contains("excluded"));
    let doc: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(doc["sessions"][0]["queue"][0]["text"], "queued text");
    let stdout = String::from_utf8(out.stdout).unwrap();
    let digest = stdout.split_whitespace().next().unwrap();
    assert!(!stdout.contains("queued text"));
    let check = ["check", "review", digest];
    assert!(run(path, &check).status.success());
    assert!(!run(path, &args).status.success());
    fs::write(&file, text.replace("possibly sent", "not sent")).unwrap();
    assert!(!run(path, &check).status.success());
}

use account_authority::{Authority, Clock, Lift, Now, Owner, Policy, State, Step, Store};
use ledger::Journal;
struct Time;
impl Clock for Time {
    fn now(&self) -> Now {
        Now {
            boot: Some("test".into()),
            up_ms: 10,
            day_ms: 100,
        }
    }
}
// Synthetic limits adapted from the join fixture at 08983a66b5.
fn policy() -> Policy {
    Policy {
        start_gap_ms: 1,
        first_start_ms: 1,
        recovered_ms: 1000,
        brake_crashes: 3,
        brake_window_ms: 10000,
        brake_lets_person: false,
        limits: account_authority::Limits {
            sessions_at_once: 8,
            turns_at_once: 2,
            starts_per_hour: 16,
            sessions_kept: 16,
        },
        alone: account_authority::Alone {
            account: account_authority::Points {
                full: 8,
                back_ms: 100,
            },
            session: account_authority::Points {
                full: 4,
                back_ms: 100,
            },
            recovery_gap_ms: 1,
            unasked_gap_ms: 1,
            unasked_in_row: 2,
            restarts: 1,
        },
        aside: account_authority::Aside {
            gap_ms: 1,
            after_failure_ms: 1,
            per_hour: 1,
        },
        admission_needed: true,
        confirm_needed: false,
        places: std::iter::once(account_authority::Place {
            machine: "node".into(),
            exit: "exit".into(),
            network: "network".into(),
        })
        .collect(),
        signals: Default::default(),
        unlisted_signal_holds: true,
        longest_hold_ms: 10000,
        own_login_allowed: false,
        lease_ms: 1000,
        write_ms: 40,
        cut_ms: 5,
    }
}
fn snapshot(dir: &std::path::Path) -> State {
    let db = Journal::open(&dir.join("journal"), &dir.join("witness")).unwrap();
    State::read(&db.take("scope").unwrap().state.unwrap()).unwrap()
}
#[test]
fn hold_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    Connection::open(path.join("seed"))
        .unwrap()
        .execute_batch(include_str!("old.sql"))
        .unwrap();
    for copy in ["main", "actors"] {
        fs::copy(path.join("seed"), path.join(copy)).unwrap();
    }
    let out = run(
        path,
        &[
            "export", "main", "actors", "owner", "key", "node", "scope", "8", "review",
        ],
    );
    let hash = String::from_utf8(out.stdout)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned();
    let args = [
        "import", "review", &hash, "scope", "8", "journal", "witness", "policy",
    ];
    let doc: Value = serde_json::from_slice(&fs::read(path.join("review")).unwrap()).unwrap();
    fs::write(path.join("policy"), serde_json::to_vec(&policy()).unwrap()).unwrap();
    {
        let journal = Journal::create(&path.join("journal"), &path.join("witness")).unwrap();
        let auth = Authority::new(journal, Time);
        auth.open("scope", policy(), &[], None).unwrap();
        auth.hold("scope", "existing stronger hold").unwrap();
        auth.handover(
            "scope",
            8,
            Step::Disabled {
                proof: format!("cutover:{hash}"),
            },
        )
        .unwrap();
        auth.handover(
            "scope",
            8,
            Step::TurnsEnded {
                proof: "checked".into(),
            },
        )
        .unwrap();
        auth.handover(
            "scope",
            8,
            Step::Uncertain {
                items: serde_json::from_value(doc["uncertain"].clone()).unwrap(),
            },
        )
        .unwrap();
        assert!(!run(path, &args).status.success());
    }
    let before = snapshot(path);
    for (i, value) in [(3, "another"), (4, "7"), (2, "changed")] {
        let mut wrong = args;
        wrong[i] = value;
        assert!(!run(path, &wrong).status.success());
        assert_eq!(snapshot(path), before);
    }
    // A valid later export with the same uncertainty IDs is still a different review.
    Connection::open(path.join("main"))
        .unwrap()
        .execute_batch("UPDATE provider_account_controls SET reason='later restriction'")
        .unwrap();
    let other = run(
        path,
        &[
            "export", "main", "actors", "owner", "key", "node", "scope", "8", "later",
        ],
    );
    assert!(other.status.success());
    let stdout = String::from_utf8(other.stdout).unwrap();
    let mut wrong = args;
    wrong[1] = "later";
    wrong[2] = stdout.split_whitespace().next().unwrap();
    assert_ne!(wrong[2], hash);
    assert!(!run(path, &wrong).status.success());
    assert_eq!(snapshot(path), before);
    // The policy of another Machine takes nothing over.
    let mut elsewhere = policy();
    elsewhere.places = std::iter::once(account_authority::Place {
        machine: "elsewhere".into(),
        exit: "exit".into(),
        network: "network".into(),
    })
    .collect();
    fs::write(path.join("other"), serde_json::to_vec(&elsewhere).unwrap()).unwrap();
    let mut wrong = args;
    wrong[7] = "other";
    assert!(!run(path, &wrong).status.success());
    assert_eq!(snapshot(path), before);
    let result = run(path, &args);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let after = snapshot(path);
    assert_eq!(after.owner, Owner::Moving);
    assert!(after.holds.starts_with(&before.holds));
    for reason in [
        "cutover: limit reached",
        "cutover: hold reason",
        "cutover: whole journal held",
        "cutover: check stop orders and fences",
        "cutover: person review required",
    ] {
        assert!(
            after
                .holds
                .iter()
                .any(|h| h.reason == reason && h.lift == Lift::Person && h.group.is_none())
        );
    }
    let imported = after.imported.clone().unwrap();
    assert_eq!(
        (imported.evidence.as_str(), imported.number),
        (hash.as_str(), 8)
    );
    assert_eq!(
        [
            &imported.provider,
            &imported.account,
            &imported.machine,
            &imported.request,
            &imported.version,
            &imported.package
        ],
        ["fixture", "key", "node", "login-id", "1.0.0", "sha256:old"]
    );
    assert_eq!(imported.generation, 2);
    // The digest that the service computes from the receipt of the Machine.
    use sha2::{Digest, Sha256};
    let who = br#"{"authority":"excluded","subject":"excluded","tenant":null}"#;
    assert_eq!(imported.identity, format!("{:x}", Sha256::digest(who)));
    let mut diff = after.clone();
    diff.imported = None;
    assert_eq!(
        diff.import_gate.take(),
        Some(account_authority::ImportGate::Prepared)
    );
    diff.holds = before.holds.clone();
    diff.next_hold = before.next_hold;
    assert_eq!(diff, before);
    assert!(run(path, &args).status.success());
    assert_eq!(snapshot(path), after);
}

#[test]
fn open_turns_and_unknown_sources() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let db = Connection::open(path.join("seed")).unwrap();
    db.execute_batch(include_str!("old.sql")).unwrap();
    db.execute_batch(r#"UPDATE sessions SET status='busy' WHERE id='s';
 INSERT INTO events VALUES('s',3,'{"kind":"update","update":{"sessionUpdate":"user_message_chunk","content":{"text":"unfinished"}}}');"#).unwrap();
    drop(db);
    for copy in ["main", "actors"] {
        fs::copy(path.join("seed"), path.join(copy)).unwrap();
    }
    let args = [
        "export", "main", "actors", "owner", "key", "node", "scope", "8", "review",
    ];
    assert!(run(path, &args).status.success());
    let text = fs::read_to_string(path.join("review")).unwrap();
    assert!(text.contains("unfinished"));
    assert!(!text.contains("excluded"));
    fs::remove_file(path.join("review")).unwrap();
    for query in [
        "INSERT INTO settings VALUES('session_ledger:session:s','{}')",
        "INSERT INTO settings VALUES('transcript_ledger:session:s','{}')",
        "INSERT INTO agent_api_operations VALUES('matrix.moved','','holds','moving:1')",
        "UPDATE sessions SET drafts='broken' WHERE id='s'",
        "UPDATE provider_login_operations SET value=json_set(value,'$.native_completion.profile.account_id','other')",
        "DROP TABLE provider_account_controls",
    ] {
        fs::copy(path.join("seed"), path.join("main")).unwrap();
        Connection::open(path.join("main"))
            .unwrap()
            .execute_batch(query)
            .unwrap();
        assert!(!run(path, &args).status.success(), "{query}");
        assert!(!path.join("review").exists());
    }
}

#[test]
fn incomplete_and_private() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    Connection::open(path.join("seed"))
        .unwrap()
        .execute_batch(include_str!("old.sql"))
        .unwrap();
    for copy in ["main", "actors"] {
        fs::copy(path.join("seed"), path.join(copy)).unwrap();
    }
    let args = [
        "export", "main", "actors", "owner", "key", "node", "scope", "8", "review",
    ];
    fs::write(path.join("main-wal"), b"pending").unwrap();
    assert!(!run(path, &args).status.success());
    fs::remove_file(path.join("main-wal")).unwrap();
    assert!(run(path, &args).status.success());
    let original: Value = serde_json::from_slice(&fs::read(path.join("review")).unwrap()).unwrap();
    for key in original.as_object().unwrap().keys() {
        let mut copy = original.clone();
        copy.as_object_mut().unwrap().remove(key);
        let bytes = serde_json::to_vec_pretty(&copy).unwrap();
        fs::write(path.join("review"), &bytes).unwrap();
        use sha2::{Digest, Sha256};
        let hash = format!("{:x}", Sha256::digest(bytes));
        assert!(
            !run(path, &["check", "review", &hash]).status.success(),
            "{key}"
        );
    }
}

#[test]
fn revocation_and_legacy_queue() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let seed = Connection::open(root.join("seed")).unwrap();
    seed.execute_batch(include_str!("old.sql")).unwrap();
    drop(seed);
    for name in ["main", "actors"] {
        fs::copy(root.join("seed"), root.join(name)).unwrap();
    }
    let args = [
        "export", "main", "actors", "owner", "key", "node", "scope", "8", "review",
    ];
    assert!(run(root, &args).status.success());
    let file = root.join("review");
    let bytes = fs::read(&file).unwrap();
    let doc: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(doc["revocations"][0]["operation_id"], "pending-revocation");
    assert_eq!(doc["stops"][0]["agent_no"], 2);
    assert_eq!(doc["stops"][0]["operation_id"], "pending-revocation");
    assert_eq!(doc["stops"][0]["exit_recorded"], 0);
    fs::remove_file(&file).unwrap();
    Connection::open(root.join("main")).unwrap().execute_batch("UPDATE settings SET value=json_extract(value,'$.prompts') WHERE key='session_in_flight_prompts:s'; DELETE FROM provider_account_controls;").unwrap();
    assert!(run(root, &args).status.success());
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("possibly sent") && text.contains("account controls unknown"));
}

/// Without one completed sign-in on that Machine there is nothing to adopt.
#[test]
fn only_the_current_login_is_imported() {
    for (change, good) in [
        ("SELECT 1", true),
        ("UPDATE provider_native_generations SET generation=3", false),
        (
            "UPDATE provider_native_generations SET machine_id='elsewhere'",
            false,
        ),
        ("DELETE FROM provider_native_generations", false),
        ("DELETE FROM provider_login_operations", false),
        (
            "UPDATE provider_login_operations SET value=json_set(value,'$.native_logout',json('{}'))",
            false,
        ),
        (
            "UPDATE provider_login_operations SET value=json_set(value,'$.cancel_requested',json('true'))",
            false,
        ),
        (
            "UPDATE provider_login_operations SET value=json_remove(value,'$.native_completion')",
            false,
        ),
        (
            "UPDATE provider_login_operations SET value=json_remove(value,'$.native_completion.profile.identity')",
            false,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let db = Connection::open(path.join("main")).unwrap();
        db.execute_batch(include_str!("old.sql")).unwrap();
        db.execute_batch(change).unwrap();
        drop(db);
        fs::copy(path.join("main"), path.join("actors")).unwrap();
        let out = run(
            path,
            &[
                "export", "main", "actors", "owner", "key", "node", "scope", "8", "review",
            ],
        );
        assert!(out.status.success(), "{change}");
        let hash = String::from_utf8(out.stdout).unwrap();
        let hash = hash.split_whitespace().next().unwrap();
        let doc: Value = serde_json::from_slice(&fs::read(path.join("review")).unwrap()).unwrap();
        fs::write(path.join("policy"), serde_json::to_vec(&policy()).unwrap()).unwrap();
        {
            let journal = Journal::create(&path.join("journal"), &path.join("witness")).unwrap();
            let auth = Authority::new(journal, Time);
            auth.open("scope", policy(), &[], None).unwrap();
            for step in [
                Step::Disabled {
                    proof: format!("cutover:{hash}"),
                },
                Step::TurnsEnded {
                    proof: "checked".into(),
                },
                Step::Uncertain {
                    items: serde_json::from_value(doc["uncertain"].clone()).unwrap(),
                },
            ] {
                auth.handover("scope", 8, step).unwrap();
            }
        }
        let args = [
            "import", "review", hash, "scope", "8", "journal", "witness", "policy",
        ];
        assert_eq!(run(path, &args).status.success(), good, "{change}");
        assert_eq!(snapshot(path).imported.is_some(), good, "{change}");
    }
}
