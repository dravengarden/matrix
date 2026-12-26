use super::*;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup, WriteClass},
    store::{
        ledger_place::choice_tests::{Restored, a_choice_always_works, back_up, put_back},
        preferences::faults::KILL_AT,
        session_lineage::purge_list,
    },
};
use std::{os::unix::process::ExitStatusExt as _, path::PathBuf};

const CHILD: &str = "MATRIX_TEST_RETAINED_DIR";
const ACCOUNT: &str = "provider_account_logout:account";

fn logout(revision: i64, machine: &str, state: &str) -> Value {
    json!({
        "operation_id":format!("op{revision}"), "revision":revision,
        "owner_user_id":"owner", "provider_id":"provider", "requested_at_ms":revision * 10,
        "targets":[{
            "machine_id":machine, "generation":42, "login_operation":"login",
            "login_request_id":"private-request", "recipient_fingerprint":"private-fingerprint",
            "state":state, "dispatched":state == "pending", "operation_id":null,
            "credential_cleared":null, "history_retained":true, "detail":"lost reply",
            "updated_at_ms":revision * 10 + 1
        }]
    })
}

fn check_redaction(text: &str) {
    for hidden in [
        "recipient_fingerprint",
        "login_request_id",
        "private-request",
        "private-fingerprint",
    ] {
        assert!(!text.contains(hidden), "{hidden} in logout evidence");
    }
}

fn assert_private_copies(home: &Path, main: &Value, ledger: &Value) {
    let files = std::fs::read_dir(home.join("before-choices")).unwrap();
    let mut count = 0;
    for file in files {
        let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
        check_redaction(&text);
        let copy: Value = serde_json::from_str(&text).unwrap();
        for (side, original) in [("main", main), ("home", ledger)] {
            let rows: Rows = serde_json::from_value(copy[side].clone()).unwrap();
            let row = rows.iter().find(|row| row.0 == ACCOUNT).unwrap();
            let saved: Value = serde_json::from_str(&row.1).unwrap();
            let mut expected = original.clone();
            for target in expected["targets"].as_array_mut().unwrap() {
                let target = target.as_object_mut().unwrap();
                target.remove("recipient_fingerprint");
                target.remove("login_request_id");
            }
            assert_eq!(saved, expected);
        }
        count += 1;
    }
    assert!(count > 0);
}

async fn seed(store: &Store) -> Result<()> {
    for (key, value) in [
        ("agent_tools:example", json!({"enabled":false})),
        ("agent_review_effort:example", json!("medium")),
        ("agent_turn_budget:example", json!(9)),
        (ACCOUNT, logout(1, "m", "pending")),
        ("provider_update_failure:m:p:one", json!(10)),
        ("provider_update_failure:m:p:two", json!(11)),
        (DORMANT, json!({"first":12,"second":13})),
        (SINCE, json!(14)),
    ] {
        store.put_setting(key, &value).await?;
    }
    store
        .execute_for_test("UPDATE settings SET revision=7 WHERE key='agent_review_effort:example'")
        .await?;
    Ok(())
}

struct Pair {
    store: Store,
    home: PathBuf,
    floor: PathBuf,
    ledger: Ledger,
}

