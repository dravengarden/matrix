//! The driver and the effect scheduler over a real ledger. The Pack is a
//! function here; `pack_deploy_tests` runs both with workerd.
use super::*;
use crate::actor_ledger::{EffectClass, ParkedDelivery};
use futures::future::BoxFuture;
use std::sync::atomic::AtomicBool;
use tokio::sync::watch;

mod apart;

pub(super) type Pack = fn(&Value, &Value) -> Result<Value>;

pub(super) struct Scripted(Pack);

impl ActorPackExecutor for Scripted {
    async fn execute(
        &self,
        _: &PoolInstance,
        snapshot: &ActorSnapshot,
        op: &str,
        input: &Value,
    ) -> Result<Value> {
        let mut proposal = (self.0)(&snapshot.state, input)?;
        proposal["actorId"] = json!(snapshot.actor_id);
        proposal["expectedVersion"] = json!(snapshot.version);
        proposal["opId"] = json!(op);
        for field in [
            "events",
            "messages",
            "wakes",
            "effects",
            "reservations",
            "resources",
            "objects",
        ] {
            if proposal.get(field).is_none() {
                proposal[field] = json!([]);
            }
        }
        Ok(proposal)
    }
}

pub(super) type Actors = ActorRuntimeHost<Backend, Scripted>;

pub(super) async fn actors(path: &Path, pack: Pack) -> Result<Arc<Actors>> {
    let writer = HomeWriter::open(path, 10, 1024, Startup::Live, EMPTY)?;
    let admission = TurnAdmission::new(
        "example.com",
        "https://example.com",
        vec![fixtures::owner_key()],
        NetmapFloorState::default(),
        |_| Ok(()),
    )?;
    let host = Actors::new(
        writer,
        admission,
        Backend(Arc::default()),
        128,
        Scripted(pack),
    );
    let publish = |part: &[u8]| -> Result<String> { Ok(host.cas().stage(part)?.digest().into()) };
    host.swap_generation(PoolGenerationSpec {
        generation_id: crate::digest::hex_sha256(b"pack"),
        bundle_cas_digest: publish(b"bundle")?,
        skills_manifest_cas_digest: publish(b"skills")?,
        mcp_bindings_cas_digest: publish(b"mcp")?,
        memory_mb: 64,
        drain_timeout: Duration::from_secs(1),
        preflight_timeout: Duration::from_secs(1),
        extra_args: vec![],
    })
    .await?;
    Ok(Arc::new(host))
}

fn input<'a>(host: &Actors, op_id: &'a str, input: Value) -> Turn<'a> {
    Turn {
        input,
        ..request(host.diagnostics().unwrap().epoch, "actor", op_id, 0)
    }
}

pub(super) fn state(host: &Actors, actor: &str) -> Value {
    host.actor_state(actor, AUTH.owner_scope)
        .unwrap()
        .unwrap_or_default()
}

fn number(host: &Actors, sql: &str) -> Result<i64> {
    host.ledger
        .read(|db| Ok(db.query_row(sql, [], |row| row.get(0))?))
}

/// The first queued entry has failed `attempts` times and is due again.
fn fail(host: &Actors, attempts: i64) -> Result<()> {
    host.ledger.write(WriteClass::Control, move |home| {
        home.delivery_failed(1, attempts, 0, false, "again")
    })
}

/// Keeps every input, and does what a `send` input says.
pub(super) fn mailbox(state: &Value, input: &Value) -> Result<Value> {
    if input["payload"] == "poison" {
        anyhow::bail!("refused by the Pack");
    }
    let mut seen = state.as_array().cloned().unwrap_or_default();
    let mut proposal = input.get("send").cloned().unwrap_or(json!({}));
    seen.push(input.clone());
    proposal["state"] = json!(seen);
    Ok(proposal)
}

