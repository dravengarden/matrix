//! One press of a person ends a dead worker and starts the session again.
use super::*;
use idle_recovery::*;
use trash::{again as kill, change, refused, soon};

const REFUSED: &str = r#"error: Internal error: {"codexErrorInfo":"unauthorized"}"#;

/// The turn is refused with a second prompt behind it, the worker reports its
/// own crash and stays, and a third prompt comes after that.
async fn crashed() -> Result<(Lab, Vec<Value>)> {
    let mut l = lab_with(600_000, false, true).await?;
    api(&l.host, &more("second")).await?;
    let id = l.start["turn"].clone();
    event(
        &mut l.ws,
        4,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":REFUSED}),
    )
    .await?;
    event(
        &mut l.ws,
        5,
        json!({"event":"status","state":"crashed","detail":"refused"}),
    )
    .await?;
    let holds = wait_holds(&l.host).await?;
    let page = wait_again(&l.host, "held").await?;
    assert_eq!(page["summary"]["holds"][0], holds[0]["reason"], "{page}");
    api(&l.host, &more("third")).await?;
    Ok((l, holds))
}
async fn wait_again(host: &Process, want: &str) -> Result<Value> {
    awaited(async {
        loop {
            let page = history(host, "n-a").await?;
            if page["summary"]["again"] == want {
                return Ok(page);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
}
/// The list alone tells a dead worker in its place from one that has ended.
async fn listed(host: &Process, session: &str) -> Result<Value> {
    let page = api(host, &json!({"tag":"list"})).await?;
    let rows = page["sessions"].as_array().context("sessions")?;
    let row = rows.iter().find(|row| row["session"] == session);
    Ok(row.context("row")?.clone())
}
async fn release(host: &Process, holds: &[Value]) -> Result<()> {
    for h in holds {
        account_request(
            host,
            json!({"tag":"release","id":h["id"],"reason":h["reason"]}),
        )
        .await?;
    }
    Ok(())
}
fn dead(start: &Value) -> Value {
    let mut w = worker(start, 5);
    w["state"] = json!("crashed");
    w
}
/// Every waiting prompt once, in order, by the new worker.
async fn goes_on(l: &mut Lab) -> Result<()> {
    let next = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(next["session"]["agent_session_id"], "thread");
    let mut prompt = match workers::ready(&mut l.ws, &next, "w2").await {
        Ok(prompt) => prompt,
        Err(e) => anyhow::bail!("{e:#} {}", history(&l.host, "n-a").await?),
    };
    assert_eq!(prompt["content"][0]["text"], "second");
    let mut seq = 1;
    for last in [false, true] {
        let id = prompt["command_id"].clone();
        for body in [
            json!({"event":"turn_started","command_id":id,"turn_id":id}),
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
        ] {
            seq += 1;
            send(&mut l.ws, json!({"type":"worker_event","session_id":"n-a","worker_epoch":"w2","runtime_seq":seq,"event":body})).await?;
        }
        if !last {
            prompt = match workers::next(&mut l.ws, "prompt").await {
                Ok(prompt) => prompt,
                Err(e) => anyhow::bail!("{e:#} {}", history(&l.host, "n-a").await?),
            };
            assert_eq!(prompt["content"][0]["text"], "third");
        }
    }
    // The final worker frame and the HTTP history read travel independently.
    // Wait for the turn result, then check the socket for any extra command.
    // Before turn_started is committed, the issued command can still
    // have unknown delivery. Only an observed result settles this check.
    awaited(async {
        loop {
            let page = history(&l.host, "n-a").await?;
            let state = page["items"][2]["state"]["tag"].as_str();
            if matches!(state, Some("ended" | "delivered")) {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("waiting for the resumed third prompt to finish")?;
    quiet(&mut l.ws).await?;
    let page = history(&l.host, "n-a").await?;
    assert_eq!(page["items"].as_array().context("items")?.len(), 3);
    assert_eq!(page["items"][2]["prompt"], "third", "{page}");
    assert!(page["summary"]["again"].is_null(), "{page}");
    for item in page["items"].as_array().context("items")? {
        let tag = &item["state"]["tag"];
        ensure!(tag == "ended" || tag == "delivered", "{page}");
    }
    Ok(())
}

/// Half an answer never looks like a whole one.
#[tokio::test]
#[ignore = "staged session"]
async fn a_cut_answer_does_not_look_complete() -> Result<()> {
    let failed = "error: Internal error: Anthropic stream ended before message_stop";
    // One that reaches the limit of a history loses text, never its mark.
    let long = "é".repeat(9000);
    let mark = "\n\n[The answer was cut off at the model's length limit.]";
    let cut = format!("{}{mark}", "é".repeat(8192 - mark.len()));
    for (text, reason, want) in [
        (long.as_str(), "MaxTokens", cut.as_str()),
        (
            "half",
            failed,
            "half\n\n[This turn ended with an error. The answer can be incomplete.]",
        ),
        (
            "half",
            "MaxTokens",
            "half\n\n[The answer was cut off at the model's length limit.]",
        ),
        ("half", "EndTurn", "half"),
        (
            "",
            failed,
            "sent, turn ended with an error and without a reply",
        ),
        ("", "EndTurn", "sent, turn ended without a reply"),
    ] {
        let mut l = lab_with(600_000, false, true).await?;
        let id = l.start["turn"].clone();
        let mut seq = 4;
        if !text.is_empty() {
            let said = json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}});
            event(&mut l.ws, seq, json!({"event":"update","update":said})).await?;
            seq += 1;
        }
        let end = json!({"event":"turn_ended","turn_id":id,"stop_reason":reason});
        event(&mut l.ws, seq, end).await?;
        let state = timeout(Duration::from_secs(5), async {
            loop {
                let state = history(&l.host, "n-a").await?["items"][0]["state"].clone();
                if state["tag"] == "delivered" || state["tag"] == "ended" {
                    return Ok::<_, anyhow::Error>(state);
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await??;
        let shown = state["reply"].as_str().or(state["reason"].as_str());
        assert_eq!(shown, Some(want), "{reason}: {state}");
        l.host.stop().await?;
    }
    Ok(())
}

/// With a kill before one of the steps. Nothing is sent before the press.
async fn recovers(at: usize) -> Result<()> {
    let (mut l, holds) = crashed().await?;
    let resume = change("resume", "again");
    refused(&l.host, &resume, "look at it with the provider first").await?;
    let page = history(&l.host, "n-a").await?;
    for n in [1, 2] {
        let state = &page["items"][n]["state"];
        assert_eq!(state["tag"], "held", "{page}");
        assert!(
            state["reason"]
                .as_str()
                .is_some_and(|r| r.contains("Resume")),
            "{page}"
        );
    }
    release(&l.host, &holds).await?;
    let page = wait_again(&l.host, "offered").await?;
    let row = listed(&l.host, "n-a").await?;
    assert_eq!(row["worker"]["state"], "available", "{row}");
    assert_eq!(row["worker"], page["summary"]["worker"]);
    assert_eq!(row["queued"], 2, "{row}");
    assert_eq!(page["summary"]["queued"], 2, "{page}");
    quiet(&mut l.ws).await?;
    let token = admin(&l.cfg, "issue", "session", "n-a").await?;
    let (status, body) = l
        .host
        .request(
            service::PATH,
            Some(&change("resume", "agent").to_string()),
            &format!("Authorization: Bearer {token}\r\n"),
        )
        .await?;
    assert_eq!(status, 409, "{body}");
    quiet(&mut l.ws).await?;
    let alive = vec![dead(&l.start)];
    kill(&mut l, at == 0, alive).await?;
    let receipt = soon(&l.host, &resume).await?;
    assert_eq!(api(&l.host, &resume).await?, receipt);
    let end = workers::next(&mut l.ws, "drain_crashed_worker").await?;
    assert_eq!(end["worker_epoch"], "w");
    let gone = vec![slept(&l.start, 5)];
    kill(&mut l, at == 1, gone.clone()).await?;
    if at != 1 {
        send(&mut l.ws, json!({"type":"snapshot","worker":gone[0]})).await?;
    }
    goes_on(&mut l).await?;
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn one_resume_ends_a_dead_worker_and_sends_what_waits_once() -> Result<()> {
    recovers(usize::MAX).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_stored_resume_survives_a_kill() -> Result<()> {
    for at in 0..2 {
        recovers(at).await.context(format!("kill {at}"))?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn trash_ends_a_dead_worker_and_restore_offers_resume() -> Result<()> {
    let (mut l, holds) = crashed().await?;
    soon(&l.host, &change("trash", "away")).await?;
    let end = workers::next(&mut l.ws, "drain_crashed_worker").await?;
    assert_eq!(end["worker_epoch"], "w");
    send(
        &mut l.ws,
        json!({"type":"snapshot","worker":slept(&l.start,5)}),
    )
    .await?;
    api(&l.host, &create("n-b")).await?;
    quiet(&mut l.ws).await?;
    release(&l.host, &holds).await?;
    let other = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(other["session"]["session_id"], "n-b");
    api(&l.host, &change("restore_shown", "back")).await?;
    wait_again(&l.host, "offered").await?;
    quiet(&mut l.ws).await?;
    l.host.stop().await
}

/// Only the release lets another session have the place, and the session that
/// gave it away waits for its person.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_dead_worker_gives_its_place_after_the_release() -> Result<()> {
    let (mut l, holds) = crashed().await?;
    api(&l.host, &create("n-b")).await?;
    quiet(&mut l.ws).await?;
    release(&l.host, &holds).await?;
    let end = workers::next(&mut l.ws, "drain_crashed_worker").await?;
    assert_eq!(end["session_id"], "n-a");
    send(
        &mut l.ws,
        json!({"type":"snapshot","worker":slept(&l.start,5)}),
    )
    .await?;
    let other = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(other["session"]["session_id"], "n-b");
    // The offer can come while the worker is still ending.
    let page = awaited(async {
        loop {
            let page = wait_again(&l.host, "offered").await?;
            if page["summary"]["worker"]["state"] == "ended" {
                return Ok::<_, anyhow::Error>(page);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    assert_eq!(
        page["queue"]["prompts"],
        json!(["second", "third"]),
        "{page}"
    );
    // The list is read beside the session. It may see an input that the session
    // is just taking, and then calls the worker ending until the notice of it.
    let (row, page) = timeout(Duration::from_secs(5), async {
        loop {
            let row = listed(&l.host, "n-a").await?;
            let page = wait_again(&l.host, "offered").await?;
            if row["worker"] == page["summary"]["worker"] {
                return anyhow::Ok((row, page));
            }
            assert_eq!(row["worker"]["state"], "ending", "{row}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("the list does not follow")??;
    assert_eq!(row["again"], "offered");
    assert_ne!(row["worker"]["state"], "available", "{row}");
    assert_eq!(row["queued"], 2, "{row}");
    assert_eq!(page["summary"]["queued"], 2, "{page}");
    assert!(listed(&l.host, "n-b").await?.get("worker").is_none());
    quiet(&mut l.ws).await?;
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn pause_mark_survives_restart_during_dead_worker_resume() -> Result<()> {
    let (mut l, holds) = crashed().await?;
    release(&l.host, &holds).await?;
    wait_again(&l.host, "offered").await?;
    let mut resume = change("resume", "again");
    resume["pause_mark"] = pausing::pause_mark(&l).await?;
    let receipt = soon(&l.host, &resume).await?;
    workers::next(&mut l.ws, "drain_crashed_worker").await?;
    api(&l.host, &pausing::pause("later", true)).await?;
    let gone = vec![slept(&l.start, 5)];
    kill(&mut l, true, gone).await?;
    assert_eq!(api(&l.host, &resume).await?, receipt);
    quiet(&mut l.ws).await?;
    // The ledger has both texts at once. The count follows when the actor has
    // taken the one that came while its worker was dead.
    awaited(async {
        loop {
            let h = history(&l.host, "n-a").await?;
            assert_eq!(h["summary"]["paused"], true, "{h}");
            let items = h["items"].as_array().context("items")?;
            for (item, text) in items.iter().zip(["hello", "second", "third"]) {
                assert_eq!(item["text"], text, "{h}");
            }
            assert_eq!(items.len(), 3, "{h}");
            for item in &items[1..] {
                let state = item["state"]["tag"].as_str();
                ensure!(matches!(state, Some("waiting" | "held")), "{h}");
            }
            if h["summary"]["queued"] == 2 {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("waiting for both texts in the queue")?;
    quiet(&mut l.ws).await?;
    // The Resume that the person pressed after this pause sends each of them once.
    let mut resume = change("resume", "resumed-later");
    resume["pause_mark"] = pausing::pause_mark(&l).await?;
    api(&l.host, &resume).await?;
    goes_on(&mut l).await?;
    l.host.stop().await
}
