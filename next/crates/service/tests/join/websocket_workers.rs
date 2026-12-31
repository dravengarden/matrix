//! Loopback host tests with a scripted Machine and a disposable Journal.
use super::*;

pub(super) async fn inventory(
    host: &Process,
    key: &Path,
    enc: &str,
    worker: Value,
) -> Result<Socket> {
    inventory_of(host, key, enc, vec![worker]).await
}
pub(super) async fn inventory_of(
    host: &Process,
    key: &Path,
    enc: &str,
    workers: Vec<Value>,
) -> Result<Socket> {
    let mut ws = dial(host, key, enc).await?;
    let hello = read(&mut ws).await?;
    read(&mut ws).await?;
    let mut inv = frame("runtime");
    inv["frame"]["controller_epoch"] = hello["controller_epoch"].clone();
    inv["frame"]["workers"] = json!(workers);
    ws.send(Message::Text(inv.to_string().into())).await?;
    Ok(ws)
}

async fn create(host: &Process, ws: &mut Socket, id: &str) -> Result<Value> {
    api(
        host,
        &json!({"tag":"create","session":id,"operation":"one","provider":"codex","first":"first"}),
    )
    .await?;
    next(ws, "ensure_session").await
}
pub(super) async fn next(ws: &mut Socket, kind: &str) -> Result<Value> {
    let store = Store::default();
    command(ws, &store, &mut Machine::new(&store, None), kind).await
}
pub(super) async fn ready(ws: &mut Socket, start: &Value, epoch: &str) -> Result<Value> {
    let mut w = snapshot(start);
    w["worker_epoch"] = json!(epoch);
    w["generation"] = start["session"]["generation"].clone();
    send(ws, json!({"type":"snapshot","worker":w})).await?;
    send(ws,json!({"type":"worker_event","session_id":start["session"]["session_id"],"worker_epoch":epoch,"runtime_seq":1,"event":{"event":"status","state":"running"}})).await?;
    next(ws, "prompt").await
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn h2_placeholder_does_not_bind() -> Result<()> {
    let root = tempfile::tempdir()?;
    let host = Process::start(&prepare(root.path())?).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    let start = create(&host, &mut ws, "n-a").await?;
    drop(ws);
    let mut placeholder = snapshot(&start);
    placeholder["worker_epoch"] = json!("broker-n-a");
    placeholder["state"] = json!("starting");
    placeholder["last_runtime_seq"] = json!(0);
    let mut ws = inventory(&host, &key, &enc, placeholder).await?;
    assert_eq!(
        ready(&mut ws, &start, "w").await?["content"][0]["text"],
        "first"
    );
    host.stop().await
}

async fn resume(change: bool, preferences: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = if preferences {
        options::config(root.path())?
    } else {
        prepare(root.path())?
    };
    let mut host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    let start = create(&host, &mut ws, "n-a").await?;
    let id = ready(&mut ws, &start, "w").await?["command_id"].clone();
    event(
        &mut ws,
        2,
        json!({"event":"agent_session_id","agent_session_id":"thread","materialized":true}),
    )
    .await?;
    event(
        &mut ws,
        3,
        json!({"event":"turn_started","command_id":id,"turn_id":id}),
    )
    .await?;
    event(
        &mut ws,
        4,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
    .await?;
    event(
        &mut ws,
        5,
        json!({"event":"status","state":"exited","detail":null}),
    )
    .await?;
    loop {
        let msg = read(&mut ws).await?;
        if msg["frame"]["type"] == "ack" && msg["frame"]["runtime_seq"] == 5 {
            break;
        }
    }
    // ACK 5 covers receipt. An ordinary exit removes the worker from history
    // before the session necessarily applies it. Check that commit too.
    timeout(Duration::from_secs(4), async {
        let db = rusqlite::Connection::open_with_flags(
            root.path().join("ledger/ledger.sqlite"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        loop {
            let page = api(&host, &json!({"tag":"history","session":"n-a"})).await?;
            if page["items"][0]["state"]["tag"] == "ended"
                && page["summary"]["worker"].is_null()
                && db.query_row(
                    "SELECT exited FROM service_runs WHERE session='n-a' AND worker='w'",
                    [],
                    |r| r.get::<_, bool>(0),
                )?
            {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .context("waiting for the worker exit to commit")??;
    if preferences {
        for value in ["low", "high", "low"] {
            let q = json!({"tag":"set_option","session":"n-a","operation":value,"option":"effort","value":value});
            assert_eq!(api(&host, &q).await?["tag"], "stored");
        }
    }
    let prompt = json!({"tag":"prompt","session":"n-a","operation":"two","text":"second"});
    timeout(Duration::from_secs(4), async {
        while api(&host, &prompt).await.is_err() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    drop(ws);
    host.child.kill().await?;
    if change {
        let mut cfg_data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
        cfg_data["account"]["generation"] = json!("build2");
        fs::write(&cfg, cfg_data.to_string())?;
    }
    let host = Process::start(&cfg).await?;
    let mut ws = online(&host, &key, &enc).await?;
    let resume = json!({"tag":"resume","session":"n-a","operation":"res"});
    timeout(Duration::from_secs(4), async {
        while api(&host, &resume).await.is_err() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    let mut fresh = next(&mut ws, "ensure_session").await?;
    if preferences {
        assert_eq!(
            fresh["session"]
                .as_object_mut()
                .unwrap()
                .remove("initial_config_preferences"),
            Some(json!({"reasoning_effort":"high"}))
        );
    }
    assert_eq!(fresh["session"]["agent_session_id"], "thread");
    if change {
        assert_eq!(fresh["session"]["generation"], "build2");
    }
    drop(ws);
    let mut old = snapshot(&start);
    old["state"] = json!("exited");
    old["last_runtime_seq"] = json!(5);
    let mut ws = inventory(&host, &key, &enc, old).await?;
    if preferences {
        let mut w = snapshot(&fresh);
        w["worker_epoch"] = json!("w2");
        w["last_runtime_seq"] = json!(2);
        send(&mut ws, json!({"type":"snapshot","worker":w})).await?;
        for (n, e) in [
            (
                1,
                json!({"event":"config_options","options":[{"id":"reasoning_effort","currentValue":"high"}]}),
            ),
            (2, json!({"event":"status","state":"running"})),
        ] {
            send(&mut ws,json!({"type":"worker_event","session_id":"n-a","worker_epoch":"w2","runtime_seq":n,"event":e})).await?;
        }
        assert_eq!(
            next(&mut ws, "prompt").await?["content"][0]["text"],
            "second"
        );
    } else {
        assert_eq!(
            ready(&mut ws, &fresh, "w2").await?["content"][0]["text"],
            "second"
        );
    }
    host.stop().await
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn h3_resume_after_upgrade() -> Result<()> {
    resume(true, false).await
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn h4_old_exit_is_not_the_new_worker() -> Result<()> {
    resume(false, false).await
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn h5_untrusted_snapshot_is_local() -> Result<()> {
    for missing in [false, true] {
        let root = tempfile::tempdir()?;
        let host = Process::start(&prepare(root.path())?).await?;
        let (key, enc) = enroll(&host, root.path()).await?;
        let mut ws = online(&host, &key, &enc).await?;
        let start = create(&host, &mut ws, "n-a").await?;
        let mut bad = snapshot(&start);
        if missing {
            bad.as_object_mut().unwrap().remove("launch");
        } else {
            bad["launch"]["cwd"] = json!("/other");
        }
        send(&mut ws, json!({"type":"snapshot","worker":bad})).await?;
        event(&mut ws, 1, json!({"event":"status","state":"running"})).await?;
        let other = create(&host, &mut ws, "n-b").await?;
        assert_eq!(other["session"]["session_id"], "n-b");
        timeout(Duration::from_secs(4), async {
            loop {
                let page = api(&host, &json!({"tag":"history","session":"n-a"})).await?;
                if page["summary"]["issue"]["state"] == "held" {
                    return Ok::<_, anyhow::Error>(());
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .context("waiting for the snapshot issue in history")??;
        host.stop().await?;
    }
    Ok(())
}

#[path = "manage.rs"]
mod manage;
#[path = "modes.rs"]
mod modes;
#[path = "options.rs"]
mod options;

#[tokio::test]
#[ignore = "staged session Pack"]
async fn r7_choice_survives_restart_and_resume() -> Result<()> {
    resume(false, true).await
}