#[tokio::test]
async fn messages_and_wakes_arrive_once_across_a_restart() -> Result<()> {
    let dir = tempdir()?;
    let host = actors(dir.path(), mailbox).await?;
    let send = json!({"send": {
        "messages": [{"recipient":"next","payload":"a"},{"recipient":"next","payload":"b"}],
        "wakes": [{"atMs":5,"payload":"tick"},{"atMs":now_ms()+3_600_000,"payload":"later"}],
    }});
    host.turn(&input(&host, "op", send)).await?;
    assert_eq!(host.deliver_due().await?, 2, "one entry per actor");
    host.shutdown().await?;
    drop(host);

    let host = actors(dir.path(), mailbox).await?;
    assert_eq!(host.deliver_due().await?, 1);
    assert_eq!(host.deliver_due().await?, 0);
    let from = |payload| json!({"type":"matrix.message","from":"actor","payload":payload});
    assert_eq!(state(&host, "next"), json!([from("a"), from("b")]));
    assert_eq!(
        state(&host, "actor")[1],
        json!({"type":"matrix.wake","atMs":5,"payload":"tick"})
    );
    assert_eq!(host.diagnostics()?.deliveries.pending, 1);
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn a_failing_message_backs_off_parks_and_blocks_nobody() -> Result<()> {
    let dir = tempdir()?;
    let host = actors(dir.path(), mailbox).await?;
    let send = json!({"send": {"messages": [
        {"recipient":"next","payload":"poison"},{"recipient":"next","payload":"good"}
    ]}});
    host.turn(&input(&host, "op", send)).await?;
    assert_eq!(host.deliver_due().await?, 1);
    // The failed entry waits its second; the next one passes it.
    assert_eq!(host.deliver_due().await?, 1);
    assert_eq!(state(&host, "next")[0]["payload"], "good");
    for attempts in 1..super::super::driver::MAX_ATTEMPTS {
        fail(&host, attempts)?;
        assert_eq!(host.deliver_due().await?, 1);
    }
    let parked = host.parked_deliveries(10)?;
    assert_eq!(
        parked,
        [ParkedDelivery {
            id: 1,
            kind: "message".into(),
            actor: "next".into(),
            attempts: 10,
            error: Some("refused by the Pack".into()),
        }]
    );
    assert_eq!(host.deliver_due().await?, 0);
    assert!(host.resolve_parked(1, true)?);
    assert_eq!(host.deliver_due().await?, 1);
    host.shutdown().await?;
    // A missing Pack is not the message's failure.
    let next = || host.ledger.read(|db| db.due_deliveries(i64::MAX, 1));
    let attempts = next()?[0].attempts;
    fail(&host, attempts)?;
    assert_eq!(host.deliver_due().await?, 1);
    assert_eq!(next()?[0].attempts, attempts);
    let tries = number(
        &host,
        "SELECT coalesce(sum(unavailable),0) FROM guard_tries",
    )?;
    assert_eq!(tries, 1, "but it is counted");
    Ok(())
}

/// A backup or a full disk may last long, and says nothing about the entry.
#[test]
fn a_pause_of_the_whole_home_is_no_attempt() {
    use super::super::driver::{paused, unavailable};
    use crate::actor_ledger::{BackgroundWritesPaused, LedgerBusy};
    for error in [BackgroundWritesPaused.into(), LedgerBusy.into()] {
        assert!(paused(&error) && unavailable(&error).is_none(), "{error}");
    }
    let away = PoolError::NoActiveGeneration.into();
    assert!(!paused(&away) && unavailable(&away).is_some());
}

#[derive(Default)]
struct Calls {
    dispatched: AtomicUsize,
    applied: AtomicBool,
}

/// Fails once after the send, then succeeds.
struct Flaky(Arc<Calls>);

impl EffectHandler for Flaky {
    fn dispatch(&self, request: EffectRequest) -> BoxFuture<'_, Result<EffectReply>> {
        Box::pin(async move {
            let calls = self.0.dispatched.fetch_add(1, Ordering::SeqCst) + 1;
            anyhow::ensure!(calls > 1, "connection lost");
            Ok(EffectReply {
                outcome: EffectOutcome::Applied,
                actual_minor: 0,
                result: json!({"id": request.effect_id, "attempt": request.attempt_generation}),
            })
        })
    }

    fn sends_prompt(&self) -> bool {
        false
    }

    fn reconcile(&self, _: EffectRequest) -> BoxFuture<'_, Result<Reconciled>> {
        Box::pin(async {
            if !self.0.applied.load(Ordering::SeqCst) {
                return Ok(Reconciled::NotApplied);
            }
            Ok(Reconciled::Settled(EffectReply {
                outcome: EffectOutcome::Applied,
                actual_minor: 0,
                result: json!("found"),
            }))
        })
    }
}