impl Pair {
    async fn open(dir: &Path) -> Self {
        let url = format!("sqlite://{}/main.sqlite?mode=rwc", dir.display());
        let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
        store.migrate().await.unwrap();
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let evidence = RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        let ledger =
            Ledger::start(HomeWriter::open(&home, 10, 1 << 20, Startup::Live, evidence).unwrap());
        let floor = dir.join("floor");
        std::fs::write(
            &floor,
            json!({"schema":1,"readerSchema":Tables::FORMAT}).to_string(),
        )
        .unwrap();
        Self {
            store,
            home,
            floor,
            ledger,
        }
    }
    async fn there(&self) -> Result<()> {
        move_home(&self.store, &self.home, &self.ledger, &self.floor).await
    }
    async fn locate(&self) -> Result<DomainPlace> {
        locate(&self.store, &self.home, &self.ledger).await
    }
    async fn verify(&self) {
        let settings = read(&self.store).await.unwrap();
        assert_eq!(
            settings.defaults("example"),
            [
                (json!({"enabled":false}), 1),
                (json!("medium"), 7),
                (json!(9), 1)
            ]
        );
        assert_eq!(settings.failed_at("m", "p", "one"), Some(10));
        assert_eq!(settings.failed_at("m", "p", "two"), Some(11));
        assert_eq!(settings.failed_at("n", "p", "one"), None);
        assert_eq!(settings.cutoff().unwrap(), 14);
        let record = settings.logout("account").unwrap();
        assert_eq!(record["targets"][0]["state"], "unconfirmed");
        assert_eq!(record["targets"][0]["detail"], "lost reply");
        assert_eq!(record["operation_id"], "op1");
        assert_eq!(settings.dormancy().unwrap()["second"], 13);
    }
}

#[tokio::test]
async fn one_revision_fences_both_sides_of_renames_and_purge_removes_one_clock() {
    let dir = tempfile::tempdir().unwrap();
    let p = Pair::open(dir.path()).await;
    assert!(p.there().await.is_err());
    p.store.moved.write_retained();
    assert!(p.there().await.is_err());
    seed(&p.store).await.unwrap();
    p.there().await.unwrap();
    p.verify().await;
    p.store
        .put_setting("session_review_effort:first", &json!("low"))
        .await
        .unwrap();
    for statement in [
        "INSERT INTO settings(key,value) VALUES('agent_tools:other','{}')",
        "UPDATE settings SET key='agent_tools:other' WHERE key='session_review_effort:first'",
        "UPDATE settings SET key='other' WHERE key='agent_tools:example'",
        "DELETE FROM settings WHERE key='agent_turn_budget:example'",
        "UPDATE settings SET value='20' WHERE key='transcript_anchors.calls_since_admission'",
    ] {
        assert!(
            p.store.execute_for_test(statement).await.is_err(),
            "{statement}"
        );
    }
    p.ledger
        .core::<Tables, _>(WriteClass::Control, |tx| {
            purge_list::forget(tx, "first")?;
            purge_list::forget(tx, "first")
        })
        .await
        .unwrap();
    assert!(
        !read(&p.store)
            .await
            .unwrap()
            .dormancy()
            .unwrap()
            .contains_key("first")
    );
    return_main(&p.store).await.unwrap();
    let pending = logout(1, "m", "pending");
    assert_private_copies(&p.home, &pending, &pending);
    p.verify().await;
    let rows = Tables::read_main(&p.store).await.unwrap();
    let logout = &rows.iter().find(|r| r.0 == ACCOUNT).unwrap().1;
    assert_eq!(
        serde_json::from_str::<Value>(logout).unwrap()["targets"][0]["state"],
        "unconfirmed"
    );
    assert!(
        !read(&p.store)
            .await
            .unwrap()
            .dormancy()
            .unwrap()
            .contains_key("first")
    );
    p.store
        .put_setting("agent_tools:other", &json!({}))
        .await
        .unwrap();
}

#[tokio::test]
async fn both_restore_choices_preserve_evidence_and_hold_uncertain_logout() {
    a_choice_always_works::<Tables>(&Restored {
        main: |store| Box::pin(seed(store)),
        later: |tx| {
            tx.execute(
                "UPDATE core_retained_settings SET value=? WHERE key=?",
                params![logout(1, "m", "signed_out").to_string(), ACCOUNT],
            )?;
            Ok(())
        },
        also_reads: &[],
        with: || (),
    })
    .await;
}

