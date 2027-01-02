use super::*;
use idle_recovery::*;
use pausing::{begins, ends, kill_host, queue, running, sent};
use trash::{again, older, refused, soon};

fn clear(operation: &str) -> Value {
    json!({"tag":"clear_conversation","session":"n-a","operation":operation})
}
async fn summary(l: &Lab) -> Result<Value> {
    Ok(history(&l.host, "n-a").await?["summary"].clone())
}
async fn idle(l: &Lab) -> Result<()> {
    timeout(Duration::from_secs(5), async {
        while summary(l).await?["activity"] != "idle" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(())
    })
    .await?
}
async fn forgotten(l: &Lab) -> Result<()> {
    timeout(Duration::from_secs(5), async {
        while !older(l.root())?.is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(())
    })
    .await?
}
async fn markers(l: &Lab) -> Result<usize> {
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (status, page) = l
        .host
        .request("/v1/transcript", Some(r#"{"session":"n-a"}"#), &headers)
        .await?;
    ensure!(status == 200, "{page}");
    Ok(page.matches("context_cleared").count())
}

/// The old worker gets nothing more. The next one continues nothing.
async fn clears(kill: usize) -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    running(&l, "first").await?;
    assert_eq!(summary(&l).await?["clear"], true);
    refused(&l.host, &clear("early"), "turn is running").await?;
    event(
        &mut l.ws,
        4,
        json!({"event":"context_usage","used":70,"size":100,"raw":{"used":70,"size":100},"observed_at_ms":1}),
    )
    .await?;
    let id = l.start["turn"].clone();
    event(
        &mut l.ws,
        5,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
    .await?;
    idle(&l).await?;
    timeout(Duration::from_secs(5), async {
        while summary(&l).await?["context"]["used"] != 70 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        anyhow::Ok(())
    })
    .await??;
    soon(&l.host, &clear("wipe")).await?;
    assert!(older(l.root())?.contains("cleared conversation has ended before rollback for n-a"));
    // Sent while the old worker still runs.
    api(&l.host, &more("second")).await?;
    kill_host(&mut l, kill == 0, 5).await?;
    api(&l.host, &clear("wipe")).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    quiet(&mut l.ws).await?;
    assert_eq!(queue(&l).await?, json!(["second"]));
    assert!(summary(&l).await?.get("context").is_none());
    if kill == 1 {
        let ended = slept(&l.start, 5);
        again(&mut l, true, vec![ended]).await?;
    } else {
        send(
            &mut l.ws,
            json!({"type":"snapshot","worker":slept(&l.start,5)}),
        )
        .await?;
    }
    let start = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(start["session"]["agent_session_id"], Value::Null, "{start}");
    if kill == 2 {
        let mut started = worker(&start, 0);
        started["worker_epoch"] = json!("w2");
        started["generation"] = start["session"]["generation"].clone();
        again(&mut l, true, vec![started]).await?;
    }
    let prompt = workers::ready(&mut l.ws, &start, "w2").await?;
    assert_eq!(prompt["content"][0]["text"], "second");
    assert_eq!(older(l.root())?, "");
    begins(&mut l.ws, "w2", 2, &prompt).await?;
    ends(&mut l.ws, "w2", 3, &prompt).await?;
    api(&l.host, &clear("wipe")).await?;
    assert_eq!(markers(&l).await?, 1);
    soon(&l.host, &more("third")).await?;
    sent(&mut l.ws, "third").await?;
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn clearing_starts_a_new_conversation() -> Result<()> {
    clears(usize::MAX).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn clearing_the_conversation_survives_a_kill_at_each_step() -> Result<()> {
    for kill in 0..3 {
        clears(kill).await.context(format!("kill {kill}"))?;
    }
    Ok(())
}

/// The worker already rests, so the next start is the first of a new one.
#[tokio::test]
#[ignore = "staged Pack"]
async fn clearing_a_resting_session() -> Result<()> {
    let mut l = lab_with(100, false, true).await?;
    finish(&mut l).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    let mut rested = slept(&l.start, 4);
    rested["agent_session_id"] = json!("thread");
    send(&mut l.ws, json!({"type":"snapshot","worker":rested})).await?;
    soon(&l.host, &clear("wipe")).await?;
    forgotten(&l).await?;
    // The session no longer knows it, and the provider still has it.
    let left = purge::remains(l.root())?;
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0]["conversation"], "thread");
    quiet(&mut l.ws).await?;
    soon(&l.host, &more("second")).await?;
    let start = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(start["session"]["agent_session_id"], Value::Null);
    let prompt = workers::ready(&mut l.ws, &start, "w2").await?;
    assert_eq!(prompt["content"][0]["text"], "second");
    // It is an ordinary conversation again and continues after a rest.
    told_thread(&mut l.ws).await?;
    begins(&mut l.ws, "w2", 3, &prompt).await?;
    ends(&mut l.ws, "w2", 4, &prompt).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    let mut gone = slept(&start, 4);
    gone["worker_epoch"] = json!("w2");
    gone["agent_session_id"] = json!("thread-2");
    send(&mut l.ws, json!({"type":"snapshot","worker":gone})).await?;
    soon(&l.host, &more("third")).await?;
    let start = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(start["session"]["agent_session_id"], "thread-2");
    l.host.stop().await
}
/// Only the first conversation of a copy can need the one it was made from.
#[tokio::test]
#[ignore = "staged Pack"]
async fn what_a_cleared_copy_leaves_with_the_provider() -> Result<()> {
    let mut l = lab_with(100, false, true).await?;
    finish(&mut l).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    let mut rested = slept(&l.start, 4);
    rested["agent_session_id"] = json!("thread");
    send(&mut l.ws, json!({"type":"snapshot","worker":rested})).await?;
    confirmed_sleep(l.root()).await?;
    // The row alone. A start with it would wait for the worktree of the copy.
    let db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
    db.busy_timeout(Duration::from_secs(5))?;
    let copied = "INSERT INTO service_forks VALUES('n-a','n-gone',x'7b7d','source',NULL,'tree',0)";
    db.execute_batch(copied)?;
    soon(&l.host, &clear("wipe")).await?;
    db.execute_batch("DELETE FROM service_forks")?;
    forgotten(&l).await?;
    let first = purge::remains(l.root())?;
    assert_eq!(first.len(), 1, "{first:?}");
    assert_eq!(first[0]["base"], "source");

    soon(&l.host, &more("second")).await?;
    let start = workers::next(&mut l.ws, "ensure_session").await?;
    let prompt = workers::ready(&mut l.ws, &start, "w2").await?;
    told_thread(&mut l.ws).await?;
    begins(&mut l.ws, "w2", 3, &prompt).await?;
    ends(&mut l.ws, "w2", 4, &prompt).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    let mut gone = slept(&start, 4);
    gone["worker_epoch"] = json!("w2");
    gone["agent_session_id"] = json!("thread-2");
    send(&mut l.ws, json!({"type":"snapshot","worker":gone})).await?;
    soon(
        &l.host,
        &json!({"tag":"trash","session":"n-a","operation":"away"}),
    )
    .await?;
    db.execute_batch(copied)?;
    purge::erased(&l.host, "n-a").await?;
    let left = purge::remains(l.root())?;
    assert_eq!(left.len(), 2, "{left:?}");
    assert_eq!(left[0], first[0]);
    assert_eq!(left[1]["conversation"], "thread-2");
    assert_eq!(left[1]["base"], Value::Null);
    l.host.stop().await
}
async fn told_thread(ws: &mut Socket) -> Result<()> {
    send(
        ws,
        json!({"type":"worker_event","session_id":"n-a","worker_epoch":"w2","runtime_seq":2,
        "event":{"event":"agent_session_id","agent_session_id":"thread-2","materialized":true}}),
    )
    .await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn clearing_belongs_to_a_person_and_an_offer() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    idle(&l).await?;
    let token = admin(&l.cfg, "issue", "session", "n-a").await?;
    let (status, body) = l
        .host
        .request(
            service::PATH,
            Some(&clear("a").to_string()),
            &format!("Authorization: Bearer {token}\r\n"),
        )
        .await?;
    ensure!(status != 200, "{body}");
    let mut settings: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    settings["clear_conversation"] = json!(false);
    fs::write(&l.cfg, settings.to_string())?;
    kill_host(&mut l, true, 4).await?;
    refused(&l.host, &clear("a"), "not available").await?;
    assert!(summary(&l).await?.get("clear").is_none());
    assert_eq!(markers(&l).await?, 0);
    l.host.stop().await
}
