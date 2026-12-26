//! The lane for the prompts of sessions, with a handler that only takes notes.
//! No Provider and no Machine is involved.
use super::{
    driver::{Actors, actors, mailbox, state},
    *,
};
use crate::actor_runtime::{
    STOP_WAIT,
    session_lane::{AGAIN, BATCH},
};
use futures::future::BoxFuture;
use std::sync::atomic::AtomicBool;
use tokio::{
    sync::{Semaphore, watch},
    task::JoinHandle,
    time::{Instant, sleep, timeout},
};

/// What the fake answers for a prompt, taken from its payload.
#[derive(Default)]
struct Notes {
    /// Effect, start and end of each prompt that the handler was asked for.
    asked: Mutex<Vec<(String, Instant, Instant)>>,
    now: AtomicUsize,
    most: AtomicUsize,
    /// The account of the sessions `queued-…` has no room for a turn.
    full: AtomicBool,
    /// Its prompts that wait, and whether one is leaving.
    line: Mutex<(Vec<String>, bool)>,
}

struct Fake(Arc<Notes>, Arc<Semaphore>);

impl EffectHandler for Fake {
    fn session_places(&self) -> Option<Arc<Semaphore>> {
        Some(Arc::clone(&self.1))
    }

    fn line(&self, request: &EffectRequest) -> Option<Line> {
        let text = |key: &str| Some(request.payload[key].as_str()?.to_owned());
        Some(Line {
            provider: text("provider")?,
            account: text("account")?,
        })
    }

    fn may_leave(&self, actor: &str, effect: &str) -> bool {
        if !actor.starts_with("queued-") {
            return true;
        }
        let mut line = self.0.line.lock();
        if !line.0.iter().any(|waits| waits == effect) {
            line.0.push(effect.to_owned());
        }
        line.0[0] == effect && !line.1 && !self.0.full.load(Ordering::SeqCst)
    }

    fn dispatch(&self, request: EffectRequest) -> BoxFuture<'_, Result<EffectReply>> {
        Box::pin(async move {
            let queued = request.actor.starts_with("queued-");
            if queued {
                let mut line = self.0.line.lock();
                line.0.retain(|waits| *waits != request.effect_id);
                line.1 = true;
            }
            let started = Instant::now();
            let now = self.0.now.fetch_add(1, Ordering::SeqCst) + 1;
            self.0.most.fetch_max(now, Ordering::SeqCst);
            let takes = match request.payload["answer"].as_str() {
                Some("slow") => Duration::from_secs(1),
                Some("hangs") => Duration::from_secs(600),
                _ => Duration::from_millis(50),
            };
            sleep(takes).await;
            if queued {
                self.0.line.lock().1 = false;
            }
            self.0.now.fetch_sub(1, Ordering::SeqCst);
            let done = (request.effect_id, started, Instant::now());
            self.0.asked.lock().push(done);
            let answer = request.payload["answer"].as_str();
            anyhow::ensure!(answer != Some("lost"), "connection lost");
            assert_ne!(answer, Some("panic"), "as a test wants it");
            let (outcome, result) = match answer {
                Some("account") => (EffectOutcome::NotApplied, json!({ACCOUNT_REFUSED: true})),
                Some("refused") => (EffectOutcome::NotApplied, json!({})),
                _ => (EffectOutcome::Applied, Value::Null),
            };
            Ok(EffectReply {
                outcome,
                actual_minor: 0,
                result,
            })
        })
    }
}

struct Lane {
    host: Arc<Actors>,
    notes: Arc<Notes>,
    places: Arc<Semaphore>,
    stop: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
    _dir: tempfile::TempDir,
}

fn prompt(provider: &str, account: &str, answer: &str) -> Value {
    json!({"kind": "prompt", "provider": provider, "account": account, "answer": answer})
}

