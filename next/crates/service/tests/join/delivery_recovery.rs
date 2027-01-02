use super::*;
use idle_recovery::*;
use pausing::{begins, ends, running};
use trash::{change, soon};

const COOKIE: &str = "Cookie: __Host-session=synthetic\r\n";
fn person() -> String {
    format!("Origin: https://{NAME}\r\n{COOKIE}")
}
async fn raw(host: &Process, path: &str, q: &Value, headers: &str) -> Result<(u16, String)> {
    host.request(path, Some(&q.to_string()), headers).await
}
fn close(session: &str, op: &str) -> Value {
    json!({"tag":"close","session":session,"operation":op})
}
async fn summary(host: &Process) -> Result<Value> {
    Ok(history(host, "n-a").await?["summary"].clone())
}
async fn settled(host: &Process, want: impl Fn(&Value) -> bool) -> Result<Value> {
    let mut last = Value::Null;
    for () in asking() {
        last = summary(host).await?;
        if want(&last) {
            return Ok(last);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    anyhow::bail!("not settled {last}")
}
async fn sent() -> Result<Lab> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    soon(&l.host, &more("second")).await?;
    Ok(l)
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn delivery_healthy() -> Result<()> {
    let mut l = sent().await?;
    let p = workers::next(&mut l.ws, "prompt").await?;
    for _ in 0..10 {
        let row = summary(&l.host).await?;
        assert!(row["issue"].is_null(), "{row}");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    begins(&mut l.ws, "w", 5, &p).await?;
    l.host.stop().await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn delivery_reload() -> Result<()> {
    let mut l = sent().await?;
    let p = workers::next(&mut l.ws, "prompt").await?;
    let id = p["command_id"].as_str().unwrap();
    soon(&l.host, &more("third")).await?;
    l.ws = line(&l.host, &l.key, &l.enc, vec![worker(&l.start, 4)]).await?;
    let row = settled(&l.host, |s| s["issue"].is_object()).await?;
    assert_eq!(row["issue"]["input_id"], format!("worker:delivery:{id}"));
    assert!(row["issue"]["reason"].as_str().unwrap().contains("Reload"));
    assert_eq!(row["worker"]["attempt_id"], id);
    quiet(&mut l.ws).await?;
    let end = json!({"tag":"end_worker","session":"n-a","operation":"out","attempt_id":id});
    let result = api(&l.host, &end).await?;
    assert_eq!(api(&l.host, &end).await?, result);
    workers::next(&mut l.ws, "hibernate_session").await?;
    quiet(&mut l.ws).await?;
    prove_exit(l).await
}

async fn prove_exit(mut l: Lab) -> Result<()> {
    send(
        &mut l.ws,
        json!({"type":"snapshot","worker":slept(&l.start,4)}),
    )
    .await?;
    let row = settled(&l.host, |s| {
        s["worker"]["state"] == "ended" && s["again"] == "offered"
    })
    .await?;
    assert!(row["issue"].is_null(), "{row}");
    soon(&l.host, &change("resume", "re")).await?;
    let start = workers::next(&mut l.ws, "ensure_session").await?;
    let p = workers::ready(&mut l.ws, &start, "w2").await?;
    assert_eq!(p["content"][0]["text"], "third");
    begins(&mut l.ws, "w2", 2, &p).await?;
    running(&l, "third").await?;
    ends(&mut l.ws, "w2", 3, &p).await?;
    assert_eq!(api(&l.host, &more("second")).await?["tag"], "accepted");
    assert_eq!(
        history(&l.host, "n-a").await?["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["prompt"] == "second")
            .unwrap()["state"]["tag"],
        "unknown"
    );
    quiet(&mut l.ws).await?;
    l.host.stop().await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn delivery_timer() -> Result<()> {
    let l = lab_with(600_000, false, true).await?;
    let timer = |op: &str| json!({"session":"n-a","operation":op,"text":"timed","schedule":{"delivery":"back","fire_at_ms":Time.now().day_ms+60000}});
    let q = timer("timed");
    assert_eq!(raw(&l.host, "/v1/drafts/time", &q, &person()).await?.0, 200);
    assert_eq!(
        api(&l.host, &close("n-a", "timed")).await?["tag"],
        "accepted"
    );
    assert_eq!(api(&l.host, &close("n-a", "late")).await?["tag"], "closed");
    assert_eq!(
        raw(&l.host, "/v1/drafts/time", &timer("late"), &person())
            .await?
            .0,
        409
    );
    l.host.stop().await
}
async fn movement(first: bool) -> Result<()> {
    let l = lab_with(600_000, false, true).await?;
    api(&l.host, &create("n-b")).await?;
    api(
        &l.host,
        &json!({"tag":"save_draft","session":"n-a","operation":"mine","text":"parked"}),
    )
    .await?;
    let q = json!({"session":"n-a","to_session":"n-b","operation":"mv","draft":{"id":"mine","revision":1}});
    if first {
        assert_eq!(api(&l.host, &close("n-a", "mv")).await?["tag"], "closed");
    }
    assert_eq!(
        raw(&l.host, "/v1/drafts/move", &q, &person()).await?.0,
        if first { 409 } else { 200 }
    );
    assert_eq!(
        api(&l.host, &close("n-a", "mv")).await?["tag"],
        if first { "closed" } else { "accepted" }
    );
    let drafts = api(
        &l.host,
        &json!({"tag":"drafts","session":if first{"n-a"}else{"n-b"}}),
    )
    .await?;
    assert!(drafts.to_string().contains("parked"));
    l.host.stop().await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn delivery_move_first() -> Result<()> {
    movement(false).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn delivery_close_first() -> Result<()> {
    movement(true).await
}

async fn recovery_end(l: &mut Lab, id: &str, rev: u64) -> Result<Value> {
    let row = settled(&l.host, |s| {
        s["issue"]["input_id"] == format!("worker:end:{id}:{rev}")
    })
    .await?;
    assert_eq!(row["worker"]["attempt_id"], id);
    assert!(matches!(
        row["worker"]["state"].as_str(),
        Some("unknown" | "ending")
    ));
    assert_ne!(row["again"], "offered");
    let operation = if rev == 0 {
        format!("end-{id}")
    } else {
        format!("end-{id}-{rev}")
    };
    let q = json!({"tag":"end_worker","session":"n-a","operation":operation,"attempt_id":id});
    let accepted = api(&l.host, &q).await?;
    assert_eq!(accepted, api(&l.host, &q).await?);
    let end = workers::next(&mut l.ws, "hibernate_session").await?;
    quiet(&mut l.ws).await?;
    Ok(end)
}

async fn recover_end(case: &str) -> Result<()> {
    let mut l = sent().await?;
    let p = workers::next(&mut l.ws, "prompt").await?;
    let id = p["command_id"].as_str().unwrap();
    soon(&l.host, &more("third")).await?;
    let mut w = worker(&l.start, 4);
    if case == "exited" {
        w["state"] = json!("exited");
        w["exit_detail"] = json!("process exited with code 1");
    }
    let missing = matches!(case, "missing" | "exited");
    l.ws = line(
        &l.host,
        &l.key,
        &l.enc,
        if case == "missing" { vec![] } else { vec![w] },
    )
    .await?;
    let previous = if missing {
        let e = recovery_end(&mut l, id, 0).await?;
        send(&mut l.ws,json!({"type":"command_ack","command_id":e["command_id"],"session_id":"n-a","accepted":false,"reason":"session has no live worker"})).await?;
        quiet(&mut l.ws).await?;
        let row = summary(&l.host).await?;
        assert_ne!(row["again"], "offered", "{row}");
        assert_eq!(row["issue"]["input_id"], format!("worker:missing:{id}"));
        let reason = row["issue"]["reason"].as_str().unwrap();
        assert!(reason.contains("verify the old process has stopped"));
        assert!(reason.contains("End anyway through the API"));
        assert!(reason.contains("Do not resend"));
        assert_eq!(
            raw(
                &l.host,
                service::PATH,
                &change("resume", "early"),
                &person()
            )
            .await?
            .0,
            409
        );
        quiet(&mut l.ws).await?;
        // The same worker can return. Absence never released its slot.
        l.ws = line(&l.host, &l.key, &l.enc, vec![worker(&l.start, 4)]).await?;
        e
    } else {
        settled(&l.host, |s| {
            s["issue"]["input_id"] == format!("worker:delivery:{id}")
        })
        .await?;
        api(&l.host,&json!({"tag":"end_worker","session":"n-a","operation":format!("end-{id}"),"attempt_id":id})).await?;
        let e = workers::next(&mut l.ws, "hibernate_session").await?;
        quiet(&mut l.ws).await?;
        assert!(
            !summary(&l.host).await?["issue"]["input_id"]
                .as_str()
                .unwrap()
                .starts_with("worker:end:")
        );
        if case == "ack_cut" {
            send(&mut l.ws,json!({"type":"command_ack","command_id":e["command_id"],"session_id":"n-a","accepted":true})).await?;
            quiet(&mut l.ws).await?;
            assert_ne!(summary(&l.host).await?["again"], "offered");
        }
        if case == "cut" || case == "ack_cut" {
            l.ws = line(&l.host, &l.key, &l.enc, vec![worker(&l.start, 4)]).await?;
        } else {
            send(&mut l.ws,json!({"type":"command_ack","command_id":e["command_id"],"session_id":"n-a","accepted":false,"reason":"session is busy"})).await?;
        }
        e
    };
    quiet(&mut l.ws).await?;
    let retry = recovery_end(&mut l, id, 1).await?;
    assert_ne!(retry["command_id"], previous["command_id"]);
    // A delayed refusal for the first End cannot offer a third one.
    send(
        &mut l.ws,
        json!({
            "type":"command_ack","command_id":previous["command_id"],"session_id":"n-a",
            "accepted":false,"reason":"session is busy"
        }),
    )
    .await?;
    quiet(&mut l.ws).await?;
    let row = summary(&l.host).await?;
    assert!(
        !row["issue"]["input_id"]
            .as_str()
            .unwrap()
            .starts_with("worker:end:"),
        "{row}"
    );
    assert_eq!(
        raw(
            &l.host,
            service::PATH,
            &change("resume", "early2"),
            &person()
        )
        .await?
        .0,
        409
    );
    quiet(&mut l.ws).await?;
    prove_exit(l).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn delivery_missing() -> Result<()> {
    recover_end("missing").await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn delivery_exited_without_event() -> Result<()> {
    recover_end("exited").await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn delivery_refused_end() -> Result<()> {
    recover_end("refused").await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn delivery_cut_end() -> Result<()> {
    recover_end("cut").await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn delivery_pending_on_return() -> Result<()> {
    before_started(false).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn delivery_current_on_return() -> Result<()> {
    before_started(true).await
}
async fn before_started(current: bool) -> Result<()> {
    let mut l = sent().await?;
    let p = workers::next(&mut l.ws, "prompt").await?;
    let mut w = worker(&l.start, 4);
    if current {
        w["state"] = json!("busy");
        w["current_turn_id"] = p["command_id"].clone();
    } else {
        w["pending_prompt_count"] = json!(1);
    }
    l.ws = line(&l.host, &l.key, &l.enc, vec![w]).await?;
    quiet(&mut l.ws).await?;
    let row = summary(&l.host).await?;
    assert!(row["issue"].is_null(), "{row}");
    begins(&mut l.ws, "w", 5, &p).await?;
    running(&l, "second").await?;
    l.host.stop().await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn delivery_slow_on_healthy_line() -> Result<()> {
    let mut l = sent().await?;
    let p = workers::next(&mut l.ws, "prompt").await?;
    beat(&mut l, 32).await?;
    let row = summary(&l.host).await?;
    assert!(row["issue"].is_null(), "{row}");
    begins(&mut l.ws, "w", 5, &p).await?;
    running(&l, "second").await?;
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn delivery_ack_then_cut() -> Result<()> {
    recover_end("ack_cut").await
}

// delivery-4: keep the transport open with heartbeats, independently of
// snapshots. A command acknowledgement is not proof of a started turn.
async fn beat(l: &mut Lab, seconds: u64) -> Result<()> {
    for _ in 0..seconds {
        l.ws.send(Message::Text(
            json!({"type":"heartbeat","sent_at_ms":Time.now().day_ms})
                .to_string()
                .into(),
        ))
        .await?;
        assert!(frames(&mut l.ws, 1000).await?.is_empty());
    }
    Ok(())
}

async fn idle(l: &mut Lab) -> Result<()> {
    send(
        &mut l.ws,
        json!({"type":"snapshot","worker":worker(&l.start,4)}),
    )
    .await
}

async fn lost() -> Result<(Lab, Value)> {
    let mut l = sent().await?;
    let p = workers::next(&mut l.ws, "prompt").await?;
    soon(&l.host, &more("third")).await?;
    Ok((l, p))
}

async fn lost_on_line(ack: bool, returned: bool) -> Result<()> {
    let (mut l, p) = lost().await?;
    let id = p["command_id"].as_str().unwrap();
    if ack {
        send(
            &mut l.ws,
            json!({"type":"command_ack","command_id":id,"session_id":"n-a","accepted":true}),
        )
        .await?;
    }
    if returned {
        let mut w = worker(&l.start, 4);
        w["state"] = json!("busy");
        w["current_turn_id"] = json!("native-turn");
        l.ws = line(&l.host, &l.key, &l.enc, vec![w]).await?;
        beat(&mut l, 1).await?;
    } else {
        idle(&mut l).await?;
    }
    assert!(summary(&l.host).await?["issue"].is_null());
    beat(&mut l, 15).await?;
    idle(&mut l).await?;
    beat(&mut l, 15).await?;
    idle(&mut l).await?;
    let row = settled(&l.host, |r| {
        r["issue"]["input_id"] == format!("worker:delivery:{id}")
    })
    .await?;
    assert_eq!(row["worker"]["state"], "available");
    api(&l.host,&json!({"tag":"end_worker","session":"n-a","operation":format!("end-{id}"),"attempt_id":id})).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    quiet(&mut l.ws).await?;
    prove_exit(l).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn d4_lost_on_a_line_that_stays() -> Result<()> {
    lost_on_line(false, false).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn d4_acknowledged_but_lost() -> Result<()> {
    lost_on_line(true, false).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn d4_quiet_then_idle() -> Result<()> {
    lost_on_line(false, true).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn d4_short_cut() -> Result<()> {
    let (mut l, p) = lost().await?;
    l.ws.close(None).await?;
    tokio::time::sleep(Duration::from_millis(600)).await;
    let row = summary(&l.host).await?;
    assert!(row["issue"].is_null(), "{row}");
    l.ws = line(&l.host, &l.key, &l.enc, vec![worker(&l.start, 4)]).await?;
    begins(&mut l.ws, "w", 5, &p).await?;
    running(&l, "second").await?;
    l.host.stop().await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn d4_lost_end_on_live_line() -> Result<()> {
    let (mut l, p) = lost().await?;
    let id = p["command_id"].as_str().unwrap();
    l.ws = line(&l.host, &l.key, &l.enc, vec![worker(&l.start, 4)]).await?;
    settled(&l.host, |r| {
        r["issue"]["input_id"] == format!("worker:delivery:{id}")
    })
    .await?;
    api(&l.host,&json!({"tag":"end_worker","session":"n-a","operation":format!("end-{id}"),"attempt_id":id})).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    beat(&mut l, 15).await?;
    idle(&mut l).await?;
    beat(&mut l, 15).await?;
    idle(&mut l).await?;
    recovery_end(&mut l, id, 1).await?;
    prove_exit(l).await
}

// Delivery-5: a background task can outlive the conversation. A lost
// handoff must still be visible and accept an End without killing it.
async fn lost_with_background(cut: bool) -> Result<()> {
    let (mut l, p) = lost().await?;
    let id = p["command_id"].as_str().unwrap();
    let mut w = worker(&l.start, 4);
    w["background_tasks"] = json!(1);
    if cut {
        l.ws = line(&l.host, &l.key, &l.enc, vec![w.clone()]).await?;
    }
    for _ in 0..7 {
        beat(&mut l, 5).await?;
        send(&mut l.ws, json!({"type":"snapshot","worker":w})).await?;
    }
    let row = settled(&l.host, |r| {
        r["issue"]["input_id"] == format!("worker:delivery:{id}")
    })
    .await?;
    assert_eq!(row["worker"]["state"], "available", "{row}");
    let reason = row["issue"]["reason"].as_str().unwrap();
    assert!(
        reason.contains("Reload") && reason.contains("background"),
        "{reason}"
    );
    let q =
        json!({"tag":"end_worker","session":"n-a","operation":format!("end-{id}"),"attempt_id":id});
    let accepted = api(&l.host, &q).await?;
    assert_eq!(accepted, api(&l.host, &q).await?);
    let row = settled(&l.host, |r| r["worker"]["state"] == "ending").await?;
    let reason = row["issue"]["reason"].as_str().unwrap();
    assert!(
        reason.contains("queued") && reason.contains("background") && !reason.contains("Dismiss"),
        "{reason}"
    );
    assert_ne!(row["again"], "offered");
    send(&mut l.ws, json!({"type":"snapshot","worker":w})).await?;
    quiet(&mut l.ws).await?;
    idle(&mut l).await?;
    let end = workers::next(&mut l.ws, "hibernate_session").await?;
    assert_eq!(end["expected_worker_epoch"], "w");
    quiet(&mut l.ws).await?;
    prove_exit(l).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn d5_lost_with_background_work() -> Result<()> {
    lost_with_background(false).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn d5_lost_background_on_return() -> Result<()> {
    lost_with_background(true).await
}