async fn run_effect(class: &str, applied: bool) -> Result<(usize, Value, EffectOutcome)> {
    let dir = tempdir()?;
    let host = actors(dir.path(), mailbox).await?;
    let calls = Arc::new(Calls::default());
    calls.applied.store(applied, Ordering::SeqCst);
    let handlers = EffectHandlers::default().with("default", "start", Flaky(calls.clone()));
    let (stop, stopped) = watch::channel(false);
    let effects = tokio::spawn(host.clone().run_effects(handlers, stopped.clone()));
    let driver = tokio::spawn(host.clone().run_driver(stopped));
    let send = json!({"send": {"effects": [
        {"effectId":"one","class":class,"payload":{"kind":"start"}},
        {"effectId":"foreign","class":"idempotent","payload":{"kind":"unregistered"}},
    ]}});
    host.turn(&input(&host, "op", send)).await?;
    let reported = async {
        loop {
            let seen = state(&host, "actor");
            if let Some(report) = seen.get(1) {
                break report.clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let report = tokio::time::timeout(Duration::from_secs(20), reported).await?;
    // Long enough for a wrong retry to show.
    tokio::time::sleep(Duration::from_millis(100)).await;
    stop.send_replace(true);
    effects.await?;
    driver.await?;
    assert_eq!(report["type"], "matrix.effect");
    assert_eq!(host.effect(AUTH, "foreign")?.attempt.attempt_generation, 0);
    let outcome = host.effect(AUTH, "one")?.outcome;
    let dispatched = calls.dispatched.load(Ordering::SeqCst);
    host.shutdown().await?;
    Ok((dispatched, report["payload"].clone(), outcome))
}

#[tokio::test]
async fn uncertain_effects_follow_their_class() -> Result<()> {
    let report = |outcome: &str, result: Value| json!({"effectId":"one","kind":"start","outcome":outcome,"result":result});
    let second = json!({"id":"one","attempt":2});
    assert_eq!(
        run_effect("idempotent", false).await?,
        (2, report("applied", second.clone()), EffectOutcome::Applied)
    );
    assert_eq!(
        run_effect("authoritative", false).await?,
        (2, report("applied", second), EffectOutcome::Applied)
    );
    assert_eq!(
        run_effect("authoritative", true).await?,
        (1, report("applied", json!("found")), EffectOutcome::Applied)
    );
    assert_eq!(
        run_effect("unverifiable", false).await?,
        (1, report("unknown", Value::Null), EffectOutcome::Unknown)
    );
    Ok(())
}

#[tokio::test]
async fn an_unverifiable_send_is_never_repeated_after_a_restart() -> Result<()> {
    let dir = tempdir()?;
    let host = actors(dir.path(), mailbox).await?;
    let send = json!({"send": {"effects": [
        {"effectId":"one","class":"unverifiable","payload":{"kind":"start"}}
    ]}});
    host.turn(&input(&host, "op", send)).await?;
    // The process stops between the send and its receipt.
    host.ledger.write(WriteClass::Control, |home| {
        let effect = home.effect(AUTH, "one")?;
        assert_eq!(effect.class, EffectClass::Unverifiable);
        let attempt = home.start_attempt(&effect.attempt)?;
        home.mark_may_have_sent(&attempt)
    })?;
    host.shutdown().await?;
    drop(host);
    let host = actors(dir.path(), mailbox).await?;
    let calls = Arc::new(Calls::default());
    let handlers = EffectHandlers::default().with("default", "start", Flaky(calls.clone()));
    let (stop, stopped) = watch::channel(false);
    let running = tokio::spawn(host.clone().run_effects(handlers, stopped));
    let reported = async {
        while host.deliver_due().await? == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        anyhow::Ok(())
    };
    tokio::time::timeout(Duration::from_secs(20), reported).await??;
    stop.send_replace(true);
    running.await?;
    assert_eq!(calls.dispatched.load(Ordering::SeqCst), 0);
    assert_eq!(state(&host, "actor")[1]["payload"]["outcome"], "unknown");
    host.shutdown().await?;
    Ok(())
}

/// Asks a stop to wait, whether or not it can prompt.
struct Lasting {
    prompts: bool,
    started: Arc<AtomicUsize>,
}

impl EffectHandler for Lasting {
    fn sends_prompt(&self) -> bool {
        self.prompts
    }

    fn finishes(&self) -> bool {
        true
    }

    fn dispatch(&self, _: EffectRequest) -> BoxFuture<'_, Result<EffectReply>> {
        Box::pin(async {
            self.started.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(200)).await;
            Ok(EffectReply {
                outcome: EffectOutcome::Applied,
                actual_minor: 0,
                result: Value::Null,
            })
        })
    }
}

#[tokio::test]
async fn a_stop_waits_for_what_finishes_and_never_for_a_prompt() -> Result<()> {
    for (prompts, class) in [(false, "idempotent"), (true, "unverifiable")] {
        let dir = tempdir()?;
        let host = actors(dir.path(), mailbox).await?;
        let send = json!({"send": {"effects": [
            {"effectId":"one","class":class,"payload":{"kind":"start"}}
        ]}});
        host.turn(&input(&host, "op", send)).await?;
        let started = Arc::default();
        let handler = Lasting {
            prompts,
            started: Arc::clone(&started),
        };
        let handlers = EffectHandlers::default().with("default", "start", handler);
        let (stop, stopped) = watch::channel(false);
        let running = tokio::spawn(host.clone().run_effects(handlers, stopped));
        let begun = async {
            while started.load(Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(20), begun).await?;
        stop.send_replace(true);
        running.await?;
        let finished = host.effect(AUTH, "one")?.outcome == EffectOutcome::Applied;
        assert_eq!(finished, !prompts);
        host.shutdown().await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_stop_with_nothing_to_finish_ends_at_once() -> Result<()> {
    let dir = tempdir()?;
    let host = actors(dir.path(), mailbox).await?;
    let (stop, stopped) = watch::channel(false);
    let handler = Lasting {
        prompts: false,
        started: Arc::default(),
    };
    let handlers = EffectHandlers::default().with("default", "start", handler);
    let running = tokio::spawn(host.clone().run_effects(handlers, stopped));
    tokio::time::sleep(Duration::from_millis(100)).await;
    let since = tokio::time::Instant::now();
    stop.send_replace(true);
    running.await?;
    // Half of what a stop waits here for a handler that does not end.
    assert!(since.elapsed() < Duration::from_secs(5));
    host.shutdown().await?;
    Ok(())
}

/// Records when each prompt went out, and fails after the send if told to.
struct Prompts(Arc<Mutex<Vec<(String, tokio::time::Instant)>>>, bool);

impl EffectHandler for Prompts {
    fn ready(&self, request: EffectRequest) -> BoxFuture<'_, Result<bool>> {
        // The first one waits until another has gone out.
        Box::pin(async move { Ok(request.effect_id != "one" || !self.0.lock().is_empty()) })
    }

    fn dispatch(&self, request: EffectRequest) -> BoxFuture<'_, Result<EffectReply>> {
        Box::pin(async move {
            let sent = (request.effect_id, tokio::time::Instant::now());
            self.0.lock().push(sent);
            anyhow::ensure!(!self.1, "connection lost");
            Ok(EffectReply {
                outcome: EffectOutcome::Applied,
                actual_minor: 0,
                result: Value::Null,
            })
        })
    }
}

/// Commit three prompts while nothing runs, as before a restart, then run
/// the scheduler until each has reported. The first is called `one`.
async fn run_prompts(class: &str, fail: bool) -> Result<(String, Vec<Duration>, Vec<Value>)> {
    let dir = tempdir()?;
    let host = actors(dir.path(), mailbox).await?;
    let effect = |id| json!({"effectId":id,"class":class,"payload":{"kind":"prompt"}});
    let send = json!({"send": {"effects": [effect("one"), effect("two"), effect("three")]}});
    host.turn(&input(&host, "op", send)).await?;
    let sent = Arc::default();
    let handlers =
        EffectHandlers::default().with("default", "prompt", Prompts(Arc::clone(&sent), fail));
    let (stop, stopped) = watch::channel(false);
    let started = tokio::time::Instant::now();
    let effects = tokio::spawn(host.clone().run_effects(handlers, stopped.clone()));
    let driver = tokio::spawn(host.clone().run_driver(stopped));
    let reported = async {
        while state(&host, "actor").as_array().map_or(0, Vec::len) < 4 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), reported).await?;
    // Long enough for a wrong retry, whose backoff starts at one second.
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    stop.send_replace(true);
    effects.await?;
    driver.await?;
    let reports = state(&host, "actor").as_array().unwrap()[1..].to_vec();
    if !fail {
        let tries = number(
            &host,
            "SELECT coalesce(sum(attempts),0) FROM effect_schedule",
        )?;
        assert_eq!(tries, 0, "a prompt that is not ready was not tried");
    }
    host.shutdown().await?;
    let first = sent.lock().first().map(|(id, _)| id.clone());
    let times: Vec<_> = sent.lock().iter().map(|(_, at)| *at - started).collect();
    Ok((first.unwrap_or_default(), times, reports))
}

#[tokio::test]
async fn prompts_go_out_one_by_one_and_are_never_repeated() -> Result<()> {
    let spacing = super::super::scheduler::PROMPT_SPACING;
    for fail in [false, true] {
        let (first, times, reports) = run_prompts("unverifiable", fail).await?;
        assert_eq!(times.len(), 3, "each prompt is sent once");
        assert_ne!(first, "one", "one that is not ready holds nobody up");
        assert!(times[0] >= spacing, "nothing goes out right after a start");
        assert!(times.windows(2).all(|pair| pair[1] - pair[0] >= spacing));
        let outcome = if fail { "unknown" } else { "applied" };
        assert!(reports.iter().all(|r| r["payload"]["outcome"] == outcome));
    }
    Ok(())
}

#[tokio::test]
async fn a_pack_cannot_declare_a_prompt_repeatable() -> Result<()> {
    for class in ["idempotent", "authoritative"] {
        let (_, times, reports) = run_prompts(class, true).await?;
        assert!(times.is_empty());
        assert!(
            reports
                .iter()
                .all(|r| r["payload"]["outcome"] == "not_applied")
        );
    }
    Ok(())
}

#[tokio::test]
async fn turns_on_one_actor_queue_instead_of_racing() -> Result<()> {
    let dir = tempdir()?;
    let host = actors(dir.path(), mailbox).await?;
    let ops: Vec<_> = (0..20).map(|n| format!("op-{n}")).collect();
    let turns: Vec<_> = ops.iter().map(|op| input(&host, op, json!(op))).collect();
    let receipts = futures::future::join_all(turns.iter().map(|turn| host.turn(turn))).await;
    let mut revisions = receipts
        .into_iter()
        .map(|receipt| Ok(receipt?.revision))
        .collect::<Result<Vec<_>>>()?;
    revisions.sort_unstable();
    assert_eq!(revisions, (1..=20).collect::<Vec<_>>());
    assert_eq!(state(&host, "actor").as_array().map(Vec::len), Some(20));
    host.shutdown().await?;
    Ok(())
}

struct Prompted;

impl crate::actor_ledger::CoreTables for Prompted {
    const NAME: &'static str = "prompted";
    const STEPS: &'static [&'static str] =
        &["CREATE TABLE core_prompted_rows (receipt INTEGER PRIMARY KEY) STRICT"];
}

