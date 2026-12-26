//! `task:<id>` beside the notices and a made-up session, compared with what the
//! main Store does with the same answers of the Machine.
use std::collections::HashMap;

use anyhow::Context as _;
use futures::future::BoxFuture;
use parking_lot::Mutex;
use tokio::sync::watch;

pub(super) mod browsers;
mod through;

use super::*;
use crate::actor_ledger::EffectOutcome;
use crate::machine_protocol::background_command::{
    Command as ToMachine, TerminalReport, TerminalStatus,
};
use crate::server::background_commands::rules;
use crate::server::task_actor::{
    self, TaskActor,
    commands::{Begin, Command as Task, NotStarted, START, Seen, Started},
    starts::{Start as KeptStart, Starts},
};
use crate::store::background_commands::{
    AdmitBackgroundCommand, AdmitBackgroundCommandOutcome as Admitted, BackgroundCleanupState,
    BackgroundCommandRecord as Record, BackgroundCommandState, completion_id_for_bg_command,
};
use crate::store::{Store, tasks::TaskTables, tasks::commands as task_rows};

/// What the Machine does with a start.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Start {
    Runs,
    Refused,
    /// No answer.
    Lost,
}

/// By command: the planned answer, and how often it was started.
type Planned = HashMap<String, (Option<Start>, usize)>;

/// Answers each start as planned, and counts them.
#[derive(Clone, Default)]
pub(super) struct Machine(Arc<Mutex<Planned>>);

impl EffectHandler for Machine {
    fn dispatch(&self, request: EffectRequest) -> BoxFuture<'_, Result<EffectReply>> {
        Box::pin(async move {
            let id = request.payload["command"].as_str().unwrap().to_owned();
            assert_eq!(request.actor, format!("task:{id}"));
            let start = {
                let mut all = self.0.lock();
                let (start, count) = all.get_mut(&id).unwrap();
                *count += 1;
                start.unwrap()
            };
            let (outcome, result) = match start {
                Start::Runs => (
                    EffectOutcome::Applied,
                    json!(Started {
                        started_at_ms: 11,
                        deadline_ms: 99
                    }),
                ),
                Start::Refused => (
                    EffectOutcome::NotApplied,
                    json!(NotStarted {
                        code: "machine_capacity".into(),
                        message: "full".into()
                    }),
                ),
                Start::Lost => anyhow::bail!("no answer"),
            };
            Ok(EffectReply {
                outcome,
                actual_minor: 0,
                result,
            })
        })
    }

    fn sends_prompt(&self) -> bool {
        false
    }
}

pub(super) async fn tasks_home(path: &Path) -> Result<Arc<Host>> {
    let host = home(path).await?.with_rust_actor(TaskActor);
    host.ledger().install_core::<TaskTables>()?;
    Ok(Arc::new(host))
}

pub(super) async fn say(host: &Host, op: &str, id: &str, task: Task) -> Result<task_actor::Reply> {
    let actor = format!("task:{id}");
    let turn = Turn {
        component: Some("tasks"),
        input: json!(task_actor::Command::Command(task)),
        ..request(host.ledger().epoch(), &actor, op, 0)
    };
    let reply = host.turn_reply(&turn, None).await?.reply;
    Ok(serde_json::from_value(reply.context("no reply")?)?)
}

fn command(host: &Host, id: &str) -> Option<task_rows::Entry> {
    host.ledger().read(|db| task_rows::one(db, id)).unwrap()
}

