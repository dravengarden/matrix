use super::*;
use idle_recovery::*;
use std::os::unix::fs::PermissionsExt;
use trash::again;

fn mute(operation: &str, muted: bool) -> Value {
    json!({"tag":"mute","session":"n-a","operation":operation,"muted":muted})
}

/// A muted session tells no device about its turns, also after a kill.
#[tokio::test]
#[ignore = "staged Pack"]
async fn mute_keeps_the_devices_quiet() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    ended(&l.host, 0).await?;
    l.host.child.kill().await?;
    let key = l.root().join("push-key");
    fs::write(&key, [9; 32])?;
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600))?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    cfg["push"] = json!({"private_key_file":key,"subject":"mailto:test@example.invalid","origins":["https://push.invalid"]});
    cfg["mute"] = json!(true);
    cfg["notification_choices"] = json!(true);
    fs::write(&l.cfg, cfg.to_string())?;
    let alive = vec![worker(&l.start, 4)];
    again(&mut l, true, alive).await?;
    let person = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (_, body) = l.host.request("/v1/push", None, &person).await?;
    let public = serde_json::from_str::<Value>(&body)?["public_key"].clone();
    let endpoint = "https://push.invalid/device";
    let everything = json!({"input":true,"error":true,"completed":true});
    for (body, status) in [
        (json!({"tag":"chosen","endpoint":endpoint}), 409),
        (
            json!({"tag":"subscribe","operation":"sub","endpoint":endpoint,"keys":{"p256dh":public,"auth":"AAAAAAAAAAAAAAAAAAAAAA"}}),
            200,
        ),
        (
            json!({"tag":"choose","operation":"all","endpoint":endpoint,"choices":everything}),
            200,
        ),
        (json!({"tag":"chosen","endpoint":endpoint}), 200),
    ] {
        let answer = l
            .host
            .request("/v1/push", Some(&body.to_string()), &person)
            .await?;
        assert_eq!(answer.0, status, "{body} {}", answer.1);
    }
    // The sender takes a row at once, so count what was ever put there.
    let db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
    db.execute_batch(
        "CREATE TABLE test_told(body BLOB);
        CREATE TRIGGER test_told AFTER INSERT ON push_queue BEGIN INSERT INTO test_told VALUES(new.body); END;",
    )?;
    let told = || db.query_row("SELECT count(*) FROM test_told", [], |r| r.get::<_, u64>(0));

    let token = admin(&l.cfg, "issue", "session", "n-a").await?;
    let bearer = format!("Authorization: Bearer {token}\r\n");
    let agent = l
        .host
        .request(
            service::PATH,
            Some(&mute("agent", true).to_string()),
            &bearer,
        )
        .await?;
    assert_eq!(agent.0, 409, "{}", agent.1);
    let receipt = api(&l.host, &mute("one", true)).await?;
    let old = api_reading(&l.host, &json!({"tag":"list"}), "files").await?;
    assert!(old["sessions"][0]["muted"].is_null(), "{old}");
    let alive = vec![worker(&l.start, 4)];
    again(&mut l, true, alive).await?;
    assert_eq!(history(&l.host, "n-a").await?["summary"]["muted"], true);
    turn(&mut l, "quiet", 5).await?;
    ended(&l.host, 1).await?;
    assert_eq!(told()?, 0);

    api(&l.host, &mute("two", false)).await?;
    // A late copy of the first change does not mute it again.
    assert_eq!(api(&l.host, &mute("one", true)).await?, receipt);
    turn(&mut l, "later", 7).await?;
    ended(&l.host, 2).await?;
    assert_eq!(told()?, 1);
    l.host.stop().await
}
pub(super) async fn ended(host: &Process, item: usize) -> Result<()> {
    timeout(Duration::from_secs(5), async {
        while history(host, "n-a").await?["items"][item]["state"]["tag"] != "ended" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(())
    })
    .await?
}
async fn turn(l: &mut Lab, operation: &str, first: u64) -> Result<()> {
    api(&l.host, &more(operation)).await?;
    let id = workers::next(&mut l.ws, "prompt").await?["command_id"].clone();
    for (seq, body) in [
        (
            first,
            json!({"event":"turn_started","command_id":id,"turn_id":id}),
        ),
        (
            first + 1,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
        ),
    ] {
        send(&mut l.ws, json!({"type":"worker_event","session_id":"n-a","worker_epoch":"w","runtime_seq":seq,"event":body})).await?;
    }
    Ok(())
}