#[tokio::test]
async fn a_choice_keeps_only_safe_logout_evidence_in_every_file() {
    for side in [Keep::Main, Keep::Home] {
        let dir = tempfile::tempdir().unwrap();
        let p = Pair::open(dir.path()).await;
        seed(&p.store).await.unwrap();
        let backup = dir.path().join("before.sqlite");
        back_up(&p.store, &backup).await;
        p.store.moved.write_retained();
        p.there().await.unwrap();
        drop(p);
        put_back(&backup, &dir.path().join("main.sqlite"));
        let p = Pair::open(dir.path()).await;
        assert!(p.locate().await.is_err());
        let shown = doubt(&p.store).await.unwrap().unwrap();
        settle(&p.store, side, shown["accept"].as_str().unwrap())
            .await
            .unwrap();
        let pending = logout(1, "m", "pending");
        assert_private_copies(&p.home, &pending, &pending);
        let record = read(&p.store).await.unwrap();
        let target = &record.logout("account").unwrap()["targets"][0];
        assert_eq!(target["recipient_fingerprint"], "private-fingerprint");
        assert_eq!(target["login_request_id"], "private-request");
    }
}

fn assert_held(record: &Value) {
    for target in record["targets"].as_array().unwrap() {
        assert_eq!(target["state"], "unconfirmed");
        assert_eq!(target["dispatched"], true);
        assert!(
            target["operation_id"]
                .as_str()
                .is_some_and(|op| !op.is_empty())
        );
    }
}

#[tokio::test]
async fn conflicting_operations_show_both_records_and_hold_every_target() {
    let canonical = crate::account_controls::logout_operation_id("account", 1);
    let mut main = logout(1, "shared", "signed_out");
    main["operation_id"] = json!("other-block");
    main["targets"][0]["operation_id"] = json!("earlier-operation");
    main["targets"]
        .as_array_mut()
        .unwrap()
        .push(logout(1, "only-main", "failed")["targets"][0].clone());
    let mut home = logout(1, "shared", "cancelled");
    home["operation_id"] = json!(canonical);
    home["targets"]
        .as_array_mut()
        .unwrap()
        .push(logout(1, "only-home", "signed_out")["targets"][0].clone());
    for side in [Keep::Main, Keep::Home] {
        let dir = tempfile::tempdir().unwrap();
        let p = Pair::open(dir.path()).await;
        seed(&p.store).await.unwrap();
        p.store.put_setting(ACCOUNT, &main).await.unwrap();
        let backup = dir.path().join("before.sqlite");
        back_up(&p.store, &backup).await;
        p.store.put_setting(ACCOUNT, &home).await.unwrap();
        p.store.moved.write_retained();
        p.there().await.unwrap();
        drop(p);
        put_back(&backup, &dir.path().join("main.sqlite"));
        let p = Pair::open(dir.path()).await;
        assert!(p.locate().await.is_err());
        let shown = doubt(&p.store).await.unwrap().unwrap();
        check_redaction(&shown.to_string());
        for (name, original) in [("main", &main), ("home", &home)] {
            let choice = &shown[name];
            assert!(choice.get("refused").is_none());
            let before = &choice["rows"]["logouts"][0];
            assert_eq!(before["account"], "account");
            assert_eq!(before["operation_id"], original["operation_id"]);
            assert_eq!(before["revision"], 1);
            assert_eq!(before["targets"][0]["machine_id"], "shared");
            assert_eq!(
                before["targets"][0]["state"],
                original["targets"][0]["state"]
            );
            let changes = choice["loses"]["changes"].as_array().unwrap();
            assert_eq!(changes.len(), 2);
            let change = changes.iter().find(|v| v["side"] == name).unwrap();
            assert_eq!(change["key"], ACCOUNT);
            assert_eq!(&change["old"], before);
            assert_eq!(change["new"]["operation_id"], canonical);
            assert_held(&change["new"]);
        }
        settle(&p.store, side, shown["accept"].as_str().unwrap())
            .await
            .unwrap();
        assert_private_copies(&p.home, &main, &home);
        let settings = read(&p.store).await.unwrap();
        let record = settings.logout("account").unwrap();
        assert_eq!(record["operation_id"], canonical);
        assert_held(record);
        let targets = record["targets"].as_array().unwrap();
        assert_eq!(targets.len(), 3);
        assert_eq!(targets[0]["machine_id"], "shared");
        assert_eq!(targets[0]["operation_id"], canonical);
        assert!(
            targets[0]["detail"]
                .as_str()
                .unwrap()
                .contains("earlier-operation")
        );
        assert_eq!(targets[1]["machine_id"], "only-home");
        assert_eq!(targets[1]["operation_id"], canonical);
        assert_eq!(targets[2]["machine_id"], "only-main");
        assert_eq!(targets[2]["operation_id"], "other-block");
    }
}

