//! After a crash, or a Machine that came back without its worker, the next
//! message of a person goes on. No prompt is ever written twice.
use super::*;
use idle_recovery::*;
use std::collections::BTreeMap;
use trash::{again as kill, change, refused, soon};

/// As the page reads it.
async fn history(host: &Process, session: &str) -> Result<Value> {
    api_reading(host, &json!({"tag":"history","session":session}), "cut").await
}

/// The Machine's side: what it was told, over every line and service process.
struct Run {
    l: Lab,
    prompts: BTreeMap<String, usize>,
    /// The start and the build of the newest worker.
    start: Value,
    build: Value,
}

impl Run {
    async fn new(l: Lab) -> Self {
        Self {
            start: l.start.clone(),
            l,
            prompts: BTreeMap::from([("hello".into(), 1)]),
            build: json!("build"),
        }
    }
    /// The next command. It must be this one.
    async fn told(&mut self, kind: &str) -> Result<Value> {
        for _ in 0..40 {
            let heard = frames(&mut self.l.ws, 250).await?;
            heard.iter().for_each(|c| self.count(c));
            ensure!(heard.len() < 2, "expected only {kind}: {heard:?}");
            if let Some(c) = heard.into_iter().next() {
                ensure!(c["command"] == kind, "expected {kind}: {c}");
                return Ok(c);
            }
        }
        anyhow::bail!("no {kind}: {}", history(&self.l.host, "n-a").await?)
    }
    fn count(&mut self, c: &Value) {
        if c["command"] == "prompt" {
            let text = c["content"][0]["text"].as_str().unwrap_or_default();
            *self.prompts.entry(text.into()).or_default() += 1;
        }
    }
    async fn say(&mut self, worker: &str, seq: u64, body: Value) -> Result<()> {
        send(&mut self.l.ws, json!({"type":"worker_event","session_id":"n-a","worker_epoch":worker,"runtime_seq":seq,"event":body})).await
    }
    /// A worker always ends the turn before it reports that its agent died.
    async fn crash(&mut self, worker: &str, seq: u64, turn: &Value) -> Result<()> {
        self.say(
            worker,
            seq - 1,
            json!({"event":"turn_ended","turn_id":turn,"stop_reason":"error: agent died"}),
        )
        .await?;
        self.say(
            worker,
            seq,
            json!({"event":"status","state":"crashed","detail":"killed by signal 9"}),
        )
        .await?;
        self.until(|s| s["cut"] == "crashed").await?;
        Ok(())
    }
    async fn exit(&mut self, worker: &str, seq: u64) -> Result<()> {
        let mut w = slept(&self.start, seq);
        w["worker_epoch"] = json!(worker);
        w["generation"] = self.build.clone();
        send(&mut self.l.ws, json!({"type":"snapshot","worker":w})).await
    }
    /// A new worker takes this prompt.
    async fn starts(&mut self, worker: &str, text: &str) -> Result<Value> {
        let start = self.told("ensure_session").await?;
        assert_eq!(start["session"]["agent_session_id"], "thread");
        let mut w = snapshot(&start);
        w["worker_epoch"] = json!(worker);
        self.start = start.clone();
        self.build = start["session"]["generation"].clone();
        w["generation"] = self.build.clone();
        send(&mut self.l.ws, json!({"type":"snapshot","worker":w})).await?;
        self.say(worker, 1, json!({"event":"status","state":"running"}))
            .await?;
        self.takes(text).await
    }
    async fn takes(&mut self, text: &str) -> Result<Value> {
        let prompt = self.told("prompt").await?;
        assert_eq!(prompt["content"][0]["text"], text);
        Ok(prompt["command_id"].clone())
    }
    async fn works(&mut self, worker: &str, seq: u64, id: &Value) -> Result<()> {
        self.say(
            worker,
            seq,
            json!({"event":"turn_started","command_id":id,"turn_id":id}),
        )
        .await
    }
    async fn ends(&mut self, worker: &str, seq: u64, id: &Value) -> Result<()> {
        self.say(
            worker,
            seq,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
        )
        .await
    }
    async fn until(&self, want: impl Fn(&Value) -> bool) -> Result<Value> {
        let mut last = Value::Null;
        for _ in 0..400 {
            last = history(&self.l.host, "n-a").await?;
            if want(&last["summary"]) {
                return Ok(last);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        anyhow::bail!("waiting: {last}")
    }
    async fn send(&self, op: &str) -> Result<()> {
        soon(&self.l.host, &more(op)).await?;
        Ok(())
    }
    /// The service dies. Its Machine keeps what it has.
    async fn kill(&mut self, now: bool, workers: Vec<Value>) -> Result<()> {
        kill(&mut self.l, now, workers).await
    }
    async fn silent(&mut self) -> Result<()> {
        quiet(&mut self.l.ws).await
    }
    /// The Machine program dies and comes back with these workers.
    async fn machine(&mut self, workers: Vec<Value>) -> Result<()> {
        self.l.ws = line(&self.l.host, &self.l.key, &self.l.enc, workers).await?;
        Ok(())
    }
    /// The Machine lives on for so long. It is told nothing.
    async fn beat(&mut self, seconds: u64) -> Result<()> {
        for _ in 0..seconds.div_ceil(5) {
            send_heartbeat(&mut self.l.ws).await?;
            let seen = frames(&mut self.l.ws, 5_000).await?;
            ensure!(seen.is_empty(), "{seen:?}");
        }
        send_heartbeat(&mut self.l.ws).await
    }
    async fn done(mut self, sent: &[&str]) -> Result<()> {
        for c in frames(&mut self.l.ws, 500).await? {
            self.count(&c);
        }
        let want = sent.iter().map(|t| ((*t).to_owned(), 1)).collect();
        assert_eq!(self.prompts, want);
        self.l.host.stop().await
    }
}

async fn send_heartbeat(ws: &mut Socket) -> Result<()> {
    ws.send(Message::Text(
        json!({"type":"heartbeat","sent_at_ms":1})
            .to_string()
            .into(),
    ))
    .await?;
    Ok(())
}
fn reported(start: &Value, worker_epoch: &str, seq: u64, state: &str) -> Value {
    let mut w = worker(start, seq);
    w["worker_epoch"] = json!(worker_epoch);
    w["state"] = json!(state);
    w
}
fn now(prompt: &str, op: &str) -> Value {
    json!({"tag":"send_now","session":"n-a","operation":op,"prompt":prompt})
}
fn reason(page: &Value) -> &str {
    page["summary"]["issue"]["reason"].as_str().unwrap_or("")
}

/// The worker dies in a turn. One message of the person goes on, with a kill
/// of the service before one of the steps.
async fn crash(at: usize) -> Result<()> {
    let mut r = Run::new(lab_with(600_000, false, true).await?).await;
    let first = r.l.start["turn"].clone();
    r.crash("w", 5, &first).await?;
    let page = r.until(|s| s["activity"] == "idle").await?;
    assert!(reason(&page).contains("Send a message"), "{page}");
    r.silent().await?;
    let dead = vec![reported(&r.l.start, "w", 5, "crashed")];
    r.kill(at == 0, dead.clone()).await?;
    r.send("second").await?;
    r.kill(at == 1, dead).await?;
    if at == 1 {
        // The stop of the dead worker can have been written before the kill.
        // Then its Machine knows it, and only the exit is missing.
        let seen = frames(&mut r.l.ws, 500).await?;
        ensure!(
            seen.iter().all(|c| c["command"] == "drain_crashed_worker"),
            "{seen:?}"
        );
    } else {
        assert_eq!(r.told("drain_crashed_worker").await?["worker_epoch"], "w");
    }
    r.exit("w", 5).await?;
    if at == 2 {
        r.until(|s| s["worker"]["state"] != "available").await?;
        let gone = vec![slept(&r.l.start, 5)];
        r.kill(true, gone).await?;
    }
    let id = r.starts("w2", "second").await?;
    if at == 3 {
        let mut w = reported(&r.start, "w2", 1, "running");
        w["generation"] = r.build.clone();
        r.kill(true, vec![w]).await?;
    }
    r.works("w2", 2, &id).await?;
    r.ends("w2", 3, &id).await?;
    let page = r
        .until(|s| s["activity"] == "idle" && s["issue"].is_null())
        .await?;
    assert!(page["summary"]["again"].is_null(), "{page}");
    assert!(page["summary"]["cut"].is_null(), "{page}");
    // The same message again is the same message.
    r.send("second").await?;
    r.done(&["hello", "second"]).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_message_goes_on_after_a_crash() -> Result<()> {
    crash(usize::MAX).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_message_after_a_crash_survives_each_kill() -> Result<()> {
    for at in 0..4 {
        crash(at).await.context(format!("kill {at}"))?;
    }
    Ok(())
}

/// The worker process itself dies in a turn. Its Machine sees only that, and
/// answers that nobody is left to end.
async fn process_dies(kill: bool) -> Result<()> {
    let mut r = Run::new(lab_with(600_000, false, true).await?).await;
    let dead = reported(&r.l.start, "w", 3, "crashed");
    send(
        &mut r.l.ws,
        json!({"type":"snapshot","worker":dead.clone()}),
    )
    .await?;
    let page = r
        .until(|s| s["cut"] == "crashed" && s["activity"] == "idle")
        .await?;
    assert_eq!(page["items"][0]["state"]["tag"], "ended", "{page}");
    r.send("second").await?;
    let end = r.told("drain_crashed_worker").await?;
    send(&mut r.l.ws, json!({"type":"command_ack","command_id":end["command_id"],"session_id":"n-a","accepted":false,"reason":"no live worker attached for session"})).await?;
    r.until(|s| {
        s["issue"]["reason"]
            .as_str()
            .is_some_and(|t| t.contains("process is gone"))
    })
    .await?;
    if kill {
        let mut gone = dead;
        gone["worker_epoch"] = json!("broker-n-a");
        gone["last_runtime_seq"] = json!(0);
        r.kill(true, vec![gone]).await?;
    }
    r.beat(50).await?;
    assert_eq!(
        r.until(|s| s["again"] == "going").await?["summary"]["cut"],
        "crashed"
    );
    r.beat(10).await?;
    let id = r.starts("w2", "second").await?;
    r.works("w2", 2, &id).await?;
    r.ends("w2", 3, &id).await?;
    let page = r.until(|s| s["activity"] == "idle").await?;
    assert!(page["summary"]["cut"].is_null(), "{page}");
    r.done(&["hello", "second"]).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_message_goes_on_after_the_worker_process_died() -> Result<()> {
    process_dies(false).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_message_after_a_dead_process_survives_a_kill() -> Result<()> {
    process_dies(true).await
}

/// Each message starts the agent once. A crash by itself never does.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_second_crash_waits_for_the_next_message() -> Result<()> {
    let mut r = Run::new(lab_with(600_000, false, true).await?).await;
    let first = r.l.start["turn"].clone();
    r.crash("w", 5, &first).await?;
    r.send("second").await?;
    r.told("drain_crashed_worker").await?;
    r.exit("w", 5).await?;
    let id = r.starts("w2", "second").await?;
    r.works("w2", 2, &id).await?;
    r.crash("w2", 4, &id).await?;
    r.beat(10).await?;
    r.send("third").await?;
    r.told("drain_crashed_worker").await?;
    r.exit("w2", 4).await?;
    r.starts("w3", "third").await?;
    r.done(&["hello", "second", "third"]).await
}

/// Nobody knows whether the dead worker got this one, so nothing leaves.
#[tokio::test]
#[ignore = "staged Pack"]
async fn an_uncertain_prompt_waits_for_the_person() -> Result<()> {
    let l = lab_with(600_000, false, true).await?;
    let mut r = Run::new(l).await;
    let id = r.l.start["turn"].clone();
    r.ends("w", 4, &id).await?;
    r.until(|s| s["activity"] == "idle").await?;
    r.send("second").await?;
    r.takes("second").await?;
    r.say(
        "w",
        5,
        json!({"event":"status","state":"crashed","detail":"gone"}),
    )
    .await?;
    r.until(|s| s["cut"] == "crashed").await?;
    r.send("third").await?;
    r.beat(5).await?;
    let page = history(&r.l.host, "n-a").await?;
    assert_eq!(page["items"][1]["state"]["tag"], "unknown", "{page}");
    assert_eq!(page["summary"]["again"], "offered", "{page}");
    assert!(reason(&page).contains("Resume"), "{page}");
    refused(&r.l.host, &now("third", "now"), "worker not resolved").await?;
    // The person decides to go on without it.
    soon(&r.l.host, &change("resume", "on")).await?;
    r.told("drain_crashed_worker").await?;
    r.exit("w", 5).await?;
    r.starts("w2", "third").await?;
    r.done(&["hello", "second", "third"]).await
}

/// What waited before the crash waits on. Send now picks the one that leaves.
#[tokio::test]
#[ignore = "staged Pack"]
async fn queued_messages_wait_for_send_now() -> Result<()> {
    let mut r = Run::new(lab_with(600_000, false, true).await?).await;
    r.send("second").await?;
    let first = r.l.start["turn"].clone();
    r.crash("w", 5, &first).await?;
    r.send("third").await?;
    r.silent().await?;
    let page = r.until(|s| s["queued"] == 2).await?;
    assert!(reason(&page).contains("Send now"), "{page}");
    soon(&r.l.host, &now("third", "now")).await?;
    r.told("drain_crashed_worker").await?;
    r.exit("w", 5).await?;
    let id = r.starts("w2", "third").await?;
    r.works("w2", 2, &id).await?;
    r.ends("w2", 3, &id).await?;
    r.takes("second").await?;
    r.done(&["hello", "second", "third"]).await
}

/// The Machine restarts in a turn. Its worker is gone with it.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_machine_back_without_the_turn_interrupts_it() -> Result<()> {
    let mut r = Run::new(lab_with(600_000, false, true).await?).await;
    r.send("second").await?;
    r.machine(vec![]).await?;
    let page = r
        .until(|s| {
            s["issue"]["reason"]
                .as_str()
                .is_some_and(|t| t.contains("interrupted"))
        })
        .await?;
    // It can still be stopped, and says what that means.
    assert_eq!(page["items"][0]["state"]["tag"], "running", "{page}");
    soon(
        &r.l.host,
        &json!({"tag":"stop","session":"n-a","operation":"stop","prompt":page["items"][0]["prompt"],"turn_only":true}),
    )
    .await?;
    let page = r.until(|s| s["activity"] == "stopping").await?;
    assert!(reason(&page).contains("Stop is kept"), "{page}");
    r.beat(30).await?;
    // The minute begins again with the service.
    r.kill(true, vec![]).await?;
    r.beat(50).await?;
    assert!(history(&r.l.host, "n-a").await?["summary"]["cut"].is_null());
    r.beat(10).await?;
    let page = r
        .until(|s| s["cut"] == "interrupted" && s["activity"] == "idle")
        .await?;
    assert_eq!(page["items"][0]["state"]["tag"], "ended", "{page}");
    assert_eq!(page["summary"]["queued"], 1, "{page}");
    r.silent().await?;
    soon(&r.l.host, &now("second", "now")).await?;
    r.starts("w2", "second").await?;
    r.done(&["hello", "second"]).await
}

/// The Machine restarts while the agent rests. A message waits at most a
/// minute for a worker that may have outlived it.
async fn idle_machine(before: bool, killed: bool) -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    let mut r = Run::new(l).await;
    r.until(|s| s["activity"] == "idle").await?;
    if before {
        r.l.ws.close(None).await?;
        tokio::time::sleep(Duration::from_millis(300)).await;
        r.send("second").await?;
        r.machine(vec![]).await?;
    } else {
        r.machine(vec![]).await?;
        r.until(|s| reason(&json!({"summary":s})).contains("Send a message"))
            .await?;
        r.send("second").await?;
        let page = r.until(|s| s["again"] == "going").await?;
        assert!(reason(&page).contains("gets your message"), "{page}");
    }
    r.kill(killed, vec![]).await?;
    r.beat(60).await?;
    let id = r.starts("w2", "second").await?;
    r.works("w2", 2, &id).await?;
    r.ends("w2", 3, &id).await?;
    let page = r.until(|s| s["activity"] == "idle").await?;
    assert!(page["summary"]["issue"].is_null(), "{page}");
    r.done(&["hello", "second"]).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_message_goes_on_after_a_machine_restart() -> Result<()> {
    idle_machine(false, false).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_message_after_a_machine_restart_survives_a_kill() -> Result<()> {
    idle_machine(false, true).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_message_sent_while_the_machine_was_away_goes_on() -> Result<()> {
    idle_machine(true, false).await
}

/// A worker that outlived its Machine program takes the message itself.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_returning_worker_gets_the_message() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    let mut r = Run::new(l).await;
    r.until(|s| s["activity"] == "idle").await?;
    r.machine(vec![]).await?;
    r.until(|s| reason(&json!({"summary":s})).contains("Send a message"))
        .await?;
    r.send("second").await?;
    r.beat(20).await?;
    let back = worker(&r.l.start, 4);
    send(&mut r.l.ws, json!({"type":"snapshot","worker":back})).await?;
    let id = r.takes("second").await?;
    r.works("w", 5, &id).await?;
    r.ends("w", 6, &id).await?;
    let page = r.until(|s| s["activity"] == "idle").await?;
    assert!(page["summary"]["again"].is_null(), "{page}");
    r.beat(65).await?;
    r.done(&["hello", "second"]).await
}

/// A Stop waits for its Machine, and the page can say so for every provider.
#[tokio::test]
#[ignore = "staged Pack"]
async fn stop_while_the_machine_is_away_is_kept() -> Result<()> {
    let l = lab_with(600_000, false, true).await?;
    let mut r = Run::new(l).await;
    let page = r.until(|s| s["activity"] == "busy").await?;
    let turn = page["items"][0]["prompt"].clone();
    r.l.ws.close(None).await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let stop =
        json!({"tag":"stop","session":"n-a","operation":"st","prompt":turn,"turn_only":true});
    assert_eq!(api(&r.l.host, &stop).await?["tag"], "accepted");
    let page = r.until(|s| s["activity"] == "stopping").await?;
    assert_eq!(page["summary"]["issue"]["reason"], "Machine disconnected");
    assert_eq!(page["items"][0]["state"]["tag"], "running", "{page}");
    let mut busy = worker(&r.l.start, 3);
    busy["state"] = json!("busy");
    busy["current_turn_id"] = r.l.start["turn"].clone();
    r.machine(vec![busy]).await?;
    r.told("cancel_turn").await?;
    r.until(|s| s["issue"].is_null()).await?;
    r.done(&["hello"]).await
}

/// The worker reports its crash under its own name. Then its process is gone,
/// and the Machine, still on the same line, lists the session without one.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_dead_process_is_over_while_its_machine_stays() -> Result<()> {
    let mut r = Run::new(lab_with(600_000, false, true).await?).await;
    let first = r.l.start["turn"].clone();
    r.crash("w", 5, &first).await?;
    let dead = reported(&r.l.start, "w", 5, "crashed");
    send(&mut r.l.ws, json!({"type":"snapshot","worker":dead})).await?;
    let gone = reported(&r.l.start, "broker-n-a", 0, "crashed");
    send(&mut r.l.ws, json!({"type":"snapshot","worker":gone})).await?;
    r.until(|s| s["worker"]["state"] != "available").await?;
    r.send("second").await?;
    r.until(|s| s["again"] == "going").await?;
    r.beat(60).await?;
    r.starts("w2", "second").await?;
    r.done(&["hello", "second"]).await
}

/// The gate of a Google account reads the ledger itself.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_crash_on_a_google_account_leaves_the_list_readable() -> Result<()> {
    let l = lab_of("antigravity", 600_000, false, true, false, |_| {}).await?;
    let mut r = Run::new(l).await;
    let first = r.l.start["turn"].clone();
    r.crash("w", 5, &first).await?;
    let list = api(&r.l.host, &json!({"tag":"list"})).await?;
    assert_eq!(list["sessions"][0]["again"], "offered", "{list}");
    r.send("second").await?;
    r.told("drain_crashed_worker").await?;
    r.exit("w", 5).await?;
    r.starts("w2", "second").await?;
    r.done(&["hello", "second"]).await
}

async fn end(r: &Run) -> Result<()> {
    let page = history(&r.l.host, "n-a").await?;
    let target = page["summary"]["worker"]["attempt_id"].clone();
    let end = json!({"tag":"end_worker","session":"n-a","operation":"end","attempt_id":target});
    assert_eq!(soon(&r.l.host, &end).await?["tag"], "accepted", "{page}");
    Ok(())
}

/// The person changes the mind: the accepted End is the newer decision. The
/// message stays and leaves once, when the person says so.
async fn ends(process: bool) -> Result<()> {
    let mut r = Run::new(lab_with(600_000, false, true).await?).await;
    let first = r.l.start["turn"].clone();
    if process {
        r.crash("w", 5, &first).await?;
        r.send("second").await?;
        r.told("drain_crashed_worker").await?;
        end(&r).await?;
        for _ in frames(&mut r.l.ws, 500).await? {}
        r.exit("w", 5).await?;
    } else {
        r.ends("w", 4, &first).await?;
        r.until(|s| s["activity"] == "idle").await?;
        r.machine(vec![]).await?;
        r.until(|s| reason(&json!({"summary":s})).contains("Send a message"))
            .await?;
        r.send("second").await?;
        r.until(|s| s["again"] == "going").await?;
        end(&r).await?;
        let told = r.told("hibernate_session").await?;
        send(&mut r.l.ws, json!({"type":"command_ack","command_id":told["command_id"],"session_id":"n-a","accepted":false,"reason":"session has no live worker"})).await?;
        r.beat(65).await?;
    }
    r.until(|s| s["worker"]["state"] != "available" && s["queued"] == 1)
        .await?;
    r.kill(true, vec![]).await?;
    r.silent().await?;
    let page = history(&r.l.host, "n-a").await?;
    assert_ne!(page["summary"]["again"], "going", "{page}");
    soon(&r.l.host, &now("second", "now")).await?;
    r.starts("w2", "second").await?;
    r.done(&["hello", "second"]).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn nothing_leaves_after_an_accepted_end() -> Result<()> {
    ends(true).await.context("after a crash")?;
    ends(false).await.context("after a Machine restart")
}

/// The old worker slept through its minute and wakes in the turn that was cut.
/// It ends before the next one starts, so there are never two.
#[tokio::test]
#[ignore = "staged Pack"]
async fn an_old_worker_that_wakes_ends_before_the_next_starts() -> Result<()> {
    let mut r = Run::new(lab_with(600_000, false, true).await?).await;
    r.machine(vec![]).await?;
    r.beat(60).await?;
    r.until(|s| s["cut"] == "interrupted").await?;
    let mut old = worker(&r.l.start, 3);
    old["state"] = json!("busy");
    old["current_turn_id"] = r.l.start["turn"].clone();
    send(&mut r.l.ws, json!({"type":"snapshot","worker":old})).await?;
    let stop = r.told("cancel_turn").await?;
    assert_eq!(stop["target"]["worker_epoch"], "w");
    r.send("second").await?;
    r.silent().await?;
    let rests = worker(&r.l.start, 4);
    send(&mut r.l.ws, json!({"type":"snapshot","worker":rests})).await?;
    let end = r.told("hibernate_session").await?;
    assert_eq!(end["expected_worker_epoch"], "w");
    r.silent().await?;
    r.exit("w", 4).await?;
    r.starts("w2", "second").await?;
    r.done(&["hello", "second"]).await
}
