use super::*;
use idle_recovery::*;
use mute::ended;
use trash::{again, older};

const FOLDERS: &str = "/v1/folders";

async fn ask(host: &Process, body: Option<&str>, headers: &str) -> Result<(u16, Value)> {
    let (status, body) = host.request(FOLDERS, body, headers).await?;
    Ok((
        status,
        serde_json::from_str(&body).unwrap_or(Value::String(body)),
    ))
}
fn person() -> String {
    format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n")
}
async fn stored(host: &Process, operation: &str, change: Value) -> Result<Value> {
    let body = json!({"operation":operation,"change":change}).to_string();
    let (status, now) = ask(host, Some(&body), &person()).await?;
    ensure!(status == 200, "{operation} {status} {now}");
    Ok(now)
}
async fn refused(host: &Process, operation: &str, change: Value, why: &str) -> Result<()> {
    let body = json!({"operation":operation,"change":change}).to_string();
    let (status, now) = ask(host, Some(&body), &person()).await?;
    ensure!(
        status == 409 && now["reason"].as_str().is_some_and(|r| r.contains(why)),
        "{operation} {status} {now}"
    );
    Ok(())
}
fn names(now: &Value) -> Vec<(&str, Option<&str>)> {
    now["folders"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| Some((f["id"].as_str()?, f["parent"].as_str())))
        .collect()
}

/// Every change is there once, also after a kill and when it is asked again.
#[tokio::test]
#[ignore = "staged Pack"]
async fn folders_are_kept_once() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    ended(&l.host, 0).await?;
    let person = person();
    assert_eq!(ask(&l.host, None, &person).await?.0, 404);
    l.host.child.kill().await?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    cfg["folders"] = json!(true);
    fs::write(&l.cfg, cfg.to_string())?;
    let alive = vec![worker(&l.start, 4)];
    again(&mut l, true, alive.clone()).await?;

    let token = admin(&l.cfg, "issue", "session", "n-a").await?;
    let bearer = format!("Authorization: Bearer {token}\r\n");
    let one = json!({"tag":"create","id":"f1","name":" First "});
    let agent = json!({"operation":"agent","change":one}).to_string();
    assert_eq!(ask(&l.host, Some(&agent), &bearer).await?.0, 403);
    assert_eq!(ask(&l.host, None, &bearer).await?.0, 403);

    let now = stored(&l.host, "one", one.clone()).await?;
    assert_eq!(now["folders"], json!([{"id":"f1","name":"First"}]));
    stored(
        &l.host,
        "two",
        json!({"tag":"create","id":"f2","name":"Second","parent":"f1","project":"code"}),
    )
    .await?;
    stored(
        &l.host,
        "three",
        json!({"tag":"create","id":"f3","name":"Third"}),
    )
    .await?;
    for (operation, change, why) in [
        (
            "one",
            json!({"tag":"rename","id":"f1","name":"Other"}),
            "operation conflict",
        ),
        ("bad", one.clone(), "exists already"),
        (
            "bad",
            json!({"tag":"rename","id":"f1","name":"a\u{202e}b"}),
            "text direction",
        ),
        (
            "bad",
            json!({"tag":"rename","id":"f1","name":"a\nb"}),
            "hidden",
        ),
        (
            "bad",
            json!({"tag":"rename","id":"f1","name":"x".repeat(81)}),
            "80 characters",
        ),
        (
            "bad",
            json!({"tag":"rename","id":"gone","name":"x"}),
            "no longer exists",
        ),
        (
            "bad",
            json!({"tag":"move","id":"f1","parent":"f2"}),
            "inside itself",
        ),
        (
            "bad",
            json!({"tag":"move","id":"f1","parent":"f1"}),
            "inside itself",
        ),
        (
            "bad",
            json!({"tag":"bind","id":"f3","project":"code"}),
            "another folder",
        ),
        (
            "bad",
            json!({"tag":"file","sessions":["n-a","n-none"],"folder":"f1"}),
            "does not exist",
        ),
        (
            "bad",
            json!({"tag":"file","sessions":["n-a"],"folder":"gone"}),
            "no longer exists",
        ),
    ] {
        refused(&l.host, operation, change, why).await?;
    }
    let filed = stored(
        &l.host,
        "file",
        json!({"tag":"file","sessions":["n-a"],"folder":"f2"}),
    )
    .await?;
    assert_eq!(filed["places"], json!([{"session":"n-a","folder":"f2"}]));
    // Only what is named changes its place.
    stored(
        &l.host,
        "four",
        json!({"tag":"create","id":"f4","name":"Fourth"}),
    )
    .await?;
    let now = stored(
        &l.host,
        "sort",
        json!({"tag":"sort","order":["f4","gone","f1"]}),
    )
    .await?;
    assert_eq!(
        names(&now),
        [("f2", Some("f1")), ("f4", None), ("f3", None), ("f1", None)]
    );
    stored(
        &l.host,
        "order",
        json!({"tag":"sort_sessions","order":["n-a","n-b"]}),
    )
    .await?;
    let rows: Vec<String> = (0..3000).map(|n| format!("session:n-{n:040}")).collect();
    let before = stored(&l.host, "rows", json!({"tag":"sort_rows","order":rows})).await?;
    again(&mut l, true, alive.clone()).await?;
    assert_eq!(ask(&l.host, None, &person).await?, (200, before.clone()));

    // What was inside goes one level up behind the others, in its order.
    for (operation, id) in [("five", "f6"), ("six", "f5")] {
        let inside = json!({"tag":"create","id":id,"name":id,"parent":"f2"});
        stored(&l.host, operation, inside).await?;
    }
    let out = stored(&l.host, "out", json!({"tag":"remove","id":"f2"})).await?;
    let up = [
        ("f4", None),
        ("f3", None),
        ("f6", Some("f1")),
        ("f1", None),
        ("f5", Some("f1")),
    ];
    assert_eq!(names(&out), up);
    assert_eq!(out["places"], json!([{"session":"n-a","folder":"f1"}]));
    let top = stored(&l.host, "top", json!({"tag":"remove","id":"f1"})).await?;
    let up = [("f4", None), ("f3", None), ("f6", None), ("f5", None)];
    assert_eq!(names(&top), up);
    assert_eq!(top["places"], json!([{"session":"n-a"}]));
    again(&mut l, true, alive).await?;
    // Late copies of earlier changes bring nothing back.
    assert_eq!(stored(&l.host, "one", one).await?, top);
    assert_eq!(top["revision"], 12);
    assert_eq!(older(l.root())?, "");
    l.host.stop().await
}