/// Send what is waiting to be sent, until every start has its outcome.
pub(super) async fn run_starts(host: &Arc<Host>, handler: impl EffectHandler) -> Result<()> {
    let handlers = EffectHandlers::default().with("tasks", START, handler);
    let (stop, stopped) = watch::channel(false);
    let running = tokio::spawn(host.clone().run_effects(handlers, stopped));
    let open = "SELECT count(*) FROM effects e LEFT JOIN effect_schedule s USING(effect_id)
        WHERE e.charged IS NULL AND coalesce(s.reported,0)=0";
    let done = async {
        while host.scalar(open) > 0 {
            // A lost start is looked at again after a while.
            host.ledger().write(WriteClass::Control, |home| {
                home.db()
                    .execute("UPDATE effect_schedule SET due_at_ms=0", [])?;
                Ok(())
            })?;
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        Ok::<_, anyhow::Error>(())
    };
    tokio::time::timeout(Duration::from_secs(30), done).await??;
    stop.send_replace(true);
    running.await?;
    Ok(())
}

/// Everything arrives, also the wake after a refused start.
async fn arrive(host: &Host) -> Result<()> {
    loop {
        due_now(host)?;
        host.ledger().write(WriteClass::Control, |home| {
            home.db().execute(
                "UPDATE deliveries SET due_at_ms=0 WHERE CAST(payload AS TEXT) LIKE '%\"unheard\"%'",
                [],
            )?;
            Ok(())
        })?;
        if host.deliver_due().await? == 0 {
            return Ok(());
        }
    }
}

/// Times of the clock differ between both sides.
fn without_clock(mut record: Record) -> Record {
    (record.created_at_ms, record.updated_at_ms) = (0, 0);
    record.finished_at_ms = record.finished_at_ms.map(|_| 0);
    record
}

fn text_without_clock(text: &str) -> String {
    text.split_whitespace()
        .filter(|word| !word.starts_with("duration_ms="))
        .collect::<Vec<_>>()
        .join(" ")
}

fn begin_as(session: &str, operation: &str, args: &str) -> Begin {
    Begin {
        session: session.into(),
        owner: "owner".into(),
        account: String::new(),
        machine: "host-b".into(),
        operation: operation.into(),
        args_hash: args.into(),
        clear_generation: 0,
        expected_clear_generation: None,
        refused: None,
        preview: format!("run {operation}"),
        cwd: "/tmp".into(),
        deadline_ms: 50,
    }
}

pub(super) async fn main_store(dir: &Path) -> Result<Store> {
    let url = format!("sqlite://{}?mode=rwc", dir.join("main.sqlite").display());
    let store = Store::connect(&url, dir.join("artifacts")).await?;
    store.migrate().await?;
    let session = crate::store::fixtures::session("s");
    store.insert_session(&session).await?;
    Ok(store)
}

pub(super) fn report(id: &str, status: TerminalStatus, clean: bool, step: usize) -> TerminalReport {
    TerminalReport {
        command_id: id.into(),
        session_id: "s".into(),
        status,
        exit_code: Some(i32::try_from(step).unwrap()),
        reason: step.is_multiple_of(2).then(|| "why".into()),
        cleanup_confirmed: clean,
        output_tail: if step.is_multiple_of(3) {
            String::new()
        } else {
            format!("out {step}")
        },
        output_total_bytes: step as u64,
        output_truncated: step.is_multiple_of(5),
        finished_at_ms: 1_000,
    }
}

/// Both sides, and what the test knows about them.
pub(super) struct Pair {
    store: Store,
    host: Arc<Host>,
    pub(super) machine: Machine,
    ids: Vec<String>,
    /// Those whose session was never asked to keep a lease for them.
    turns: usize,
}

impl Pair {
    pub(super) fn new(store: Store, host: Arc<Host>) -> Self {
        Self {
            store,
            host,
            machine: Machine::default(),
            ids: Vec::new(),
            turns: 0,
        }
    }

    /// Both sides have this command already.
    pub(super) fn knows(&mut self, id: &str) {
        self.ids.push(id.into());
        self.machine.0.lock().insert(id.into(), (None, 0));
    }

    async fn say(&mut self, id: &str, task: Task) -> Result<task_actor::Reply> {
        self.turns += 1;
        say(&self.host, &format!("op/{}", self.turns), id, task).await
    }

    async fn main(&self, id: &str) -> Result<Record> {
        let record = self.store.background_command_by_id(id).await?;
        record.context("not in the main Store")
    }

    async fn begin(&mut self, id: &str, operation: &str, args: &str) -> Result<()> {
        let new = begin_as("s", operation, args);
        let main = AdmitBackgroundCommand {
            command_id: id.into(),
            session_id: new.session.clone(),
            owner_user_id: new.owner.clone(),
            provider_account_id: new.account.clone(),
            target_machine_id: new.machine.clone(),
            operation_id: new.operation.clone(),
            args_hash: new.args_hash.clone(),
            expected_clear_generation: Some(0),
            command_preview: new.preview.clone(),
            cwd: new.cwd.clone(),
            deadline_ms: new.deadline_ms,
            now_ms: chrono::Utc::now().timestamp_millis(),
        };
        let main = self.store.admit_background_command(main).await?;
        let actor = self.say(id, Task::Begin(Box::new(new))).await?;
        match (main, actor) {
            (Admitted::Admitted(main), task_actor::Reply::Command(seen)) => {
                assert!(!seen.replayed);
                assert_eq!(without_clock(main), without_clock(seen.record));
                self.ids.push(id.into());
                self.machine.0.lock().insert(id.into(), (None, 0));
            }
            (Admitted::Replayed(main), task_actor::Reply::Command(seen)) => {
                assert!(seen.replayed);
                assert_eq!(without_clock(main), without_clock(seen.record));
            }
            (
                Admitted::Refused { code, message },
                task_actor::Reply::Refused {
                    code: actor,
                    message: text,
                },
            ) => assert_eq!((code, message), (actor.as_str(), text)),
            (main, actor) => panic!("{main:?} and {actor:?}"),
        }
        Ok(())
    }

    /// Send the start. The caller hears of a refusal, or it does not.
    async fn start(&mut self, id: &str, start: Start, hears: bool) -> Result<()> {
        let before = self.main(id).await?;
        let first = self.machine.0.lock()[id].0.is_none();
        let sends = first && before.state == BackgroundCommandState::Starting;
        if sends {
            self.machine.0.lock().get_mut(id).unwrap().0 = Some(start);
        }
        self.say(id, Task::Start).await?;
        if !sends {
            return Ok(());
        }
        let now = chrono::Utc::now().timestamp_millis();
        // The Machine is not asked about it meanwhile. An answer that says so
        // all the same changes nothing: the start itself will be refused.
        let asked = self
            .host
            .ledger()
            .read(|db| task_rows::to_reconcile(db, "host-b"))?;
        assert!(asked.iter().all(|record| record.command_id != id));
        let missing = Task::Missing {
            machine: "host-b".into(),
        };
        self.say(id, missing).await?;
        run_starts(&self.host, self.machine.clone()).await?;
        self.host.deliver_due().await?;
        match start {
            Start::Runs => {
                self.store
                    .mark_background_command_running(id, 11, 99, now)
                    .await?;
            }
            Start::Refused => {
                while command(&self.host, id).unwrap().starting {
                    self.host.deliver_due().await?;
                }
                if hears {
                    self.say(id, Task::Heard).await?;
                }
                let end = rules::refused(&before, "machine_capacity", "full", !hears, now);
                self.store.settle_background_command(end).await?;
            }
            Start::Lost => {}
        }
        arrive(&self.host).await
    }

    /// What a Machine or a caller says about a command that is known.
    pub(super) async fn hear(&mut self, id: &str, task: Task) -> Result<()> {
        let now = chrono::Utc::now().timestamp_millis();
        let record = self.main(id).await?;
        let end = match &task {
            Task::Running {
                machine,
                started_at_ms,
                deadline_ms,
            } => {
                if *machine == record.target_machine_id {
                    self.store
                        .mark_background_command_running(id, *started_at_ms, *deadline_ms, now)
                        .await?;
                }
                None
            }
            Task::Ended {
                machine,
                report,
                tell,
            } => (*machine == record.target_machine_id)
                .then(|| rules::reported(&record, (**report).clone(), *tell, now)),
            Task::Missing { .. } => Some(rules::missing(&record, now)),
            Task::Stopped { reason } => Some(rules::stopped(&record, reason.clone(), now)),
            Task::Stop => {
                self.store.mark_background_command_stopping(id, now).await?;
                None
            }
            Task::Clean => {
                self.store
                    .confirm_background_command_cleanup(id, now)
                    .await?;
                None
            }
            Task::Known { because } => {
                let reason = match because {
                    Because::Read => "result_read",
                    _ => "stopped_by_caller",
                };
                let notice = completion_id_for_bg_command(id);
                self.store
                    .mark_call_notice_consumed("s", &notice, reason, None, now)
                    .await?;
                None
            }
            _ => panic!("not about a known command"),
        };
        if let Some(end) = end {
            self.store.settle_background_command(end).await?;
        }
        self.say(id, task.clone()).await?;
        // The host may say it again.
        self.say(id, task).await?;
        Ok(())
    }

    /// Both sides have the same commands and notices, and the session has a
    /// lease for exactly those that still need it.
    pub(super) async fn compare(&self, case: &str) -> Result<BTreeSet<String>> {
        arrive(&self.host).await?;
        assert!(self.host.parked_deliveries(10)?.is_empty(), "{case}");
        let session = session(&self.host, "session:s");
        let mut seen = BTreeSet::new();
        for id in &self.ids {
            let main = self.main(id).await?;
            let actor = command(&self.host, id).unwrap();
            let held = main.is_held();
            seen.insert(format!("{:?}/{:?}", main.state, main.cleanup_state));
            assert_eq!(
                without_clock(actor.record),
                without_clock(main),
                "{case} {id}"
            );
            assert_eq!(session.ended.contains(id), !held, "{case} {id}: its lease");
            let notice = completion_id_for_bg_command(id);
            let main = self.store.background_command_notice("s", &notice).await?;
            let read = |db: &Connection| rows::one(db, "s", &notice);
            let actor = self.host.ledger().read(read)?;
            let of = |state: State, reason: Option<String>| (state, reason);
            assert_eq!(
                actor.map(|entry| of(entry.notice.state, entry.notice.reason)),
                main.as_ref()
                    .map(|notice| of(notice.state, notice.reason.clone())),
                "{case} {id}"
            );
            let texts = session.told.iter().filter(|(told, _)| *told == notice);
            let texts: Vec<_> = texts.map(|(_, text)| text_without_clock(text)).collect();
            let main = main.map(|notice| text_without_clock(&notice.notice_text));
            assert_eq!(texts, main.into_iter().collect::<Vec<_>>(), "{case} {id}");
            assert!(
                self.machine.0.lock()[id].1 <= 1,
                "{case} {id}: started twice"
            );
        }
        Ok(seen)
    }
}

fn anything(rng: &mut StdRng, step: usize, id: &str) -> Task {
    let machine = if rng.gen_bool(0.9) {
        "host-b"
    } else {
        "host-a"
    };
    let machine = machine.to_owned();
    let because = if rng.gen_bool(0.5) {
        Because::Read
    } else {
        Because::Stopped
    };
    match rng.gen_range(0..12) {
        0..=1 => Task::Running {
            machine,
            started_at_ms: 20,
            deadline_ms: 90,
        },
        2..=5 => {
            let status = [
                TerminalStatus::Completed,
                TerminalStatus::Failed,
                TerminalStatus::Expired,
                TerminalStatus::Stopped,
                TerminalStatus::Interrupted,
            ][rng.gen_range(0..5)];
            Task::Ended {
                machine,
                report: Box::new(report(id, status, rng.gen_bool(0.6), step)),
                tell: rng.gen_bool(0.7),
            }
        }
        6 => Task::Missing {
            machine: "host-b".into(),
        },
        7 => Task::Stopped {
            reason: "session_cleared".into(),
        },
        8..=9 => Task::Stop,
        10 => Task::Clean,
        _ => Task::Known { because },
    }
}

/// Any order of requests and answers, each of them repeated, with restarts.
#[tokio::test]
async fn a_command_does_what_it_does_today() -> Result<()> {
    let mut reached = BTreeSet::new();
    for seed in 0..25 {
        let mut rng = StdRng::seed_from_u64(seed);
        let (main, ledger) = (tempdir()?, tempdir()?);
        let store = main_store(main.path()).await?;
        let mut pair = Pair::new(store, tasks_home(ledger.path()).await?);
        for step in 0..45 {
            let picked = (!pair.ids.is_empty()).then(|| rng.gen_range(0..pair.ids.len()));
            let picked = picked.map(|at| pair.ids[at].clone());
            match (rng.gen_range(0..14), picked) {
                (0..=3, _) | (_, None) => {
                    let operation = format!("o{}", rng.gen_range(0..12));
                    let args = if rng.gen_bool(0.9) { "a" } else { "b" };
                    pair.begin(&format!("bg-{step}"), &operation, args).await?;
                }
                (4..=6, Some(id)) => {
                    let start = [Start::Runs, Start::Runs, Start::Refused, Start::Lost];
                    let start = start[rng.gen_range(0..4)];
                    pair.start(&id, start, rng.gen_bool(0.5)).await?;
                }
                (7, _) => {
                    pair.host.shutdown().await?;
                    let old =
                        std::mem::replace(&mut pair.host, tasks_home(tempdir()?.path()).await?);
                    drop(old);
                    pair.host = tasks_home(ledger.path()).await?;
                }
                (_, Some(id)) => {
                    let task = anything(&mut rng, step, &id);
                    pair.hear(&id, task).await?;
                    // A notice is taken back only after it was told.
                    arrive(&pair.host).await?;
                }
            }
        }
        reached.extend(pair.compare(&format!("seed {seed}")).await?);
        pair.host.shutdown().await?;
    }
    for state in [
        "Starting",
        "Running",
        "Stopping",
        "Completed",
        "Failed",
        "Expired",
        "Stopped",
        "Interrupted",
    ] {
        assert!(
            reached.iter().any(|seen| seen.starts_with(state)),
            "{state}: {reached:?}"
        );
    }
    Ok(())
}

/// A command that was stopped, or found missing, before its start went out
/// never starts. Neither does one whose start was asked for before.
#[tokio::test]
async fn a_command_starts_once_or_never() -> Result<()> {
    let dir = tempdir()?;
    let host = tasks_home(dir.path()).await?;
    let effects = || host.scalar("SELECT count(*) FROM effects");
    for (n, before) in [
        Task::Stop,
        Task::Missing {
            machine: "host-b".into(),
        },
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("bg-{n}");
        let new = Task::Begin(Box::new(begin_as("s", &id, "a")));
        say(&host, &format!("{n}/new"), &id, new).await?;
        say(&host, &format!("{n}/before"), &id, before).await?;
        say(&host, &format!("{n}/start"), &id, Task::Start).await?;
        assert_eq!(effects(), 0);
    }
    let new = Task::Begin(Box::new(begin_as("s", "once", "a")));
    say(&host, "new", "bg-once", new).await?;
    for n in 0..3 {
        say(&host, &format!("start/{n}"), "bg-once", Task::Start).await?;
    }
    assert_eq!(effects(), 1);
    let payload = "SELECT count(*) FROM effects WHERE CAST(payload AS TEXT) LIKE '%run once%'";
    assert_eq!(host.scalar(payload), 0, "the ledger never has the command");
    // No start of an earlier process is sent again.
    let machine = Machine::default();
    machine
        .0
        .lock()
        .insert("bg-once".into(), (Some(Start::Lost), 0));
    run_starts(&host, machine.clone()).await?;
    arrive(&host).await?;
    say(&host, "again", "bg-once", Task::Start).await?;
    assert_eq!(effects(), 1);
    assert_eq!(machine.0.lock()["bg-once"].1, 1);
    let entry = command(&host, "bg-once").unwrap();
    assert!(entry.asked && !entry.starting);
    assert_eq!(entry.record.state, BackgroundCommandState::Starting);
    let forgotten = say(&host, "forget", "bg-once", Task::Forget).await;
    assert!(forgotten.is_err(), "it may still run");
    host.shutdown().await?;
    Ok(())
}

/// A task speaks only about its own end, and only to its session.
#[test]
fn a_task_speaks_for_itself() {
    let untell = |id: &str, subject: &str| Command::Untell {
        notice: completion_id_for_bg_command(id),
        subject: subject.into(),
        because: Because::Read,
    };
    let may = task_actor::commands::may_say;
    assert!(may("task:bg-1", &untell("bg-1", "bg-1")));
    assert!(!may("task:bg-1", &untell("bg-2", "bg-2")));
    assert!(!may("task:bg-1", &untell("bg-1", "bg-2")));
    assert!(!may("session:bg-1", &untell("bg-1", "bg-1")));
    assert!(!may("task:bg-1", &Command::Forget));
    let ending = |kind, id: &str| Command::Tell {
        notice: completion_id_for_bg_command("bg-1"),
        subject: "bg-1".into(),
        text: "x".into(),
        source: NoticeSource::BackgroundCommand,
        clear_generation: 0,
        ends: Some(Work {
            kind,
            id: id.into(),
        }),
    };
    assert!(may("task:bg-1", &ending(WorkKind::Command, "bg-1")));
    assert!(!may("task:bg-1", &ending(WorkKind::Command, "other")));
    assert!(!may("task:bg-1", &ending(WorkKind::Call, "bg-1")));
}

#[test]
fn the_caller_sees_no_more_than_the_record() {
    let seen = Seen {
        record: crate::store::background_commands::rules::admitted(
            AdmitBackgroundCommand {
                command_id: "bg-1".into(),
                session_id: "s".into(),
                owner_user_id: "owner".into(),
                provider_account_id: String::new(),
                target_machine_id: "host-b".into(),
                operation_id: "o".into(),
                args_hash: "a".into(),
                expected_clear_generation: None,
                command_preview: "x".repeat(600),
                cwd: "/tmp".into(),
                deadline_ms: 1,
                now_ms: 0,
            },
            3,
        ),
        starting: false,
        changed: false,
        replayed: false,
    };
    assert_eq!(seen.record.command_preview.len(), 512);
    assert_eq!(seen.record.clear_generation, 3);
    assert_eq!(seen.record.cleanup_state, BackgroundCleanupState::Pending);
}

/// Sends what `Starts` has, and nothing else.
#[derive(Clone, Default)]
struct Sender {
    starts: Arc<Starts>,
    sent: Arc<Mutex<Vec<ToMachine>>>,
}

impl EffectHandler for Sender {
    fn dispatch(&self, request: EffectRequest) -> BoxFuture<'_, Result<EffectReply>> {
        Box::pin(async move {
            let id = request.payload["command"].as_str().unwrap();
            let (outcome, result) = match self.starts.take(id) {
                Ok(start) => {
                    self.sent.lock().push(start.command);
                    let started = Started {
                        started_at_ms: 11,
                        deadline_ms: 99,
                    };
                    (EffectOutcome::Applied, json!(started))
                }
                Err(why) => (EffectOutcome::NotApplied, json!(why)),
            };
            Ok(EffectReply {
                outcome,
                actual_minor: 0,
                result,
            })
        })
    }

    fn sends_prompt(&self) -> bool {
        false
    }
}

