use super::*;
use idle_recovery::*;
use trash::{again, older, refused, soon};

pub(super) fn pause(operation: &str, paused: bool) -> Value {
    json!({"tag":"pause","session":"n-a","operation":operation,"paused":paused})
}
fn now(operation: &str, prompt: &str) -> Value {
    json!({"tag":"send_now","session":"n-a","operation":operation,"prompt":prompt})
}
fn clear(operation: &str, expected: &[&str]) -> Value {
    json!({"tag":"clear","session":"n-a","operation":operation,"expected":expected})
}
/// The worker at this position outlives a kill of the service.
pub(super) async fn kill_host(l: &mut Lab, now: bool, seq: u64) -> Result<()> {
    let alive = vec![worker(&l.start, seq)];
    again(l, now, alive).await
}
async fn told(ws: &mut Socket, epoch: &str, seq: u64, body: Value) -> Result<()> {
    send(ws, json!({"type":"worker_event","session_id":"n-a","worker_epoch":epoch,"runtime_seq":seq,"event":body})).await
}
pub(super) async fn begins(ws: &mut Socket, epoch: &str, seq: u64, prompt: &Value) -> Result<()> {
    let id = &prompt["command_id"];
    told(
        ws,
        epoch,
        seq,
        json!({"event":"turn_started","command_id":id,"turn_id":id}),
    )
    .await
}
pub(super) async fn ends(ws: &mut Socket, epoch: &str, seq: u64, prompt: &Value) -> Result<()> {
    let id = &prompt["command_id"];
    told(
        ws,
        epoch,
        seq,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
    .await
}
pub(super) async fn sent(ws: &mut Socket, text: &str) -> Result<Value> {
    let prompt = workers::next(ws, "prompt").await?;
    assert_eq!(prompt["content"][0]["text"], text);
    Ok(prompt)
}
pub(super) async fn state(l: &Lab, prompt: &str) -> Result<Value> {
    let page = history(&l.host, "n-a").await?;
    let items = page["items"].as_array().context("items")?;
    Ok(items
        .iter()
        .find(|i| i["prompt"] == prompt)
        .with_context(|| page.to_string())?["state"]
        .clone())
}
pub(super) async fn running(l: &Lab, prompt: &str) -> Result<()> {
    timeout(Duration::from_secs(5), async {
        while state(l, prompt).await?["tag"] != "running" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(())
    })
    .await?
}
pub(super) async fn queue(l: &Lab) -> Result<Value> {
    Ok(history(&l.host, "n-a").await?["queue"]["prompts"].clone())
}
async fn paused(l: &Lab) -> Result<bool> {
    Ok(history(&l.host, "n-a").await?["summary"]["paused"] == true)
}

/// The queue waits, one prompt goes in spite of that, the rest goes later.
async fn holds(kill: usize) -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    api(&l.host, &more("second")).await?;
    api(&l.host, &more("third")).await?;
    api(&l.host, &pause("hold", true)).await?;
    kill_host(&mut l, kill == 0, 3).await?;
    api(&l.host, &pause("hold", true)).await?;
    refused(&l.host, &pause("hold", false), "operation conflict").await?;
    finish(&mut l).await?;
    quiet(&mut l.ws).await?;
    kill_host(&mut l, kill == 1, 4).await?;
    quiet(&mut l.ws).await?;
    assert!(paused(&l).await?);
    assert_eq!(
        state(&l, "second").await?["reason"]["reason"],
        "the queue is paused"
    );
    assert!(older(l.root())?.contains("paused queues before rollback for n-a"));
    // What a person adds waits as well.
    soon(&l.host, &more("fourth")).await?;
    quiet(&mut l.ws).await?;

    soon(&l.host, &now("go", "third")).await?;
    let prompt = sent(&mut l.ws, "third").await?;
    begins(&mut l.ws, "w", 5, &prompt).await?;
    running(&l, "third").await?;
    kill_host(&mut l, kill == 2, 5).await?;
    api(&l.host, &now("go", "third")).await?;
    // Behind the running turn, and still in spite of the pause.
    api(&l.host, &now("next", "fourth")).await?;
    assert_eq!(queue(&l).await?, json!(["fourth", "second"]));
    ends(&mut l.ws, "w", 6, &prompt).await?;
    let prompt = sent(&mut l.ws, "fourth").await?;
    begins(&mut l.ws, "w", 7, &prompt).await?;
    // Also cut the line with the final event still on the Machine.
    let lost_end = kill == 5;
    if !lost_end {
        ends(&mut l.ws, "w", 8, &prompt).await?;
    }
    quiet(&mut l.ws).await?;
    let restart = kill == 3 || lost_end;
    kill_host(&mut l, restart, 8).await?;
    if restart {
        // Quiet on the command line does not acknowledge worker events.
        // The real Machine supplies any missing suffix after reconnect.
        loop {
            let frame = read(&mut l.ws).await?;
            let f = &frame["frame"];
            ensure!(f["type"] != "core_command", "{f}");
            if f["type"] == "replay" {
                ensure!(f["session_id"] == "n-a" && f["worker_epoch"] == "w");
                let after = f["after_runtime_seq"].as_u64().context("replay cursor")?;
                ensure!(!lost_end || after < 8);
                ensure!((6..=8).contains(&after));
                if after < 7 {
                    begins(&mut l.ws, "w", 7, &prompt).await?;
                }
                if after < 8 {
                    ends(&mut l.ws, "w", 8, &prompt).await?;
                }
                break;
            }
        }
    }
    assert_eq!(queue(&l).await?, json!(["second"]));

    soon(&l.host, &pause("on", false)).await?;
    let prompt = sent(&mut l.ws, "second").await?;
    begins(&mut l.ws, "w", 9, &prompt).await?;
    running(&l, "second").await?;
    kill_host(&mut l, kill == 4, 9).await?;
    api(&l.host, &pause("on", false)).await?;
    ends(&mut l.ws, "w", 10, &prompt).await?;
    quiet(&mut l.ws).await?;
    assert!(!paused(&l).await?);
    assert_eq!(older(l.root())?, "");
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn pausing_holds_the_queue() -> Result<()> {
    holds(usize::MAX).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn pausing_survives_a_kill_at_each_step() -> Result<()> {
    for kill in 0..=5 {
        holds(kill).await.context(format!("kill {kill}"))?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn pausing_belongs_to_a_person_and_an_offer() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    api(&l.host, &more("second")).await?;
    let token = admin(&l.cfg, "issue", "session", "n-a").await?;
    for request in [
        pause("a", true),
        now("a", "second"),
        clear("a", &["second"]),
    ] {
        let (status, body) = l
            .host
            .request(
                service::PATH,
                Some(&request.to_string()),
                &format!("Authorization: Bearer {token}\r\n"),
            )
            .await?;
        ensure!(status != 200, "{request} {body}");
    }
    let mut settings: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    settings["queue_control"] = json!(false);
    fs::write(&l.cfg, settings.to_string())?;
    let alive = vec![worker(&l.start, 3)];
    again(&mut l, true, alive).await?;
    for request in [
        pause("b", true),
        now("b", "second"),
        clear("b", &["second"]),
    ] {
        refused(&l.host, &request, "not available").await?;
    }
    finish(&mut l).await?;
    sent(&mut l.ws, "second").await?;
    l.host.stop().await
}

/// A question of the running turn can still be answered.
#[tokio::test]
#[ignore = "staged Pack"]
async fn pausing_keeps_questions_open() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    api(&l.host, &more("second")).await?;
    api(&l.host, &pause("hold", true)).await?;
    told(&mut l.ws, "w", 4, json!({"event":"permission_request","request_id":"p","tool_call":{"title":"Run"},"options":[{"optionId":"yes"}]})).await?;
    let question = timeout(Duration::from_secs(5), async {
        loop {
            let state = state(&l, "first").await?;
            if state["approval"].is_object() {
                return Ok::<_, anyhow::Error>(state["approval"].clone());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await??;
    api(&l.host, &json!({"tag":"approve","session":"n-a","operation":"yes","epoch":question["epoch"],"sequence":question["sequence"],"request":question["request"],"option":"yes"})).await?;
    workers::next(&mut l.ws, "permission").await?;
    l.host.stop().await
}

/// A stopped queue keeps waiting behind the one prompt a person sends.
#[tokio::test]
#[ignore = "staged Pack"]
async fn pausing_after_a_stop() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    api(&l.host, &more("second")).await?;
    api(&l.host, &more("third")).await?;
    soon(
        &l.host,
        &json!({"tag":"stop","session":"n-a","operation":"halt","prompt":"first"}),
    )
    .await?;
    refused(&l.host, &now("early", "third"), "previous turn").await?;
    workers::next(&mut l.ws, "cancel_turn").await?;
    finish(&mut l).await?;
    soon(&l.host, &now("go", "third")).await?;
    let prompt = sent(&mut l.ws, "third").await?;
    begins(&mut l.ws, "w", 5, &prompt).await?;
    ends(&mut l.ws, "w", 6, &prompt).await?;
    quiet(&mut l.ws).await?;
    assert!(paused(&l).await?);
    // A plain Resume says the same as continuing the queue.
    soon(
        &l.host,
        &json!({"tag":"resume","session":"n-a","operation":"on"}),
    )
    .await?;
    sent(&mut l.ws, "second").await?;
    assert!(!paused(&l).await?);
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn clearing_keeps_every_text() -> Result<()> {
    for kill in [false, true] {
        let mut l = lab_with(600_000, false, true).await?;
        api(&l.host, &more("second")).await?;
        api(&l.host, &more("third")).await?;
        refused(&l.host, &clear("c", &["second"]), "queue changed").await?;
        api(&l.host, &clear("d", &["second", "third"])).await?;
        kill_host(&mut l, kill, 3).await?;
        api(&l.host, &clear("d", &["second", "third"])).await?;
        refused(&l.host, &clear("d", &["second"]), "operation conflict").await?;
        assert_eq!(queue(&l).await?, json!([]));
        for prompt in ["second", "third"] {
            let state = state(&l, prompt).await?;
            assert_eq!(state["reason"], "Removed from the queue by a person.");
        }
        finish(&mut l).await?;
        quiet(&mut l.ws).await?;
        soon(&l.host, &more("fourth")).await?;
        sent(&mut l.ws, "fourth").await?;
        l.host.stop().await?;
    }
    Ok(())
}

/// What the pause held has left the queue. After it the next prompt goes.
#[tokio::test]
#[ignore = "staged Pack"]
async fn an_emptied_pause_holds_nothing_back() -> Result<()> {
    for (rests, cleared) in [(false, true), (false, false), (true, true), (true, false)] {
        let mut l = lab_with(if rests { 100 } else { 600_000 }, false, true).await?;
        if rests {
            finish(&mut l).await?;
            workers::next(&mut l.ws, "hibernate_session").await?;
            send(
                &mut l.ws,
                json!({"type":"snapshot","worker":slept(&l.start,4)}),
            )
            .await?;
        }
        soon(&l.host, &pause("hold", true)).await?;
        soon(&l.host, &more("second")).await?;
        if !rests {
            finish(&mut l).await?;
        }
        quiet(&mut l.ws).await?;
        let empty = if cleared {
            clear("c", &["second"])
        } else {
            json!({"tag":"withdraw","session":"n-a","operation":"c","prompt":"second"})
        };
        soon(&l.host, &empty).await?;
        soon(&l.host, &pause("on", false)).await?;
        quiet(&mut l.ws).await?;
        soon(&l.host, &more("third")).await?;
        if rests {
            let start = workers::next(&mut l.ws, "ensure_session").await?;
            let prompt = workers::ready(&mut l.ws, &start, "w2").await?;
            assert_eq!(prompt["content"][0]["text"], "third");
        } else {
            sent(&mut l.ws, "third").await?;
        }
        l.host.stop().await?;
    }
    Ok(())
}

/// The worker is gone. The chosen prompt starts it, the others still wait.
#[tokio::test]
#[ignore = "staged Pack"]
async fn sending_now_starts_the_worker() -> Result<()> {
    for kill in 0..3 {
        let mut l = lab_with(100, false, true).await?;
        finish(&mut l).await?;
        workers::next(&mut l.ws, "hibernate_session").await?;
        send(
            &mut l.ws,
            json!({"type":"snapshot","worker":slept(&l.start,4)}),
        )
        .await?;
        soon(&l.host, &pause("hold", true)).await?;
        soon(&l.host, &more("second")).await?;
        soon(&l.host, &more("third")).await?;
        quiet(&mut l.ws).await?;
        let gone = vec![slept(&l.start, 4)];
        again(&mut l, kill == 1, gone).await?;
        quiet(&mut l.ws).await?;
        soon(&l.host, &now("go", "third")).await?;
        let start = workers::next(&mut l.ws, "ensure_session").await?;
        if kill == 2 {
            let mut started = worker(&start, 0);
            started["worker_epoch"] = json!("w2");
            started["generation"] = start["session"]["generation"].clone();
            again(&mut l, true, vec![started]).await?;
        }
        let prompt = workers::ready(&mut l.ws, &start, "w2").await?;
        assert_eq!(prompt["content"][0]["text"], "third");
        api(&l.host, &now("go", "third")).await?;
        refused(&l.host, &now("go", "second"), "operation conflict").await?;
        begins(&mut l.ws, "w2", 2, &prompt).await?;
        ends(&mut l.ws, "w2", 3, &prompt).await?;
        quiet(&mut l.ws).await?;
        assert_eq!(queue(&l).await?, json!(["second"]));
        soon(&l.host, &pause("on", false)).await?;
        sent(&mut l.ws, "second").await?;
        l.host.stop().await?;
    }
    Ok(())
}

/// Paused before the worker answers, so its first prompt waits too.
#[tokio::test]
#[ignore = "staged Pack"]
async fn pausing_holds_the_first_prompt() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path(), None, 1)?;
    let mut settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    settings["queue_control"] = json!(true);
    fs::write(&cfg, settings.to_string())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    api(&host, &create("n-a")).await?;
    api(&host, &pause("hold", true)).await?;
    let mut ws = line(&host, &key, &enc, vec![]).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    let mut w = snapshot(&start);
    w["generation"] = start["session"]["generation"].clone();
    send(&mut ws, json!({"type":"snapshot","worker":w})).await?;
    told(&mut ws, "w", 1, json!({"event":"status","state":"running"})).await?;
    quiet(&mut ws).await?;
    soon(&host, &pause("on", false)).await?;
    sent(&mut ws, "hello").await?;
    host.stop().await
}

/// The worker takes longer to start than the person needs to pause and to
/// release. Each decision counts, whatever the start is doing.
#[tokio::test]
#[ignore = "staged Pack"]
async fn pausing_and_releasing_while_the_worker_starts() -> Result<()> {
    for (paused_late, released_early) in [(false, true), (true, true), (true, false)] {
        let case = format!("paused late {paused_late}, released early {released_early}");
        let root = tempfile::tempdir()?;
        let cfg = config(root.path(), None, 1)?;
        let mut settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
        settings["queue_control"] = json!(true);
        fs::write(&cfg, settings.to_string())?;
        let host = Process::start(&cfg).await?;
        let (key, enc) = enroll(&host, root.path()).await?;
        api(&host, &create("n-a")).await?;
        if !paused_late {
            api(&host, &pause("hold", true)).await?;
        }
        let mut ws = line(&host, &key, &enc, vec![]).await?;
        let start = workers::next(&mut ws, "ensure_session").await?;
        // The start has left and the worker has not answered yet.
        let ledger = rusqlite::Connection::open(root.path().join("ledger/ledger.sqlite"))?;
        timeout(Duration::from_secs(20), async {
            loop {
                let phase: String = ledger.query_row(
                    "SELECT json_extract(CAST(body AS TEXT),'$.proposal.state') ->> '$.cursor.phase'
                     FROM log WHERE actor='session:n-a' ORDER BY revision DESC LIMIT 1",
                    [],
                    |r| r.get(0),
                )?;
                if phase == "uncertain" {
                    return Ok::<_, anyhow::Error>(());
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .context("the start did not leave")??;
        if paused_late {
            soon(&host, &pause("hold", true)).await?;
        }
        if released_early {
            soon(&host, &pause("on", false)).await?;
        }
        let mut w = snapshot(&start);
        w["generation"] = start["session"]["generation"].clone();
        send(&mut ws, json!({"type":"snapshot","worker":w})).await?;
        told(&mut ws, "w", 1, json!({"event":"status","state":"running"})).await?;
        if !released_early {
            quiet(&mut ws).await.context(case.clone())?;
            soon(&host, &pause("on", false)).await?;
        }
        sent(&mut ws, "hello").await.context(case)?;
        host.stop().await?;
    }
    Ok(())
}

fn first(operation: &str) -> Value {
    json!({"tag":"prompt","session":"n-a","operation":operation,"text":operation,"front":true})
}

/// Before the waiting prompts, behind the running turn, and held by a pause.
#[tokio::test]
#[ignore = "staged Pack"]
async fn sending_first_changes_only_the_order() -> Result<()> {
    for kill in 0..3 {
        let mut l = lab_with(600_000, false, true).await?;
        api(&l.host, &more("second")).await?;
        api(&l.host, &first("third")).await?;
        kill_host(&mut l, kill == 1, 3).await?;
        api(&l.host, &first("third")).await?;
        refused(&l.host, &more("third"), "operation conflict").await?;
        assert_eq!(queue(&l).await?, json!(["third", "second"]));
        api(&l.host, &pause("hold", true)).await?;
        finish(&mut l).await?;
        quiet(&mut l.ws).await?;
        soon(&l.host, &first("fourth")).await?;
        quiet(&mut l.ws).await?;
        kill_host(&mut l, kill == 2, 4).await?;
        assert_eq!(queue(&l).await?, json!(["fourth", "third", "second"]));
        soon(&l.host, &pause("on", false)).await?;
        for (seq, text) in [(5, "fourth"), (7, "third"), (9, "second")] {
            let prompt = sent(&mut l.ws, text).await?;
            begins(&mut l.ws, "w", seq, &prompt).await?;
            ends(&mut l.ws, "w", seq + 1, &prompt).await?;
        }
        quiet(&mut l.ws).await?;
        // Nothing waits, so it goes at once.
        soon(&l.host, &first("fifth")).await?;
        sent(&mut l.ws, "fifth").await?;
        l.host.stop().await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn sending_first_belongs_to_a_person_and_an_offer() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    let token = admin(&l.cfg, "issue", "session", "n-a").await?;
    let (status, body) = l
        .host
        .request(
            service::PATH,
            Some(&first("a").to_string()),
            &format!("Authorization: Bearer {token}\r\n"),
        )
        .await?;
    ensure!(status != 200, "{body}");
    let mut settings: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    settings["send_first"] = json!(false);
    fs::write(&l.cfg, settings.to_string())?;
    kill_host(&mut l, true, 3).await?;
    refused(&l.host, &first("a"), "not available").await?;
    l.host.stop().await
}

async fn lease(l: &Lab, action: &str, id: &str, token: &str, owner: &str) -> Result<u16> {
    let body =
        json!({"session":"n-a","editing":{"id":id,"token":token},"owner":owner,"action":action});
    Ok(l.host
        .request(
            "/v1/queue/lease",
            Some(&body.to_string()),
            &format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n"),
        )
        .await?
        .0)
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn editing_lease_holds_automatic_drain_without_pausing() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    running(&l, "first").await?;
    api(&l.host, &more("second")).await?;
    api(&l.host, &more("third")).await?;
    assert_eq!(lease(&l, "acquire", "first", "a", "one").await?, 409);
    assert_eq!(lease(&l, "acquire", "third", "a", "one").await?, 204);
    assert_eq!(lease(&l, "acquire", "third", "b", "two").await?, 204);
    assert_eq!(lease(&l, "release", "third", "a", "one").await?, 204);
    assert_eq!(lease(&l, "renew", "third", "a", "one").await?, 409);
    assert_eq!(lease(&l, "renew", "third", "b", "two").await?, 204);
    finish(&mut l).await?;
    quiet(&mut l.ws).await?;
    assert!(!paused(&l).await?);
    assert_eq!(queue(&l).await?, json!(["second", "third"]));
    let page = api_reading(
        &l.host,
        &json!({"tag":"history","session":"n-a"}),
        "queue_lease",
    )
    .await?;
    assert_eq!(page["queue"]["editing"], json!({"id":"third","token":"b"}));
    assert!(history(&l.host, "n-a").await?["queue"]["editing"].is_null());
    assert_eq!(lease(&l, "release", "third", "b", "two").await?, 204);
    sent(&mut l.ws, "second").await?;
    quiet(&mut l.ws).await?;
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn editing_lease_is_independent_of_pause_and_replacement() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    running(&l, "first").await?;
    api(&l.host, &more("second")).await?;
    api(&l.host, &pause("pause", true)).await?;
    assert_eq!(lease(&l, "acquire", "second", "a", "one").await?, 204);
    finish(&mut l).await?;
    quiet(&mut l.ws).await?;
    soon(&l.host, &pause("unpause", false)).await?;
    assert!(!paused(&l).await?);
    quiet(&mut l.ws).await?;
    api(&l.host,&json!({"tag":"replace","operation":"save","session":"n-a","prompt":"second","text":"edited"})).await?;
    assert_eq!(lease(&l, "release", "second", "a", "one").await?, 204);
    sent(&mut l.ws, "edited").await?;
    quiet(&mut l.ws).await?;
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn editing_lease_release_never_releases_stop() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    running(&l, "first").await?;
    api(&l.host, &more("second")).await?;
    assert_eq!(lease(&l, "acquire", "second", "a", "one").await?, 204);
    soon(
        &l.host,
        &json!({"tag":"stop","session":"n-a","operation":"halt","prompt":"first"}),
    )
    .await?;
    workers::next(&mut l.ws, "cancel_turn").await?;
    finish(&mut l).await?;
    quiet(&mut l.ws).await?;
    assert_eq!(lease(&l, "release", "second", "a", "one").await?, 204);
    quiet(&mut l.ws).await?;
    // The first list paints before the session's detailed history arrives.
    let list = api_reading(&l.host, &json!({"tag":"list"}), "paused").await?;
    assert_eq!(list["sessions"][0]["paused"], true);
    assert!(!paused(&l).await?);
    assert_eq!(
        history(&l.host, "n-a").await?["stopped_queue"]["prompts"],
        json!(["second"])
    );
    l.host.stop().await
}

/// The installed client sends headerless commands. The next client also
/// fences its requests across restores, even with the same valid cookie.
#[tokio::test]
#[ignore = "staged Pack"]
async fn dp_socket_cuts_close_and_restart() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let stale = format!("{headers}Matrix-Ledger: previous\r\n");
    let (status, body) = l
        .host
        .request(service::PATH, Some(&more("before").to_string()), &stale)
        .await?;
    ensure!(
        status == 409 && body.contains("restored, check first"),
        "{status} {body}"
    );
    let mut seed = 14851_u64;
    let mut draw = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        seed >> 32
    };
    let mut expected = std::collections::BTreeSet::new();
    for round in 0..3 {
        let mut requests = tokio::task::JoinSet::new();
        for n in 0..5 {
            let op = format!("cut{round}-{n}");
            for copy in 0..4 {
                let body = if copy == 0 && n != 0 || n == 1 {
                    json!({"tag":"close","session":"n-a","operation":op})
                } else {
                    more(&op)
                }
                .to_string();
                let delay = draw() % 30;
                let cut = draw() % 3;
                let packet = format!(
                    "POST {} HTTP/1.1\r\nHost: {NAME}\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    service::PATH,
                    body.len()
                );
                let addr = l.host.addr;
                requests.spawn(async move {
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                    let mut stream = TcpStream::connect(addr).await?;
                    if cut == 0 && copy > 1 {
                        stream
                            .write_all(&packet.as_bytes()[..packet.len() - 1])
                            .await?;
                    } else {
                        stream.write_all(packet.as_bytes()).await?;
                        // Keep both controls connected through commit. A competing
                        // 409 alone cannot prove the disconnected writer committed.
                        if n < 2 || cut == 1 || copy == 0 {
                            let mut response = String::new();
                            timeout(Duration::from_secs(5), stream.read_to_string(&mut response))
                                .await??;
                            ensure!(
                                response.starts_with("HTTP/1.1 200")
                                    || response.starts_with("HTTP/1.1 409"),
                                "{response}"
                            );
                            ensure!(response.to_ascii_lowercase().contains("matrix-ledger:"));
                            if response.starts_with("HTTP/1.1 200") {
                                let (_, payload) =
                                    response.split_once("\r\n\r\n").context("body")?;
                                let receipt: Value = serde_json::from_str(payload)?;
                                ensure!(receipt["operation"] == format!("cut{round}-{n}"));
                                return anyhow::Ok(Some((n, receipt)));
                            }
                        }
                    }
                    anyhow::Ok(None)
                });
            }
        }
        let mut confirmed = Vec::new();
        while let Some(result) = requests.join_next().await {
            confirmed.extend(result??);
        }
        for control in 0..2 {
            ensure!(confirmed.iter().any(|(n, _)| *n == control));
        }
        kill_host(&mut l, true, 3).await?;
        for n in 0..5 {
            let op = format!("cut{round}-{n}");
            let seal = json!({"tag":"close","session":"n-a","operation":op});
            let outcome = api(&l.host, &seal).await?;
            ensure!(api(&l.host, &seal).await? == outcome);
            for (_, receipt) in confirmed.iter().filter(|(key, _)| *key == n) {
                ensure!(receipt["tag"] == outcome["tag"], "{receipt} -> {outcome}");
            }
            if outcome["tag"] == "closed" {
                ensure!(n != 0);
                refused(&l.host, &more(&op), "operation closed").await?;
            } else {
                ensure!(n != 1 && outcome["tag"] == "accepted");
                ensure!(api(&l.host, &more(&op)).await?["tag"] == "accepted");
                expected.insert(op);
            }
        }
        let order = queue(&l).await?;
        let rows = order.as_array().context("queue")?;
        ensure!(
            rows.len() == expected.len()
                && expected.iter().all(|id| rows.iter().any(|row| row == id)),
            "{order} {expected:?}"
        );
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn page_pause_supersedes_busy_resume() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    running(&l, "first").await?;
    api(&l.host, &more("second")).await?;
    api(&l.host, &pause("p1", true)).await?;
    finish(&mut l).await?;
    quiet(&mut l.ws).await?;
    let page = tokio::process::Command::new("bun")
        .arg("../../gui/fixture/pausePage.ts")
        .arg(l.host.addr.to_string())
        .kill_on_drop(true)
        .status()
        .await?;
    assert!(page.success());
    assert!(paused(&l).await?);
    quiet(&mut l.ws).await?;
    soon(&l.host, &pause("fresh", false)).await?;
    sent(&mut l.ws, "second").await?;
    l.host.stop().await
}

pub(super) async fn pause_mark(l: &Lab) -> Result<Value> {
    let page = api_reading(
        &l.host,
        &json!({"tag":"history","session":"n-a"}),
        "paused,pause_mark",
    )
    .await?;
    let mark = page["pause_mark"].clone();
    assert_eq!(mark.as_str().map(str::len), Some(64));
    Ok(mark)
}

fn marked(mut command: Value, mark: &Value) -> Value {
    command["pause_mark"] = mark.clone();
    command
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn pause_mark_direct_and_actor_release_only_the_seen_pause() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    running(&l, "first").await?;
    api(&l.host, &more("second")).await?;
    let before = pause_mark(&l).await?;
    let first = pause("p1", true);
    let receipt = api(&l.host, &first).await?;
    let original = pause_mark(&l).await?;
    assert_ne!(original, before);
    assert!(history(&l.host, "n-a").await?.get("pause_mark").is_none());
    let release = marked(pause("direct", false), &original);
    let released = api(&l.host, &release).await?;
    api(&l.host, &pause("p2", true)).await?;
    let newer = pause_mark(&l).await?;
    assert_ne!(original, newer);
    assert_eq!(api(&l.host, &first).await?, receipt);
    assert_reply_mark(&l, &first, &original).await?;
    assert_eq!(api(&l.host, &release).await?, released);
    assert_eq!(pause_mark(&l).await?, newer);
    refused(
        &l.host,
        &marked(pause("late", false), &original),
        "paused again",
    )
    .await?;
    assert!(paused(&l).await?);
    finish(&mut l).await?;
    quiet(&mut l.ws).await?;
    api(&l.host, &pause("p3", true)).await?;
    let current = pause_mark(&l).await?;
    assert_ne!(current, newer);
    kill_host(&mut l, true, 4).await?;
    assert_eq!(pause_mark(&l).await?, current);
    refused(
        &l.host,
        &marked(pause("old", false), &newer),
        "paused again",
    )
    .await?;
    assert!(paused(&l).await?);
    quiet(&mut l.ws).await?;
    let fresh = marked(pause("fresh", false), &current);
    let receipt = soon(&l.host, &fresh).await?;
    sent(&mut l.ws, "second").await?;
    assert_eq!(api(&l.host, &fresh).await?, receipt);
    refused(&l.host, &marked(fresh, &newer), "operation conflict").await?;
    quiet(&mut l.ws).await?;
    check_previous(l).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn pause_mark_full_stop_and_later_pause_both_fence_resume() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    running(&l, "first").await?;
    api(&l.host, &more("second")).await?;
    let before = pause_mark(&l).await?;
    let stop = json!({"tag":"stop","session":"n-a","operation":"halt","prompt":"first"});
    soon(&l.host, &stop).await?;
    workers::next(&mut l.ws, "cancel_turn").await?;
    finish(&mut l).await?;
    quiet(&mut l.ws).await?;
    let stopped = pause_mark(&l).await?;
    assert_ne!(stopped, before);
    let resume = |op| json!({"tag":"resume","session":"n-a","operation":op});
    refused(&l.host, &marked(resume("before"), &before), "paused again").await?;
    api(&l.host, &pause("p2", true)).await?;
    let current = pause_mark(&l).await?;
    assert_ne!(stopped, current);
    assert_reply_mark(&l, &stop, &stopped).await?;
    assert_eq!(pause_mark(&l).await?, current);
    refused(&l.host, &marked(resume("stale"), &stopped), "paused again").await?;
    assert!(paused(&l).await?);
    quiet(&mut l.ws).await?;
    soon(&l.host, &marked(resume("now"), &current)).await?;
    sent(&mut l.ws, "second").await?;
    check_previous(l).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn pause_mark_is_checked_inside_the_actor_commit() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    running(&l, "first").await?;
    api(&l.host, &more("second")).await?;
    api(&l.host, &pause("hold", true)).await?;
    finish(&mut l).await?;
    quiet(&mut l.ws).await?;
    let mark = pause_mark(&l).await?;
    let release = marked(pause("late", false), &mark);
    // Change only the witness after admission in this disposable fixture.
    // Rejecting at the door alone would commit the prompt and the receipt.
    let db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
    db.execute_batch(
        "CREATE TRIGGER test_new_hold AFTER INSERT ON service_ops
         WHEN new.id='command:unpause/late' BEGIN
         INSERT INTO service_reviews SELECT session,'later',input_id,principal FROM service_reviews WHERE session=new.session AND operation='hold';
         END;",
    )?;
    refused(&l.host, &release, "paused again").await?;
    db.execute_batch("DROP TRIGGER test_new_hold")?;
    assert_eq!(pause_mark(&l).await?, mark);
    assert!(paused(&l).await?);
    quiet(&mut l.ws).await?;
    soon(&l.host, &release).await?;
    sent(&mut l.ws, "second").await?;
    l.host.stop().await
}

/// "Send & pause": the text goes only into the paused queue. Another device
/// that resumes in between turns the text away, also at the last moment.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_text_for_a_paused_queue_never_enters_a_resumed_one() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    running(&l, "first").await?;
    let held = |id: &str| {
        let mut prompt = more(id);
        prompt["held"] = json!(true);
        prompt
    };
    api(&l.host, &pause("p1", true)).await?;
    api(&l.host, &pause("elsewhere", false)).await?;
    refused(&l.host, &held("text"), "queue was resumed").await?;
    api(&l.host, &pause("p2", true)).await?;
    let db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
    db.execute_batch(
        "CREATE TRIGGER test_resumed AFTER INSERT ON service_ops
         WHEN new.id='command:text' BEGIN DELETE FROM service_paused; END;",
    )?;
    refused(&l.host, &held("text"), "queue was resumed").await?;
    db.execute_batch("DROP TRIGGER test_resumed")?;
    assert_eq!(queue(&l).await?, json!([]));
    finish(&mut l).await?;
    let receipt = soon(&l.host, &held("text")).await?;
    quiet(&mut l.ws).await?;
    assert_eq!(queue(&l).await?, json!(["text"]));
    soon(&l.host, &pause("on", false)).await?;
    sent(&mut l.ws, "text").await?;
    // A lost answer is asked for again. That is no second text.
    assert_eq!(api(&l.host, &held("text")).await?, receipt);
    l.host.stop().await
}

/// A text written without a network arrives after a Stop on another device.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_later_stop_or_pause_holds_a_late_text() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    running(&l, "first").await?;
    let seen = pause_mark(&l).await?;
    let stop = json!({"tag":"stop","session":"n-a","operation":"halt","prompt":"first"});
    soon(&l.host, &stop).await?;
    workers::next(&mut l.ws, "cancel_turn").await?;
    finish(&mut l).await?;
    quiet(&mut l.ws).await?;
    let stopped = pause_mark(&l).await?;
    // A Pause at the last moment changes the decision. Ask again, same number.
    let db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
    db.execute_batch(
        "CREATE TRIGGER test_hold AFTER INSERT ON service_ops
         WHEN new.id='command:late' BEGIN INSERT INTO service_paused VALUES('n-a',1,NULL); END;",
    )?;
    refused(&l.host, &marked(more("late"), &seen), "").await?;
    db.execute_batch("DROP TRIGGER test_hold")?;
    let receipt = soon(&l.host, &marked(more("late"), &seen)).await?;
    quiet(&mut l.ws).await?;
    assert_eq!(queue(&l).await?, json!(["late"]));
    assert!(paused(&l).await?);
    assert_eq!(pause_mark(&l).await?, stopped);
    kill_host(&mut l, true, 4).await?;
    quiet(&mut l.ws).await?;
    assert_eq!(api(&l.host, &marked(more("late"), &seen)).await?, receipt);
    soon(&l.host, &marked(pause("on", false), &stopped)).await?;
    let prompt = sent(&mut l.ws, "late").await?;
    begins(&mut l.ws, "w", 5, &prompt).await?;
    ends(&mut l.ws, "w", 6, &prompt).await?;
    quiet(&mut l.ws).await?;
    // Somebody went on meanwhile, so the hold no longer stands.
    soon(&l.host, &marked(more("after"), &seen)).await?;
    let prompt = sent(&mut l.ws, "after").await?;
    begins(&mut l.ws, "w", 7, &prompt).await?;
    running(&l, "after").await?;
    let stop = json!({"tag":"stop","session":"n-a","operation":"halt2","prompt":"after"});
    soon(&l.host, &stop).await?;
    workers::next(&mut l.ws, "cancel_turn").await?;
    ends(&mut l.ws, "w", 8, &prompt).await?;
    quiet(&mut l.ws).await?;
    // Whoever saw the Stop and still sends means to go on, also when they
    // pressed it themselves and its answer never came.
    let mut own = marked(more("knowing"), &seen);
    own["own_holds"] = json!(["halt", "halt2"]);
    soon(&l.host, &own).await?;
    let prompt = sent(&mut l.ws, "knowing").await?;
    begins(&mut l.ws, "w", 9, &prompt).await?;
    running(&l, "knowing").await?;
    // Another device stops after the own one. The own one says nothing of it.
    let stop = json!({"tag":"stop","session":"n-a","operation":"other","prompt":"knowing"});
    soon(&l.host, &stop).await?;
    workers::next(&mut l.ws, "cancel_turn").await?;
    ends(&mut l.ws, "w", 10, &prompt).await?;
    quiet(&mut l.ws).await?;
    let mut own = marked(more("unseen"), &seen);
    own["own_holds"] = json!(["halt", "halt2"]);
    // The Stop is read with a Pause that came and went. It stays the known one.
    let read = pause_mark(&l).await?;
    api(&l.host, &pause("gone", true)).await?;
    soon(&l.host, &pause("back", false)).await?;
    assert_ne!(pause_mark(&l).await?, read);
    soon(&l.host, &own).await?;
    quiet(&mut l.ws).await?;
    assert_eq!(queue(&l).await?, json!(["unseen"]));
    // A Pause arrives between the decision and the write. Decide again.
    let known = marked(more("again"), &pause_mark(&l).await?);
    db.execute_batch(
        "CREATE TRIGGER test_pause AFTER INSERT ON service_ops
         WHEN new.id='command:again' BEGIN
         INSERT INTO service_reviews SELECT session,'between',input_id,principal
         FROM service_reviews WHERE session='n-a' AND operation='gone';
         END;",
    )?;
    refused(&l.host, &known, "session busy, retry with the same").await?;
    db.execute_batch("DROP TRIGGER test_pause")?;
    assert_eq!(queue(&l).await?, json!(["unseen"]));
    soon(&l.host, &known).await?;
    assert_eq!(queue(&l).await?, json!(["unseen", "again"]));
    l.host.stop().await
}

/// Random presses of one person on two devices, through the real page
/// adapter and its journal. The fixture holds the table of what must happen.
#[tokio::test]
#[ignore = "staged Pack"]
async fn the_order_of_presses_holds_for_every_text() -> Result<()> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let mut l = lab_with(600_000, false, true).await?;
    running(&l, "first").await?;
    let mut page = tokio::process::Command::new("bun")
        .arg("../../gui/fixture/press-order.ts")
        .arg(l.host.addr.to_string())
        .arg(std::env::var("PRESS_SEEDS").unwrap_or("1-8".into()))
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut lines = BufReader::new(page.stdout.take().context("stdout")?).lines();
    let mut seq = 4;
    let mut current = Some(json!({"command_id":l.start["turn"]}));
    let mut beat = tokio::time::interval(Duration::from_secs(5));
    loop {
        tokio::select! {
            // A queue that stays paused for long is no silent machine.
            _ = beat.tick() => {
                let msg = json!({"type":"heartbeat","sent_at_ms":Time.now().day_ms});
                l.ws.send(Message::Text(msg.to_string().into())).await?;
            }
            line = lines.next_line() => match line?.as_deref() {
                Some("end") => {
                    let prompt = current.take().context("nothing runs")?;
                    ends(&mut l.ws, "w", seq, &prompt).await?;
                    seq += 1;
                }
                Some(line) => println!("{line}"),
                None => break,
            },
            frame = l.ws.next() => {
                let frame: Value = serde_json::from_str(frame.context("closed")??.to_text()?)?;
                if frame["frame"]["type"] != "core_command" {
                    continue;
                }
                let command = frame["frame"]["command"].clone();
                match command["command"].as_str() {
                    Some("prompt") => {
                        assert!(current.is_none(), "two turns at once");
                        begins(&mut l.ws, "w", seq, &command).await?;
                        current = Some(command);
                    }
                    Some("cancel_turn") => {
                        let prompt = current.take().context("nothing runs")?;
                        ends(&mut l.ws, "w", seq, &prompt).await?;
                    }
                    other => anyhow::bail!("{other:?}"),
                }
                seq += 1;
            }
        }
    }
    ensure!(
        page.wait().await?.success(),
        "see the table in press-order.ts"
    );
    l.host.stop().await
}

// Exercise each installed predecessor against exactly the same stopped fixture.
async fn check_previous(mut l: Lab) -> Result<()> {
    let Some(path) = std::env::var_os("PAUSE_RETURN_BINARIES") else {
        return l.host.stop().await;
    };
    l.host.child.kill().await?;
    for (old, new) in [
        ("witness", "generation"),
        ("witness.lock", "generation.lock"),
    ] {
        fs::copy(l.root().join(old), l.root().join(new))?;
    }
    fs::copy(&l.cfg, l.root().join("config"))?;
    for binary in std::env::split_paths(&path) {
        let check = Command::new(&binary)
            .arg("--check-return")
            .arg(l.root())
            .output()?;
        eprintln!(
            "{binary:?} {:?} {}",
            check.status,
            String::from_utf8_lossy(&check.stderr)
        );
        ensure!(check.status.success(), "older reader refused pause ledger");
    }
    Ok(())
}

async fn assert_reply_mark(l: &Lab, command: &Value, expected: &Value) -> Result<()> {
    let mut stream = TcpStream::connect(l.host.addr).await?;
    let body = command.to_string();
    let request = format!(
        "POST {} HTTP/1.1\r\nHost: {NAME}\r\nOrigin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\nMatrix-Reads: pause_mark,order\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        service::PATH,
        body.len()
    );
    stream.write_all(request.as_bytes()).await?;
    let mut text = String::new();
    timeout(Duration::from_secs(5), stream.read_to_string(&mut text)).await??;
    let (headers, _) = text.split_once("\r\n\r\n").context("HTTP")?;
    assert!(
        headers
            .lines()
            .any(|h| h == format!("matrix-pause-mark: {}", expected.as_str().unwrap())),
        "{headers}"
    );
    // A page knows by this number which later state has the command in it.
    ensure!(headers.contains("\r\nmatrix-order: "), "{headers}");
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn pause_mark_second_tab_waits_for_the_cut_hold() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    running(&l, "first").await?;
    api(&l.host, &more("second")).await?;
    api(&l.host, &pause("p1", true)).await?;
    finish(&mut l).await?;
    quiet(&mut l.ws).await?;
    let page = tokio::process::Command::new("bun")
        .arg("../../gui/fixture/hold-order.ts")
        .arg(l.host.addr.to_string())
        .kill_on_drop(true)
        .status();
    assert!(timeout(Duration::from_secs(15), page).await??.success());
    sent(&mut l.ws, "second").await?;
    assert!(!paused(&l).await?);
    quiet(&mut l.ws).await?;
    l.host.stop().await
}