/// Commit prompts of one session.
async fn commit(host: &Actors, session: &str, prompts: &[(&str, Value)]) -> Result<()> {
    let effect = |(id, payload): &(&str, Value)| json!({"effectId": id, "class": "unverifiable", "payload": payload});
    let effects: Vec<_> = prompts.iter().map(effect).collect();
    let version = state(host, session).as_array().map_or(0, Vec::len);
    let op = format!("op-{}", prompts[0].0);
    host.turn(&Turn {
        input: json!({"send": {"effects": effects}}),
        ..request(host.ledger.epoch(), session, &op, i64::try_from(version)?)
    })
    .await?;
    Ok(())
}

impl Lane {
    /// A lane that has given back what it found at its start.
    async fn start(places: usize) -> Result<Self> {
        let dir = tempdir()?;
        let host = actors(dir.path(), mailbox).await?;
        commit(&host, "old", &[("old", prompt("codex", "a", ""))]).await?;
        let (notes, places) = (Arc::<Notes>::default(), Arc::new(Semaphore::new(places)));
        let fake = Fake(Arc::clone(&notes), Arc::clone(&places));
        let handlers = EffectHandlers::default().with("default", "prompt", fake);
        let (stop, stopped) = watch::channel(false);
        let effects = tokio::spawn(host.clone().run_effects(handlers, stopped.clone()));
        let driver = tokio::spawn(host.clone().run_driver(stopped));
        let lane = Self {
            host,
            notes,
            places,
            stop,
            tasks: vec![effects, driver],
            _dir: dir,
        };
        assert_eq!(lane.outcome("old", "old").await, "not_applied");
        assert_eq!(lane.asked(), [""; 0], "a prompt from before the start left");
        // Its report and the next look at the ledger are two steps.
        sleep(Duration::from_millis(200)).await;
        Ok(lane)
    }

    async fn outcome(&self, session: &str, effect: &str) -> String {
        let reported = async {
            loop {
                let seen = state(&self.host, session);
                let mut seen = seen.as_array().into_iter().flatten();
                if let Some(report) = seen.find(|it| it["payload"]["effectId"] == effect) {
                    break report["payload"]["outcome"].as_str().unwrap().to_owned();
                }
                sleep(Duration::from_millis(20)).await;
            }
        };
        // After a panic the ledger is looked at again after a longer pause.
        timeout(Duration::from_secs(60), reported).await.unwrap()
    }

    fn asked(&self) -> Vec<String> {
        let asked = self.notes.asked.lock();
        asked.iter().map(|(id, _, _)| id.clone()).collect()
    }

    /// Wait until the handler has `count` prompts.
    async fn sending(&self, count: usize) {
        while self.notes.now.load(Ordering::SeqCst) < count {
            sleep(Duration::from_millis(1)).await;
        }
    }

    /// Stop the lane as the Controller does. Returns how long it took.
    async fn stop(&mut self) -> Result<Duration> {
        let began = Instant::now();
        self.stop.send_replace(true);
        for task in self.tasks.drain(..) {
            task.await?;
        }
        Ok(began.elapsed())
    }

    async fn end(mut self) -> Result<()> {
        self.stop().await?;
        self.host.shutdown().await?;
        Ok(())
    }
}