/// The Machine gets every byte of a long command. The cut text is only shown,
/// and after a restart nothing is started from it.
#[tokio::test]
async fn a_cut_command_is_never_started() -> Result<()> {
    let dir = tempdir()?;
    let mut host = tasks_home(dir.path()).await?;
    let text = format!("echo {} && echo the-end", "x".repeat(2_000));
    let start = |id: &str| ToMachine::Start {
        command_id: id.into(),
        session_id: "s".into(),
        account_id: String::new(),
        workspace_root: "/tmp".into(),
        source_path: None,
        cwd: None,
        command: text.clone(),
        deadline_ms: 50,
    };
    let sender = Sender::default();
    for id in ["bg-sent", "bg-unsent"] {
        if id == "bg-unsent" {
            run_starts(&host, sender.clone()).await?;
        }
        let kept = KeptStart {
            owner: "owner".into(),
            account: String::new(),
            machine: "host-b".into(),
            command: start(id),
            caller: tokio::sync::oneshot::channel().0,
        };
        sender.starts.keep(id, kept);
        let begin = Begin {
            preview: text.clone(),
            ..begin_as("s", id, "a")
        };
        let begin = Task::Begin(Box::new(begin));
        say(&host, &format!("{id}/new"), id, begin).await?;
        say(&host, &format!("{id}/start"), id, Task::Start).await?;
        let shown = command(&host, id).unwrap().record.command_preview;
        assert_eq!((shown.len(), text.starts_with(&shown)), (512, true));
    }
    assert_eq!(*sender.sent.lock(), [start("bg-sent")]);
    for part in [
        "effects WHERE CAST(payload AS TEXT)",
        "core_tasks_commands WHERE entry",
        "deliveries WHERE CAST(payload AS TEXT)",
    ] {
        let found = host.scalar(&format!("SELECT count(*) FROM {part} LIKE '%the-end%'"));
        assert_eq!(found, 0, "{part}");
    }

    host.shutdown().await?;
    drop(host);
    host = tasks_home(dir.path()).await?;
    let sender = Sender::default();
    run_starts(&host, sender.clone()).await?;
    arrive(&host).await?;
    assert!(sender.sent.lock().is_empty());
    let record = command(&host, "bg-unsent").unwrap().record;
    assert_eq!(record.state, BackgroundCommandState::Failed);
    let told = session(&host, SESSION).told;
    let [(notice, told)] = told.as_slice() else {
        panic!("{told:?}")
    };
    assert_eq!(*notice, completion_id_for_bg_command("bg-unsent"));
    assert!(told.contains("Background command bg-unsent finished with status=failed"));
    let why = "reason=not_dispatched: Matrix was restarted before this command was sent. \
               It did not run.";
    assert!(told.contains(why), "{told}");
    host.shutdown().await?;
    Ok(())
}
