//! The Machine reports between every two calls of an operation to the ledger.
//! Each run puts the reports before another call, until no call is left.
use super::*;
use std::collections::VecDeque;
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering::SeqCst},
    mpsc,
};
use std::time::{Duration, Instant};

const SEND: &str = "send";
const STEER: &str = "steer";
const STOP: &str = "stop";
const APPROVE: &str = "approve";
const END: &str = "end";
const RESUME: &str = "resume";
const EDIT: &str = "edit";
const WITHDRAW: &str = "withdraw";

struct Stage {
    scene: Scene,
    said: Mutex<Said>,
}
struct Said {
    next: u64,
    /// Commands of the service that were looked at.
    seen: usize,
    turn: Option<String>,
    /// What the worker says by itself.
    script: VecDeque<Value>,
    exited: bool,
    trouble: Vec<String>,
}

fn end_of(turn: &str, why: &str) -> Value {
    json!({"event":"turn_ended","turn_id":turn,"stop_reason":why})
}

fn chunk() -> Value {
    json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"more"}}})
}

impl Stage {
    async fn new(case: &str) -> Result<Self> {
        let scene = Scene::with(case == STEER).await?;
        let turn = scene.turn.clone();
        let seen = scene.peer.commands().len();
        let stage = Self {
            scene,
            said: Mutex::new(Said {
                next: 2,
                seen,
                turn: Some(turn.clone()),
                script: VecDeque::new(),
                exited: false,
                trouble: vec![],
            }),
        };
        let svc = &stage.scene.lab.service;
        let mut script = vec![end_of(&turn, "EndTurn")];
        match case {
            APPROVE => {
                stage.script([json!({"event":"permission_request","request_id":"rq",
                    "tool_call":{"title":"Continue?"},"options":[{"optionId":"yes"}]})]);
                stage.report(usize::MAX);
                svc.recover(7).await?;
                script.insert(
                    0,
                    json!({"event":"permission_resolved","request_id":"rq","option_id":null}),
                );
            }
            EDIT | WITHDRAW => {
                call(svc, prompt()).await?;
            }
            RESUME => {
                call(svc, prompt()).await?;
                call(svc, stop()).await?;
                unknown(
                    svc.reserve(SESSION)?
                        .unwrap()
                        .send(&stage.scene.link)
                        .await?,
                );
                stage.report(usize::MAX);
                svc.recover(8).await?;
                assert!(svc.reserve(SESSION)?.is_none());
                script = vec![json!({"event":"status","state":"running"})];
            }
            // The worker reports while nothing changes for the prompt.
            SEND => {
                script.insert(0, chunk());
                script.push(json!({"event":"status","state":"running"}));
            }
            END => script.splice(0..0, [chunk(), chunk()]).for_each(drop),
            STEER => script = (0..4).map(|_| chunk()).collect(),
            _ => {}
        }
        stage.script(script);
        Ok(stage)
    }
    fn script(&self, all: impl IntoIterator<Item = Value>) {
        self.said.lock().unwrap().script.extend(all);
    }
    /// Say up to so many of the things that the Machine has to say now.
    fn report(&self, most: usize) {
        let mut said = self.said.lock().unwrap();
        for _ in 0..most {
            if said.script.is_empty() {
                let Some(command) = self.scene.peer.commands().get(said.seen).cloned() else {
                    return;
                };
                said.seen += 1;
                let more = said.answer(&command);
                said.script.extend(more);
            }
            let Some(body) = said.script.pop_front() else {
                continue;
            };
            if said.exited {
                continue;
            }
            match body["event"].as_str() {
                Some("turn_started") => said.turn = body["turn_id"].as_str().map(Into::into),
                Some("turn_ended") if body["turn_id"].as_str() != said.turn.as_deref() => continue,
                Some("turn_ended") => said.turn = None,
                Some("status") => said.exited = body["state"] == "exited",
                _ => {}
            }
            let raw = event(said.next, body);
            said.next += 1;
            let (peer, link) = (&self.scene.peer, &self.scene.link);
            if let Err(error) = peer.deliver(link, self.scene.c, &raw, 8) {
                said.trouble.push(format!("{error:?} at {raw}"));
            }
        }
    }
    fn quiet(&self) -> bool {
        let said = self.said.lock().unwrap();
        said.script.is_empty() && said.seen == self.scene.peer.commands().len()
    }
    fn sent(&self, command: &str) -> Vec<Value> {
        let mut all = self.scene.peer.commands().split_off(2);
        all.retain(|c| c["command"] == command);
        all
    }
}
impl Said {
    fn answer(&self, command: &Value) -> Vec<Value> {
        let id = command["command_id"].as_str().unwrap_or_default();
        match command["command"].as_str() {
            Some("prompt") => vec![
                json!({"event":"turn_started","turn_id":id,"command_id":id}),
                end_of(id, "EndTurn"),
            ],
            Some("cancel_turn" | "permission") => match &self.turn {
                Some(turn) => vec![end_of(turn, "Cancelled")],
                None => vec![],
            },
            Some("steer") => vec![
                json!({"event":"update","update":{"sessionUpdate":"cowboy_steering_result","cmid":id,"outcome":"injected"}}),
                end_of(self.turn.as_deref().unwrap_or_default(), "EndTurn"),
            ],
            Some("hibernate_session" | "drain_crashed_worker") => {
                vec![json!({"event":"status","state":"exited","detail":null})]
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}

/// On a thread of its own, as in the service. It can need what the operation
/// holds right now, and then it waits for it like there.
fn apart(stage: &Arc<Stage>, most: usize) {
    let (done, wait) = mpsc::channel();
    let stage = stage.clone();
    std::thread::spawn(move || {
        stage.report(most);
        drop(stage);
        let _ = done.send(());
    });
    let _ = wait.recv_timeout(Duration::from_millis(20));
}

fn command(case: &str, turn: &str) -> Value {
    match case {
        SEND => prompt(),
        STEER => {
            json!({"tag":"steer","session":SESSION,"operation":"edit","prompt":"one","text":"additional"})
        }
        STOP => stop(),
        APPROVE => {
            json!({"tag":"approve","session":SESSION,"operation":"ok","request":"rq","option":"yes","epoch":1,"sequence":1})
        }
        END => {
            json!({"tag":"end_worker","session":SESSION,"operation":"end","attempt_id":turn})
        }
        RESUME => resume(),
        EDIT => {
            json!({"tag":"replace","session":SESSION,"operation":"edit","prompt":"next","text":"changed"})
        }
        WITHDRAW => {
            json!({"tag":"withdraw","session":SESSION,"operation":"back","prompt":"next"})
        }
        _ => unreachable!(),
    }
}

/// How many calls there were. The reports come before call `at`: all that there
/// are then, or one before each call from there on.
async fn run_with(case: &'static str, at: usize, all: bool) -> Result<usize> {
    let stage = Arc::new(Stage::new(case).await?);
    let calls = Arc::new(AtomicUsize::new(0));
    let (to, count) = (stage.clone(), calls.clone());
    ledger::steps::each(Some(Box::new(move |_| {
        let n = count.fetch_add(1, SeqCst);
        if n == at || (!all && n > at) {
            apart(&to, if all { usize::MAX } else { 1 });
        }
    })));
    let svc = &stage.scene.lab.service;
    let (_stop, rx) = tokio::sync::watch::channel(false);
    let person = async {
        let ask = command(case, &stage.scene.turn);
        let (status, answer) = post(svc, ask.clone()).await?;
        let accepted = status.is_success();
        if !accepted {
            let Response::Problem(p) = &answer else {
                panic!("{answer:?}")
            };
            assert!(p.rule.starts_with("not accepted"), "{p:?}");
        }
        let (mut before, end) = (usize::MAX, Instant::now() + Duration::from_secs(8));
        let calls_made = loop {
            tokio::time::sleep(Duration::from_millis(15)).await;
            let now = calls.load(SeqCst);
            if now != before {
                before = now;
                continue;
            }
            if !stage.quiet() {
                // Whatever was not said by then comes now.
                let to = stage.clone();
                tokio::task::spawn_blocking(move || to.report(usize::MAX)).await?;
                continue;
            }
            ledger::steps::each(None);
            let page = history(svc).await?;
            let open = stage.scene.lab.db.unclaimed(0, 1)?;
            let busy = page["summary"]["activity"] != "idle" && !stage.said.lock().unwrap().exited;
            // An End is over when the worker is gone.
            let over = case != END || !accepted || stage.said.lock().unwrap().exited;
            if open.is_empty() && !busy && over && stage.quiet() {
                break now;
            }
            assert!(
                Instant::now() < end,
                "{case} {at} {all}: it does not go on, {} left, {}",
                open.len(),
                page["summary"]
            );
        };
        anyhow::Ok((accepted, answer, calls_made))
    };
    let (accepted, answer, made) = tokio::select! {
        biased;
        r = person => r?,
        r = svc.dispatch_until(&stage.scene.link, rx) => panic!("dispatcher ended: {r:?}"),
    };
    ledger::steps::each(None);
    let page = history(svc).await?;
    let said = format!(
        "{case} {at} {all}: {answer:?} {page} {:?}",
        stage.scene.peer.commands()
    );
    assert!(stage.said.lock().unwrap().trouble.is_empty(), "{said}");
    assert!(page["summary"]["issue"].is_null(), "{said}");
    let texts: Vec<_> = stage
        .sent("prompt")
        .iter()
        .map(|c| c["content"][0]["text"].as_str().unwrap().to_owned())
        .collect();
    let wanted: &[&str] = match (case, accepted) {
        (STEER | STOP | APPROVE | END, _) | (WITHDRAW, true) => &[],
        (EDIT, true) => &["changed"],
        (SEND, false) => &[],
        _ => &["next"],
    };
    assert_eq!(texts, wanted, "{said}");
    // Nothing but the steer itself ends the turn.
    assert_eq!(
        stage.sent("steer").len(),
        usize::from(case == STEER),
        "{said}"
    );
    assert!(
        stage.sent("permission").len() <= usize::from(case == APPROVE),
        "{said}"
    );
    let stops = stage.sent("cancel_turn").len();
    let most = usize::from(matches!(case, STOP | END | RESUME));
    assert!(stops <= most, "{said}");
    if case == END && accepted {
        assert!(stage.said.lock().unwrap().exited, "{said}");
    }
    Ok(made)
}

fn every_place(case: &'static str) -> Result<()> {
    let begun = Instant::now();
    let last = run(run_with(case, usize::MAX, true))?;
    // The reports change how many calls there are. Those after the last one
    // are only the looks of a dispatcher that has nothing to do.
    let next = AtomicUsize::new(0);
    std::thread::scope(|threads| {
        let all: Vec<_> = (0..4)
            .map(|_| {
                threads.spawn(|| -> Result<()> {
                    loop {
                        let n = next.fetch_add(1, SeqCst);
                        if n >= last * 2 {
                            return Ok(());
                        }
                        run(run_with(case, n / 2, n % 2 == 0))?;
                    }
                })
            })
            .collect();
        all.into_iter().try_for_each(|t| t.join().expect("a run"))
    })?;
    println!("{case}: {last} places in {:?}", begun.elapsed());
    Ok(())
}

macro_rules! between {
    ($($name:ident $case:ident),*) => {$(
        #[test]
        #[ignore = "staged Pack"]
        fn $name() -> Result<()> { every_place($case) }
    )*};
}
between!(
    reports_between_the_steps_of_a_send SEND,
    reports_between_the_steps_of_a_steer STEER,
    reports_between_the_steps_of_a_stop STOP,
    reports_between_the_steps_of_an_approval APPROVE,
    reports_between_the_steps_of_an_end END,
    reports_between_the_steps_of_a_resume RESUME,
    reports_between_the_steps_of_an_edit EDIT,
    reports_between_the_steps_of_a_withdrawal WITHDRAW
);

/// Text for a running turn that waits for its first byte. A report alone does
/// not refuse it. What was accepted in between does, with a report or without.
#[test]
#[ignore = "staged Pack"]
fn what_is_accepted_before_the_first_byte_of_a_steer_decides() -> Result<()> {
    let usage = || event(2, json!({"event":"context_usage","used":1,"size":2}));
    run(async {
        for frame in [true, false] {
            for (name, sent) in [
                ("nothing", true),
                (STOP, false),
                (END, false),
                ("trash", false),
                ("review", false),
                ("turn over", false),
            ] {
                let scene = Scene::with(true).await?;
                let svc = &scene.lab.service;
                call(svc, command(STEER, &scene.turn)).await?;
                let steer = svc.reserve(SESSION)?.expect("the steer");
                let id = steer.request().attempt.attempt_id.clone();
                let before = scene.peer.bytes();
                scene.peer.stall_after(before);
                let mut sending = std::pin::pin!(steer.send(&scene.link));
                std::future::poll_fn(|cx| {
                    assert!(sending.as_mut().poll(cx).is_pending());
                    std::task::Poll::Ready(())
                })
                .await;
                let row = |sql: &'static str| {
                    scene.lab.db.write_with(|tx| {
                        tx.execute(sql, [SESSION])?;
                        Ok(())
                    })
                };
                match name {
                    STOP | END => {
                        call(svc, command(name, &scene.turn)).await?;
                    }
                    "trash" => row("INSERT INTO service_trash VALUES(?,1)")?,
                    "review" => {
                        row("INSERT INTO service_unbound(session,worker,position) VALUES(?,'w',1)")?
                    }
                    "turn over" => scene.feed(&ended(2, &scene.turn)),
                    _ => {}
                }
                if frame && name != "turn over" {
                    scene.feed(&usage());
                }
                scene.peer.resume();
                let out = sending.await?;
                let said = format!("{name}, frame {frame}: {out:?}");
                let steers = (scene.peer.commands().iter())
                    .filter(|c| c["command"] == "steer")
                    .count();
                assert_eq!(steers, usize::from(sent), "{said}");
                if sent {
                    unknown(out);
                } else {
                    assert!(matches!(out, Outcome::NotWritten(_)), "{said}");
                    assert_eq!(scene.peer.bytes(), before, "{said}");
                    assert!(
                        matches!(scene.lab.receipt(&id), Some(Outcome::NotWritten(_))),
                        "{said}"
                    );
                }
            }
        }
        Ok(())
    })
}