#[tokio::test]
async fn core_adds_rows_to_a_turn_and_reaches_an_actor_with_its_own() -> Result<()> {
    let dir = tempdir()?;
    let host = actors(dir.path(), mailbox).await?;
    host.ledger().install_core::<Prompted>()?;
    let rows = |fail: bool| -> CoreRows {
        Box::new(move |home, receipt| {
            let id = receipt.id;
            home.core::<Prompted, _>(|tx| {
                tx.execute("INSERT INTO core_prompted_rows VALUES(?)", [id])?;
                anyhow::ensure!(!fail, "row refused");
                Ok(())
            })
        })
    };
    let turn = input(&host, "op", json!("prompt"));
    assert!(host.turn_with(&turn, Some(rows(true))).await.is_err());
    assert_eq!(state(&host, "actor"), Value::Null, "neither is written");
    let receipt = host.turn_with(&turn, Some(rows(false))).await?;
    assert!(host.turn_with(&turn, Some(rows(true))).await?.replay);
    let stored = host.ledger.read(|db| {
        Ok(
            db.query_row("SELECT receipt FROM core_prompted_rows", [], |r| {
                r.get::<_, i64>(0)
            })?,
        )
    });
    assert_eq!(stored?, receipt.id);

    let mut committed = host.ledger().committed();
    committed.borrow_and_update();
    host.ledger()
        .core::<Prompted, _>(WriteClass::Background { bytes: 10 }, |tx| {
            tx.send(&crate::actor_ledger::CoreMessage {
                owner_scope: AUTH.owner_scope,
                component: "default",
                recipient: "actor",
                payload: b"\"ended\"",
            })
        })
        .await
        .map(|sent| assert_eq!(sent, crate::actor_ledger::CoreSent::Queued))?;
    // The writer answers first and tells the driver right after it.
    let told = tokio::time::timeout(Duration::from_secs(10), committed.changed());
    told.await.expect("the driver is told")?;
    assert_eq!(host.deliver_due().await?, 1);
    assert_eq!(
        state(&host, "actor")[1],
        json!({"type":"matrix.message","from":"matrix.core","payload":"ended"})
    );
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn an_answer_for_a_deleted_recipient_is_an_input_of_its_own() -> Result<()> {
    let dir = tempdir()?;
    let host = actors(dir.path(), mailbox).await?;
    host.replay_journal(RecoveryEvidence {
        deleted: &["gone"],
        revoked: &[],
    })?;
    let send = json!({"send": {"messages": [{"recipient":"gone","payload":"hello"}]}});
    host.turn(&input(&host, "op", send)).await?;
    assert_eq!(host.deliver_due().await?, 1);
    assert_eq!(
        state(&host, "actor")[1],
        json!({"type":"matrix.undelivered","recipient":"gone",
            "reason":"recipient deleted","payload":"hello"})
    );
    host.shutdown().await?;
    Ok(())
}

/// Takes longer than the spacing, and notes when each prompt ran.
struct Slow(Arc<Mutex<Vec<[tokio::time::Instant; 2]>>>);

impl EffectHandler for Slow {
    fn dispatch(&self, _: EffectRequest) -> BoxFuture<'_, Result<EffectReply>> {
        Box::pin(async move {
            let started = tokio::time::Instant::now();
            tokio::time::sleep(super::super::scheduler::PROMPT_SPACING * 5).await;
            self.0.lock().push([started, tokio::time::Instant::now()]);
            Ok(EffectReply {
                outcome: EffectOutcome::Applied,
                actual_minor: 0,
                result: Value::Null,
            })
        })
    }
}