#[tokio::test]
async fn sessions_share_the_places_and_each_sends_one_prompt_at_a_time() -> Result<()> {
    let lane = Lane::start(5).await?;
    // The Hub sends two prompts of its own meanwhile.
    let hub = lane.places.acquire_many(2).await?;
    let began = Instant::now();
    let twice = [
        ("s0-1", prompt("codex", "a", "")),
        ("s0-2", prompt("codex", "a", "")),
    ];
    commit(&lane.host, "s0", &twice).await?;
    let others: Vec<_> = (1..12).map(|n| format!("s{n}")).collect();
    for id in &others {
        commit(&lane.host, id, &[(id, prompt("codex", "a", ""))]).await?;
    }
    for id in &others {
        assert_eq!(lane.outcome(id, id).await, "applied");
    }
    for id in ["s0-1", "s0-2"] {
        assert_eq!(lane.outcome("s0", id).await, "applied");
    }
    drop(hub);
    assert_eq!(lane.asked().len(), 13, "each prompt once");
    assert!(
        lane.notes.most.load(Ordering::SeqCst) <= 3,
        "five places, two taken"
    );
    let spacing = crate::actor_runtime::scheduler::PROMPT_SPACING;
    assert!(began.elapsed() < spacing * 13, "the Packs' pause applied");
    let mut own: Vec<_> = lane.notes.asked.lock().clone();
    own.retain(|(id, _, _)| id.starts_with("s0-"));
    own.sort_by_key(|(_, started, _)| *started);
    assert!(
        own[1].1 >= own[0].2,
        "two prompts of one session overlapped"
    );
    lane.end().await
}

#[tokio::test]
async fn no_prompt_leaves_for_anthropic_or_for_an_unknown_session() -> Result<()> {
    let lane = Lane::start(4).await?;
    let unknown = json!({"kind": "prompt"});
    for (id, payload) in [
        ("claude", prompt("claude-code", "a", "")),
        ("pi", prompt("matrix-pi-anthropic", "a", "")),
        ("unknown", unknown),
    ] {
        commit(&lane.host, id, &[(id, payload)]).await?;
        assert_eq!(lane.outcome(id, id).await, "not_applied");
    }
    assert_eq!(lane.asked(), [""; 0]);
    lane.end().await
}

#[tokio::test]
async fn an_uncertain_prompt_is_reported_and_not_offered_again() -> Result<()> {
    let lane = Lane::start(4).await?;
    commit(&lane.host, "s", &[("s", prompt("codex", "a", "lost"))]).await?;
    assert_eq!(lane.outcome("s", "s").await, "unknown");
    // Longer than the first backoff.
    sleep(Duration::from_millis(1_500)).await;
    assert_eq!(lane.asked(), ["s"]);
    lane.end().await
}

#[tokio::test]
async fn a_refusal_of_the_account_is_not_asked_again_for_each_session() -> Result<()> {
    let lane = Lane::start(4).await?;
    let first = Instant::now();
    commit(&lane.host, "s1", &[("s1", prompt("codex", "a", "account"))]).await?;
    assert_eq!(lane.outcome("s1", "s1").await, "not_applied");
    for id in ["s2", "s3"] {
        commit(&lane.host, id, &[(id, prompt("codex", "a", ""))]).await?;
        assert_eq!(lane.outcome(id, id).await, "not_applied");
    }
    commit(&lane.host, "other", &[("other", prompt("codex", "b", ""))]).await?;
    assert_eq!(lane.outcome("other", "other").await, "applied");
    if first.elapsed() < AGAIN {
        assert_eq!(lane.asked(), ["s1", "other"]);
    }
    sleep(AGAIN).await;
    commit(&lane.host, "s2", &[("s2-again", prompt("codex", "a", ""))]).await?;
    assert_eq!(lane.outcome("s2", "s2-again").await, "applied");
    lane.end().await
}

#[tokio::test]
async fn a_refused_session_is_not_asked_again_at_once() -> Result<()> {
    let lane = Lane::start(4).await?;
    for n in 0..5 {
        let id = format!("try-{n}");
        commit(&lane.host, "s", &[(&id, prompt("codex", "a", "refused"))]).await?;
        assert_eq!(lane.outcome("s", &id).await, "not_applied");
    }
    let asked = lane.notes.asked.lock().clone();
    for pair in asked.windows(2) {
        assert!(pair[1].1 - pair[0].2 >= AGAIN, "{asked:?}");
    }
    // Another session of the account is not concerned.
    commit(&lane.host, "t", &[("t", prompt("codex", "a", ""))]).await?;
    assert_eq!(lane.outcome("t", "t").await, "applied");
    lane.end().await
}