#[test]
fn unknown_logout_outcomes_are_held_even_when_only_one_side_has_them() {
    let unknown = logout(1, "m", "unexpected");
    let known = logout(1, "m", "signed_out");
    let mut outcomes = vec![
        joined(&unknown, &known).unwrap(),
        joined(&known, &unknown).unwrap(),
    ];
    let rows = vec![(ACCOUNT.to_owned(), unknown.to_string(), 1, 1)];
    let only = Tables::join(rows, None, &()).unwrap();
    outcomes.push(serde_json::from_str(&only[0].1).unwrap());
    for record in &outcomes {
        assert_held(record);
        let text = record["targets"][0]["detail"].as_str().unwrap();
        assert!(text.contains("unexpected") && text.contains("lost reply"));
    }
    let invalid = vec![(ACCOUNT.to_owned(), "false".to_owned(), 1, 1)];
    assert_eq!(Tables::facts(&invalid)["logouts"][0]["invalid"], true);
    let error = Tables::join(invalid, None, &()).unwrap_err();
    assert!(error.to_string().contains(ACCOUNT));
}

fn joined(a: &Value, b: &Value) -> Result<Value> {
    // Give the older control the higher settings revision.
    let row = |record: &Value| {
        (
            ACCOUNT.to_owned(),
            record.to_string(),
            10 - record["revision"].as_i64().unwrap(),
            1,
        )
    };
    let rows = Tables::join(vec![row(a)], Some(&vec![row(b)]), &())?;
    Ok(serde_json::from_str(&rows[0].1)?)
}

#[test]
fn newest_block_keeps_uncertain_machine_generations_from_either_side() {
    let pending = logout(1, "m1", "pending");
    let done = logout(2, "m1", "signed_out");
    for (a, b) in [(&pending, &done), (&done, &pending)] {
        let record = joined(a, b).unwrap();
        let mut expected = done.clone();
        expected["targets"] = pending["targets"].clone();
        expected["targets"][0]["operation_id"] = json!("op1");
        expected["targets"][0]["state"] = json!("unconfirmed");
        assert_eq!(record, expected);
    }
    let older = logout(1, "m1", "unconfirmed");
    let newer = logout(2, "m2", "unconfirmed");
    for (a, b) in [(&older, &newer), (&newer, &older)] {
        let record = joined(a, b).unwrap();
        let mut expected = newer.clone();
        expected["targets"] = json!([newer["targets"][0], older["targets"][0]]);
        for (i, op) in ["op2", "op1"].into_iter().enumerate() {
            expected["targets"][i]["operation_id"] = json!(op);
            expected["targets"][i]["dispatched"] = json!(true);
        }
        assert_eq!(record, expected);
    }
    let mut carried = older.clone();
    carried["targets"][0]["generation"] = json!(41);
    carried["targets"][0]["operation_id"] = json!("op0");
    let record = joined(&done, &carried).unwrap();
    assert_eq!(record["targets"][0]["state"], "signed_out");
    assert_eq!(record["targets"][1]["operation_id"], "op0");
    carried["operation_id"] = json!("conflict");
    // Neither operation matches the derived ID. Both choices must work:
    // the selected operation stays current and neither generation is released.
    for (chosen, other) in [(&older, &carried), (&carried, &older)] {
        let result = joined(chosen, other).unwrap();
        assert_eq!(result["operation_id"], chosen["operation_id"]);
        assert_eq!(result["targets"].as_array().unwrap().len(), 2);
        assert_held(&result);
    }
}