/// Panics once the first prompt is on its way.
struct Panics(Arc<AtomicUsize>);

impl EffectHandler for Panics {
    fn sends_prompt(&self) -> bool {
        false
    }

    fn dispatch(&self, _: EffectRequest) -> BoxFuture<'_, Result<EffectReply>> {
        Box::pin(async {
            tokio::time::sleep(super::super::scheduler::PROMPT_SPACING * 2).await;
            self.0.fetch_add(1, Ordering::SeqCst);
            panic!("handler fault")
        })
    }
}

#[tokio::test]
async fn a_panic_elsewhere_does_not_let_a_second_prompt_overlap() -> Result<()> {
    let dir = tempdir()?;
    let host = actors(dir.path(), mailbox).await?;
    let effect = |id, class, kind| json!({"effectId":id,"class":class,"payload":{"kind":kind}});
    let send = json!({"send": {"effects": [
        effect("one", "unverifiable", "slow"),
        effect("two", "unverifiable", "slow"),
        effect("bad", "idempotent", "panics"),
    ]}});
    host.turn(&input(&host, "op", send)).await?;
    let (prompts, panics) = (Arc::default(), Arc::default());
    let handlers = EffectHandlers::default()
        .with("default", "slow", Slow(Arc::clone(&prompts)))
        .with("default", "panics", Panics(Arc::clone(&panics)));
    let (stop, stopped) = watch::channel(false);
    let effects = tokio::spawn(host.clone().run_effects(handlers, stopped));
    let both = async {
        while prompts.lock().len() < 2 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), both).await?;
    stop.send_replace(true);
    effects.await?;
    let prompts = prompts.lock().clone();
    assert!(prompts[1][0] >= prompts[0][1] + super::super::scheduler::PROMPT_SPACING);
    assert_eq!(panics.load(Ordering::SeqCst), 1, "a panic backs off");
    host.shutdown().await?;
    Ok(())
}