#[tokio::test]
async fn a_panic_a_lost_answer_and_a_stop_give_their_places_back() -> Result<()> {
    let lane = Lane::start(3).await?;
    for (id, answer) in [("p", "panic"), ("l", "lost")] {
        commit(&lane.host, id, &[(id, prompt("codex", "a", answer))]).await?;
        assert_eq!(lane.outcome(id, id).await, "unknown");
    }
    assert_eq!(lane.asked().len(), 2, "neither is offered again");
    assert_eq!(lane.places.available_permits(), 3);
    commit(&lane.host, "s", &[("s", prompt("codex", "a", ""))]).await?;
    lane.sending(1).await;
    let places = Arc::clone(&lane.places);
    assert_eq!(places.available_permits(), 2);
    lane.end().await?;
    assert_eq!(places.available_permits(), 3);
    Ok(())
}

#[tokio::test]
async fn a_stop_lets_a_begun_prompt_end_and_sends_no_other() -> Result<()> {
    let mut lane = Lane::start(1).await?;
    commit(&lane.host, "s", &[("s", prompt("codex", "a", "slow"))]).await?;
    lane.sending(1).await;
    // One waits for the only place, one behind the prompt of its session.
    commit(&lane.host, "waits", &[("waits", prompt("codex", "b", ""))]).await?;
    commit(&lane.host, "s", &[("next", prompt("codex", "a", ""))]).await?;
    sleep(Duration::from_millis(200)).await;
    let took = lane.stop().await?;
    assert!(took < STOP_WAIT, "{took:?}");
    assert_eq!(lane.asked(), ["s"]);
    let sent = lane.host.effect(AUTH, "s")?;
    assert_eq!(sent.outcome, EffectOutcome::Applied);
    for id in ["waits", "next"] {
        let effect = lane.host.effect(AUTH, id)?;
        assert_eq!(effect.attempt.attempt_generation, 0, "{id} was claimed");
    }
    assert_eq!(lane.places.available_permits(), 1);
    // The session hears of it from the next process.
    lane.host.deliver_due().await?;
    assert_eq!(lane.outcome("s", "s").await, "applied");
    lane.end().await
}

#[tokio::test]
async fn a_prompt_that_hangs_does_not_hold_the_stop() -> Result<()> {
    let mut lane = Lane::start(2).await?;
    for (id, answer) in [("hangs", "hangs"), ("slow", "slow")] {
        commit(&lane.host, id, &[(id, prompt("codex", "a", answer))]).await?;
    }
    lane.sending(2).await;
    let took = lane.stop().await?;
    assert!(took >= STOP_WAIT, "{took:?}");
    assert!(took < STOP_WAIT + Duration::from_secs(2), "{took:?}");
    let slow = lane.host.effect(AUTH, "slow")?;
    assert_eq!(slow.outcome, EffectOutcome::Applied);
    // The cut one is uncertain. Its mark is written beside the stop.
    let marked = async {
        while lane.host.effect(AUTH, "hangs")?.execution != ExecutionState::Abandoned {
            sleep(Duration::from_millis(20)).await;
        }
        anyhow::Ok(())
    };
    timeout(Duration::from_secs(10), marked).await??;
    let hangs = lane.host.effect(AUTH, "hangs")?;
    assert_eq!(hangs.outcome, EffectOutcome::Unknown);
    assert_eq!(hangs.attempt.attempt_generation, 1);
    lane.end().await
}