#[test]
fn keep_all_failure_holds_and_the_earliest_valid_boundary() {
    let row = |key: &str, n: i64| (key.to_owned(), n.to_string(), 1, 2);
    let one = "provider_update_failure:m:p:one";
    let two = "provider_update_failure:m:p:two";
    let three = "provider_update_failure:m:p:three";
    let a = vec![row(one, 31), row(two, 11), row(SINCE, 91)];
    for cutoff in [0, 14, -1] {
        let b = vec![row(three, 3), row(two, 17), row(SINCE, cutoff)];
        for (left, right) in [(&a, &b), (&b, &a)] {
            let rows = Tables::join(left.clone(), Some(right), &()).unwrap();
            assert_eq!(
                rows,
                vec![
                    row(one, 31),
                    row(three, 3),
                    row(two, 17),
                    row(SINCE, if cutoff < 0 { 91 } else { cutoff })
                ]
            );
        }
    }
}

#[test]
fn settings_check_matches_the_global_inventory() {
    let db = Connection::open_in_memory().unwrap();
    let schema = Tables::STEPS[0];
    db.execute_batch(schema).unwrap();
    let check = schema
        .split_once("CHECK(")
        .unwrap()
        .1
        .split_once("),")
        .unwrap()
        .0;
    let names: Vec<_> = check
        .split('\'')
        .skip(1)
        .step_by(2)
        .map(|s| s.trim_end_matches('*'))
        .collect();
    assert_eq!(names, crate::session_import::GLOBAL_RETAINED_SETTINGS);
    let put = |key: &str| {
        db.execute(
            "INSERT INTO core_retained_settings VALUES(?,'null',1,1)",
            [key],
        )
    };
    for name in names {
        let key = if name.ends_with(':') {
            format!("{name}x")
        } else {
            name.to_owned()
        };
        put(&key).unwrap();
    }
    assert!(put("session_review_effort:x").is_err());
}

#[tokio::test]
#[ignore = "killed by the crash tests"]
async fn child() {
    let Some(dir) = std::env::var_os(CHILD) else {
        return;
    };
    let p = Pair::open(Path::new(&dir)).await;
    p.store.moved.write_retained();
    if std::env::var("MATRIX_TEST_RETAINED_MODE").unwrap() == "back" {
        p.locate().await.unwrap();
        return_main(&p.store).await.unwrap();
    } else {
        p.there().await.unwrap();
    }
}
fn kill(dir: &Path, mode: &str, point: &str) {
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&format!("{module}::child"), "--exact", "--ignored"])
        .env(CHILD, dir)
        .env("MATRIX_TEST_RETAINED_MODE", mode)
        .env(KILL_AT, point)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(9), "{mode} at {point}: {status}");
}

#[tokio::test]
async fn crashes_leave_one_writer_and_never_restart_logout() {
    for returning in [false, true] {
        let points = if returning {
            vec!["before the main commit", "after the main commit"]
        } else {
            vec![
                "before the mark",
                "between the first marks",
                "after the mark",
            ]
        };
        for (point, committed) in points.into_iter().map(|v| (v, false)).chain([
            ("before the ledger commit", false),
            ("after the ledger commit", true),
            ("before the end is noted", true),
            ("between the last marks", true),
            ("after the end is noted", true),
        ]) {
            let dir = tempfile::tempdir().unwrap();
            let p = Pair::open(dir.path()).await;

            seed(&p.store).await.unwrap();
            if returning {
                p.store.moved.write_retained();
                p.there().await.unwrap();
            }
            drop(p);
            kill(dir.path(), if returning { "back" } else { "move" }, point);
            let p = Pair::open(dir.path()).await;
            let place = p.locate().await.unwrap();
            let main = committed == returning;
            assert_eq!(
                place,
                if main {
                    DomainPlace::Main
                } else {
                    DomainPlace::Home
                },
                "{point}"
            );
            p.verify().await;
            p.store.moved.write_retained();
            if main {
                p.there().await.unwrap();
            }
            return_main(&p.store).await.unwrap();
            p.verify().await;
        }
    }
}
