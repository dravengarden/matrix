//! A session that its person wants watched tells once of a used-up limit.
use super::*;
use idle_recovery::*;
use std::os::unix::fs::PermissionsExt;
use trash::again;

const PATH: &str = "/v1/supervisor";

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn person() -> String {
    format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n")
}

async fn ask(l: &Lab, body: Value) -> Result<(u16, Value)> {
    let (code, text) = l
        .host
        .request(PATH, Some(&body.to_string()), &person())
        .await?;
    Ok((code, serde_json::from_str(&text).unwrap_or(Value::Null)))
}

async fn look(l: &Lab) -> Result<Value> {
    let (code, view) = ask(l, json!({"session":"n-a"})).await?;
    ensure!(code == 200, "{code} {view}");
    Ok(view)
}

/// A reading of the account: this much of the week is used.
fn week(db: &rusqlite::Connection, used: u64, read: u64, reset: u64) -> Result<String> {
    let scope: String = db.query_row("SELECT scope FROM snapshots", [], |r| r.get(0))?;
    // Codex names the end in seconds.
    let reading = json!({"read_ms":read,"week":{"used":used,"reset":reset / 1000}});
    db.execute(
        "INSERT INTO settings_quota(scope,generation,at,reading) VALUES(?1,0,?2,?3)
         ON CONFLICT(scope) DO UPDATE SET at=excluded.at,reading=excluded.reading",
        (&scope, read, reading.to_string()),
    )?;
    Ok(scope)
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_used_up_limit_is_told_once_while_work_waits() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    mute::ended(&l.host, 0).await?;
    assert_ne!(ask(&l, json!({"session":"n-a"})).await?.0, 200);
    l.host.child.kill().await?;
    let key = l.root().join("push-key");
    fs::write(&key, [9; 32])?;
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600))?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    cfg["push"] = json!({"private_key_file":key,"subject":"mailto:test@example.invalid","origins":["https://push.invalid"]});
    cfg["supervisor"] = json!(true);
    cfg["mute"] = json!(true);
    fs::write(&l.cfg, cfg.to_string())?;
    let alive = vec![worker(&l.start, 4)];
    again(&mut l, true, alive).await?;
    let (_, body) = l.host.request("/v1/push", None, &person()).await?;
    let public = serde_json::from_str::<Value>(&body)?["public_key"].clone();
    let device = json!({"tag":"subscribe","operation":"sub","endpoint":"https://push.invalid/device","keys":{"p256dh":public,"auth":"AAAAAAAAAAAAAAAAAAAAAA"}});
    let answer = l
        .host
        .request("/v1/push", Some(&device.to_string()), &person())
        .await?;
    assert_eq!(answer.0, 200, "{}", answer.1);
    let db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch(
        "CREATE TABLE test_told(body BLOB);
        CREATE TRIGGER test_told AFTER INSERT ON service_about_layout WHEN new.owner GLOB 'push-limit:*' BEGIN INSERT INTO test_told VALUES(new.body); END;",
    )?;
    let told = || {
        db.prepare("SELECT CAST(body AS TEXT) FROM test_told")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()
    };
    let off = json!({"global":true,"enabled":false,"eligible":true,"children":[],"blocked":[]});
    let on = json!({"global":true,"enabled":true,"eligible":true,"children":[],"blocked":[]});

    // Only the person chooses it, and it lasts.
    assert_eq!(look(&l).await?, off);
    let wish = json!({"session":"n-a","enabled":true});
    let token = admin(&l.cfg, "issue", "session", "n-a").await?;
    let bearer = format!("Authorization: Bearer {token}\r\n");
    let agent = l
        .host
        .request(PATH, Some(&wish.to_string()), &bearer)
        .await?;
    assert_eq!(agent.0, 403);
    assert_ne!(
        ask(&l, json!({"session":"n-b","enabled":true})).await?.0,
        200
    );
    assert_eq!(look(&l).await?, off);
    assert_eq!(ask(&l, wish).await?, (200, on.clone()));

    // A used-up limit alone holds nothing up.
    let reset = now() + 3 * 3_600_000;
    let scope = week(&db, 100, now(), reset)?;
    assert_eq!(look(&l).await?, on);

    // Now a message waits behind the turn that runs.
    api(&l.host, &more("one")).await?;
    let id = workers::next(&mut l.ws, "prompt").await?["command_id"].clone();
    event(
        &mut l.ws,
        5,
        json!({"event":"turn_started","command_id":id,"turn_id":id}),
    )
    .await?;
    api(&l.host, &more("two")).await?;
    let view = look(&l).await?;
    let provider = view["hold"]["provider"].clone();
    assert_eq!(
        view["hold"],
        json!({"account":scope,"provider":provider,"reason":view["hold"]["reason"],"reset":reset / 1000 * 1000})
    );
    let reason = view["hold"]["reason"].as_str().unwrap();
    assert!(reason.ends_with(" weekly limit reached"), "{reason}");
    assert_eq!(view["blocked"], json!([{"account":scope}]));
    timeout(Duration::from_secs(12), async {
        while told()?.is_empty() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        anyhow::Ok(())
    })
    .await??;
    // A new reading, a restart and a look later it is still the same limit.
    week(&db, 100, now(), reset + 60_000)?;
    l.host.child.kill().await?;
    let alive = vec![worker(&l.start, 5)];
    again(&mut l, true, alive).await?;
    assert!(look(&l).await?["hold"].is_object());
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(told()?, [r#"{"session":"n-a","kind":"limit"}"#]);

    // Old figures, a limit that is not used up and one that ended say nothing.
    for (used, read, reset) in [
        (100, now() - 16 * 60_000, reset),
        (99, now(), reset),
        (100, now(), now() - 2_000),
    ] {
        week(&db, used, read, reset)?;
        assert_eq!(look(&l).await?, on, "{used} {read} {reset}");
    }

    // A muted session does not use up the notice of a new limit.
    db.execute(
        "DELETE FROM service_about_layout WHERE owner GLOB 'limit-told:*'",
        [],
    )?;
    let mute = |operation: &str, muted: bool| json!({"tag":"mute","session":"n-a","operation":operation,"muted":muted});
    api(&l.host, &mute("quiet", true)).await?;
    week(&db, 100, now(), reset + 24 * 3_600_000)?;
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(told()?.len(), 1);
    api(&l.host, &mute("loud", false)).await?;
    timeout(Duration::from_secs(12), async {
        while told()?.len() < 2 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        anyhow::Ok(())
    })
    .await??;

    // Off for every session by the everyday file; the choice stays.
    let dir = l.root().join("config");
    fs::create_dir_all(&dir)?;
    let text = "schema = 1\n[sessions]\nsupervisor_enabled = false\n";
    fs::write(dir.join("new"), text)?;
    fs::rename(dir.join("new"), dir.join("matrix-service.toml"))?;
    timeout(Duration::from_secs(10), async {
        while look(&l).await?["global"] == true {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        anyhow::Ok(())
    })
    .await??;
    let view = look(&l).await?;
    assert_eq!(view["enabled"], true);
    assert!(view["hold"].is_null(), "{view}");
    l.host.stop().await
}

/// Messages to other sessions that wait there for a used-up limit.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_delegated_message_that_waits_is_shown_after_ten_minutes() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    mute::ended(&l.host, 0).await?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    cfg["supervisor"] = json!(true);
    fs::write(&l.cfg, cfg.to_string())?;
    let alive = vec![worker(&l.start, 4)];
    again(&mut l, true, alive).await?;
    let wish = json!({"session":"n-a","enabled":true});
    assert_eq!(ask(&l, wish).await?.0, 200);
    api(&l.host, &create("n-b")).await?;
    let db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
    db.busy_timeout(Duration::from_secs(5))?;
    let prompt: String = db.query_row(
        "SELECT substr(id,9) FROM service_ops WHERE session='n-b' AND id GLOB 'command:*'",
        [],
        |r| r.get(0),
    )?;
    let watch = |since: u64| {
        db.execute(
            "INSERT OR REPLACE INTO agent_watches(call,caller,child,prompt,created_ms) VALUES('w','n-a','n-b',?,?)",
            (&prompt, since),
        )
    };
    let minute = 60_000;
    week(&db, 100, now(), now() + 60 * minute)?;
    watch(now() - 9 * minute)?;
    assert_eq!(look(&l).await?["children"], json!([]));
    let since = now() - 11 * minute;
    watch(since)?;
    let view = look(&l).await?;
    assert!(view["hold"].is_null(), "{view}");
    assert_eq!(view["children"].as_array().map(Vec::len), Some(1), "{view}");
    let child = &view["children"][0];
    assert_eq!(
        (&child["session"], &child["prompt"], &child["since"]),
        (&json!("n-b"), &json!(prompt), &json!(since))
    );
    assert!(child["hold"]["reset"].is_u64(), "{child}");
    // It counts no more once the limit is free again.
    week(&db, 10, now(), now() + 60 * minute)?;
    assert_eq!(look(&l).await?["children"], json!([]));
    l.host.stop().await
}