#[tokio::test]
async fn an_alarm_needs_no_place_and_no_actor() -> Result<()> {
    let lane = Lane::start(1).await?;
    // Everything that could send something for an actor is taken, and stays so.
    commit(&lane.host, "s1", &[("s1", prompt("codex", "a", "hangs"))]).await?;
    lane.sending(1).await;
    commit(&lane.host, "s2", &[("s2", prompt("codex", "b", ""))]).await?;
    let held = crate::actor_ledger::OwedAlarm {
        id: 0,
        reason: "lane".into(),
        operation: "notices>session".into(),
        session_id: Some("s2".into()),
        count: 600,
        pending: 1,
        held_at_ms: 1,
        enforced: true,
        waits: true,
        ended_at_ms: None,
    };
    lane.host.ledger.write(WriteClass::Control, move |home| {
        home.enforce_guard()?;
        home.raise_alarm(&held)
    })?;
    let fake = Arc::<crate::actor_runtime::guard::tests::Fake>::default();
    let alarms = crate::actor_runtime::guard::AlarmThread::start(
        lane.host.ledger.clone(),
        None,
        Some(fake.clone()),
        "home-1",
    )?;
    let handed_over = async {
        while fake.got().is_empty() {
            sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(Duration::from_secs(20), handed_over).await?;
    assert_eq!(lane.places.available_permits(), 0);
    assert_eq!(lane.notes.now.load(Ordering::SeqCst), 1, "s2 still waits");
    alarms.stop().await;
    lane.end().await
}

/// Other accounts do not wait for it.
#[tokio::test]
async fn an_account_with_a_queue_sends_one_prompt_at_a_time_in_order() -> Result<()> {
    let lane = Lane::start(8).await?;
    let ids: Vec<_> = (0..6).map(|n| format!("queued-{n}")).collect();
    for id in &ids {
        commit(&lane.host, id, &[(id, prompt("codex", "q", ""))]).await?;
    }
    for id in ["free-1", "free-2"] {
        commit(&lane.host, id, &[(id, prompt("codex", "a", "slow"))]).await?;
    }
    lane.sending(3).await;
    for id in ids.iter().map(String::as_str).chain(["free-1", "free-2"]) {
        assert_eq!(lane.outcome(id, id).await, "applied");
    }
    let mut own = lane.notes.asked.lock().clone();
    own.retain(|(id, _, _)| id.starts_with("queued-"));
    let order: Vec<_> = own.iter().map(|(id, _, _)| id.clone()).collect();
    assert_eq!(order, ids);
    for pair in own.windows(2) {
        assert!(pair[1].1 >= pair[0].2, "two of one account at once");
    }
    lane.end().await
}

/// A prompt whose account is full waits without a claim and without a place.
#[tokio::test]
async fn a_full_account_waits_in_the_lane() -> Result<()> {
    let lane = Lane::start(1).await?;
    lane.notes.full.store(true, Ordering::SeqCst);
    for id in ["queued-1", "queued-2"] {
        commit(&lane.host, id, &[(id, prompt("codex", "q", ""))]).await?;
    }
    commit(&lane.host, "free", &[("free", prompt("codex", "a", ""))]).await?;
    assert_eq!(lane.outcome("free", "free").await, "applied");
    sleep(Duration::from_millis(2_500)).await;
    assert_eq!(lane.asked(), ["free"]);
    let waits = lane.host.effect(AUTH, "queued-1")?;
    assert_eq!(waits.attempt.attempt_generation, 0, "it was claimed");
    lane.notes.full.store(false, Ordering::SeqCst);
    for id in ["queued-1", "queued-2"] {
        assert_eq!(lane.outcome(id, id).await, "applied");
    }
    lane.end().await
}

/// More prompts of a full account wait than are read at once. Another account's comes
/// after all of them.
#[tokio::test]
async fn a_full_account_hides_no_other_one() -> Result<()> {
    let lane = Lane::start(1).await?;
    lane.notes.full.store(true, Ordering::SeqCst);
    for n in 0..BATCH + 1 {
        let id = format!("queued-{n}");
        commit(&lane.host, &id, &[(&id, prompt("codex", "q", ""))]).await?;
    }
    commit(&lane.host, "free", &[("free", prompt("codex", "a", ""))]).await?;
    assert_eq!(lane.outcome("free", "free").await, "applied");
    assert_eq!(lane.asked(), ["free"]);
    lane.end().await
}