/// Exercise the installed predecessor on the stopped host's own output.
/// Pick up new boolean offers automatically. Closed provider gates stay closed.
#[tokio::test]
#[ignore = "staged Pack"]
async fn return_with_all_offers() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    ended(&l.host, 0).await?;
    l.host.child.kill().await?;
    let key = l.root().join("push-key");
    fs::write(&key, [9; 32])?;
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600))?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    for field in include_str!("../../../service-core/src/host/config.rs")
        .split("pub struct Config {")
        .nth(1)
        .unwrap()
        .lines()
        .take_while(|line| *line != "}")
    {
        let Some(field) = field.trim().strip_prefix("pub(super) ") else {
            continue;
        };
        if let Some(name) = field.strip_suffix(": bool,")
            && name != "pi_anthropic"
        {
            cfg[name] = json!(true);
        }
        if let Some(name) = field.strip_suffix(": BTreeSet<String>,")
            && name != "settings_logout"
        {
            cfg[name] = json!(["fixture"]);
        }
    }
    cfg["link"] = json!({});
    cfg["settings_translation"] =
        json!({"socket":"/run/nobody.sock", "destination":"provider.invalid"});
    cfg["agent_calls"] = json!({"mode":"reviews"});
    cfg["memory_home"] = json!("fixture");
    cfg["push"] = json!({"private_key_file":key,"subject":"mailto:test@example.invalid","origins":["https://push.invalid"]});
    fs::write(&l.cfg, cfg.to_string())?;
    let alive = vec![worker(&l.start, 4)];
    again(&mut l, true, alive).await?;
    stored(
        &l.host,
        "folder",
        json!({"tag":"create","id":"f1","name":"First"}),
    )
    .await?;
    for request in [
        json!({"tag":"mute","session":"n-a","operation":"mute","muted":true}),
        json!({"tag":"save_draft","session":"n-a","operation":"draft","text":"keep"}),
        json!({"tag":"rename","session":"n-a","operation":"rename","title":"changed"}),
    ] {
        let answer = api(&l.host, &request).await?;
        assert_eq!(answer, api(&l.host, &request).await?);
    }
    // Unlike an authored Steer, taking a waiting row commits two actors.
    // The session-side reservation never passes through the Pack decoder.
    api(&l.host, &more("active")).await?;
    let prompt = pausing::sent(&mut l.ws, "active").await?;
    pausing::begins(&mut l.ws, "w", 5, &prompt).await?;
    let target = json!({"worker_epoch":"w","turn_id":prompt["command_id"]});
    awaited(async {
        loop {
            let page = api_reading(
                &l.host,
                &json!({"tag":"history","session":"n-a"}),
                "delivery",
            )
            .await?;
            if page["summary"]["steer"]["target"] == target {
                return anyhow::Ok(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("waiting for steer target")?;
    api(&l.host, &more("queued")).await?;
    let steer = json!({"tag":"steer","operation":"take","session":"n-a","prompt":"active",
        "text":"queued","target":target,"consume_source":{"kind":"queued","id":"queued"}});
    assert_eq!(api(&l.host, &steer).await?["tag"], "accepted");
    let closed = json!({"tag":"close","session":"n-a","operation":"withdrawn"});
    assert_eq!(api(&l.host, &closed).await?["tag"], "closed");
    // A nonempty logout list disables account admission in storage::prepare.
    // Exercise that configuration too, once the reservation is durable.
    cfg["settings_logout"] = json!(["fixture"]);
    fs::write(&l.cfg, cfg.to_string())?;
    again(&mut l, true, vec![]).await?;
    l.host.child.kill().await?;
    fs::copy(l.root().join("witness"), l.root().join("generation"))?;
    fs::copy(
        l.root().join("witness.lock"),
        l.root().join("generation.lock"),
    )?;
    // Compare the running service's complete schema, including empty tables,
    // with the offline reader. Keep the negative control on this fixture only.
    {
        use service::join::return_check::schema;
        let db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
        let row: Vec<u8> = db.query_row(
            "SELECT payload FROM deliveries WHERE recipient='session:n-a' AND input_id='command:steer-source/take'",
            [], |r| r.get(0),
        )?;
        let envelope: Value = serde_json::from_slice(&row)?;
        let body: Value =
            serde_json::from_str(envelope["payload"].as_str().context("session command")?)?;
        assert_eq!(
            body,
            json!({"tag":"reserve_steer","by":"person","prompt":"queued"})
        );
        let tables = db
            .prepare("SELECT name FROM sqlite_schema WHERE type='table'")?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<std::collections::BTreeSet<_>>>()?;
        println!("Service tables {tables:?}");
        for name in [
            "service_link_uploads",
            "reader_dataset",
            "service_agent_defaults",
            "selection_reviews",
        ] {
            ensure!(tables.contains(name), "fixture missing {name}");
        }
        db.execute(
            "INSERT INTO service_link_uploads VALUES('fixture','n-a','test',1)",
            [],
        )?;
        let known = schema(&db)?;
        assert_eq!(tables, known);
        db.execute_batch(
            "BEGIN; CREATE TABLE future_offer(v); INSERT INTO future_offer VALUES(1);",
        )?;
        let err = schema(&db).unwrap_err();
        ensure!(err.to_string().contains("future_offer"), "{err}");
        db.execute_batch("ROLLBACK")?;
    }
    fs::copy(&l.cfg, l.root().join("config"))?;
    let result = std::process::Command::new(BIN)
        .arg("--check-return")
        .arg(l.root())
        .output()?;
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn folder_defaults_are_atomic() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    ended(&l.host, 0).await?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    let create = json!({"tag":"create","id":"f1","name":"First","defaults":[{"field":"project"},{"field":"machine","value":"one"}]});
    for enabled in [false, true] {
        l.host.child.kill().await?;
        cfg["folders"] = json!(true);
        cfg["folder_defaults"] = json!(enabled);
        fs::write(&l.cfg, cfg.to_string())?;
        let alive = vec![worker(&l.start, 4)];
        again(&mut l, true, alive).await?;
        if !enabled {
            refused(&l.host, "create", create.clone(), "unavailable").await?;
        }
    }
    let saved = stored(&l.host, "create", create.clone()).await?;
    assert_eq!(saved["folders"][0]["defaults"], create["defaults"]);
    refused(&l.host,"bad",json!({"tag":"defaults","id":"f1","values":[{"field":"machine","value":"local"}],"inherit":["project"]}),"invalid").await?;
    let edit = json!({"tag":"defaults","id":"f1","values":[{"field":"provider","value":"sample"}],"inherit":["machine"]});
    let now = stored(&l.host, "edit", edit).await?;
    assert_eq!(
        now["folders"][0]["defaults"],
        json!([{"field":"project"},{"field":"provider","value":"sample"}])
    );
    assert_eq!(stored(&l.host, "create", create).await?, now);
    stored(&l.host, "remove", json!({"tag":"remove","id":"f1"})).await?;
    let fresh = stored(
        &l.host,
        "new",
        json!({"tag":"create","id":"f1","name":"Again"}),
    )
    .await?;
    assert_eq!(fresh["folders"], json!([{"id":"f1","name":"Again"}]));
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn detached_is_a_sidebar_preference() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    ended(&l.host, 0).await?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    let change = json!({"tag":"sidebar_detach","session":"n-a","detached":true});
    for enabled in [false, true] {
        l.host.child.kill().await?;
        cfg["folders"] = json!(true);
        cfg["sidebar_detach"] = json!(enabled);
        fs::write(&l.cfg, cfg.to_string())?;
        let alive = vec![worker(&l.start, 4)];
        again(&mut l, true, alive).await?;
        if !enabled {
            refused(&l.host, "detach", change.clone(), "unavailable").await?;
        }
    }
    let saved = stored(&l.host, "detach", change.clone()).await?;
    assert_eq!(saved["detached"], json!(["n-a"]));
    refused(
        &l.host,
        "missing",
        json!({"tag":"sidebar_detach","session":"n-none","detached":true}),
        "exist",
    )
    .await?;
    let restored = stored(
        &l.host,
        "attach",
        json!({"tag":"sidebar_detach","session":"n-a","detached":false}),
    )
    .await?;
    assert_eq!(stored(&l.host, "detach", change).await?, restored);
    assert_eq!(restored["detached"], json!([]));
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn folder_trash_restores_the_remaining_batch_only() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    ended(&l.host, 0).await?;
    l.host.child.kill().await?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    cfg["folders"] = json!(true);
    cfg["trash"] = json!(true);
    fs::write(&l.cfg, cfg.to_string())?;
    let inventory = vec![worker(&l.start, 4)];
    again(&mut l, true, inventory).await?;
    stored(
        &l.host,
        "one",
        json!({"tag":"create","id":"f1","name":"Outside"}),
    )
    .await?;
    stored(
        &l.host,
        "two",
        json!({"tag":"create","id":"f2","parent":"f1","name":"Inside"}),
    )
    .await?;
    stored(
        &l.host,
        "three",
        json!({"tag":"create","id":"f3","parent":"f2","name":"Child"}),
    )
    .await?;
    stored(
        &l.host,
        "file",
        json!({"tag":"file","sessions":["n-a"],"folder":"f3"}),
    )
    .await?;
    let away = json!({"tag":"folder_trash","id":"f2","revision":4});
    refused(&l.host, "off", away.clone(), "unavailable").await?;
    l.host.child.kill().await?;
    cfg["folder_trash"] = json!(true);
    fs::write(&l.cfg, cfg.to_string())?;
    let inventory = vec![worker(&l.start, 4)];
    again(&mut l, true, inventory).await?;
    let row = stored(&l.host, "move", away.clone()).await?;
    assert_eq!(row["revision"], 5);
    assert_eq!(
        row["folders"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["trashed_ms"].is_number())
            .count(),
        2
    );
    assert!(history(&l.host, "n-a").await?["summary"]["trashed_ms"].is_number());
    assert_eq!(stored(&l.host, "move", away.clone()).await?, row);
    refused(&l.host, "stale", away.clone(), "changed").await?;
    refused(
        &l.host,
        "new",
        json!({"tag":"create","id":"other","name":"Other","parent":"f2"}),
        "folder",
    )
    .await?;
    api(&l.host, &trash::change("restore_shown", "single")).await?;
    let live = ask(&l.host, None, &person()).await?.1;
    assert_eq!(live["places"][0]["folder"], "f1");
    let undo = json!({"tag":"folder_restore","id":"f2","revision":live["revision"]});
    let restored = stored(&l.host, "restore", undo).await?;
    assert!(
        restored["folders"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["trashed_ms"].is_null())
    );
    assert_eq!(restored["places"][0]["folder"], "f1");
    assert_eq!(stored(&l.host, "move", away).await?, restored);
    assert!(history(&l.host, "n-a").await?["summary"]["trashed_ms"].is_null());
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn folder_trash_only_undo_and_whole_restore_survive_restart() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    ended(&l.host, 0).await?;
    l.host.child.kill().await?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    cfg["folders"] = json!(true);
    cfg["folder_trash"] = json!(true);
    fs::write(&l.cfg, cfg.to_string())?;
    let inventory = vec![worker(&l.start, 4)];
    again(&mut l, true, inventory.clone()).await?;
    stored(
        &l.host,
        "one",
        json!({"tag":"create","id":"a","name":"One","project":"demo"}),
    )
    .await?;
    stored(
        &l.host,
        "two",
        json!({"tag":"create","id":"b","name":"Two","parent":"a"}),
    )
    .await?;
    stored(
        &l.host,
        "three",
        json!({"tag":"file","sessions":["n-a"],"folder":"a"}),
    )
    .await?;
    let away = stored(
        &l.host,
        "lift",
        json!({"tag":"folder_trash","id":"a","only":true,"revision":3}),
    )
    .await?;
    assert!(away["places"][0]["folder"].is_null());
    assert!(away["folders"][1]["parent"].is_null());
    assert!(history(&l.host, "n-a").await?["summary"]["trashed_ms"].is_null());
    again(&mut l, true, inventory).await?;
    refused(
        &l.host,
        "wrong",
        json!({"tag":"folder_restore","id":"a","revision":4,"receipt":"other"}),
        "changed",
    )
    .await?;
    let now = stored(
        &l.host,
        "undo",
        json!({"tag":"folder_restore","id":"a","revision":4,"receipt":"lift"}),
    )
    .await?;
    assert_eq!(now["places"][0]["folder"], "a");
    assert_eq!(now["folders"][1]["parent"], "a");
    assert_eq!(now["folders"][0]["project"], "demo");
    stored(
        &l.host,
        "whole",
        json!({"tag":"folder_trash","id":"a","revision":5}),
    )
    .await?;
    assert!(history(&l.host, "n-a").await?["summary"]["trashed_ms"].is_number());
    stored(
        &l.host,
        "new",
        json!({"tag":"create","id":"c","name":"Other","project":"demo"}),
    )
    .await?;
    let back = stored(
        &l.host,
        "back",
        json!({"tag":"folder_restore","id":"a","revision":7}),
    )
    .await?;
    assert!(back["folders"][0]["project"].is_null());
    assert_eq!(back["places"][0]["folder"], "a");
    assert!(history(&l.host, "n-a").await?["summary"]["trashed_ms"].is_null());
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn folder_trash_refuses_a_running_member_atomically() -> Result<()> {
    let l = configured_lab(600_000, false, true, true).await?;
    api(&l.host, &more("second")).await?;
    stored(
        &l.host,
        "one",
        json!({"tag":"create","id":"a","name":"One"}),
    )
    .await?;
    let before = stored(
        &l.host,
        "two",
        json!({"tag":"file","sessions":["n-a"],"folder":"a"}),
    )
    .await?;
    refused(
        &l.host,
        "busy",
        json!({"tag":"folder_trash","id":"a","revision":2}),
        "running",
    )
    .await?;
    assert_eq!(ask(&l.host, None, &person()).await?.1, before);
    assert!(history(&l.host, "n-a").await?["summary"]["trashed_ms"].is_null());
    l.host.stop().await
}
