//! Commands of an actor's session over the real start, the real Store, a real ledger
//! and a made-up Machine. A crash is a step that never ends: the next process knows
//! nothing of it, and finds only what is stored.
use std::{sync::Arc, time::Duration};

use parking_lot::Mutex;
use serde_json::json;
use tokio::sync::mpsc;

use super::*;
use crate::{
    core::SessionMark,
    machine_control::ConnectionToken,
    machine_protocol::{
        MACHINE_PROTOCOL_VERSION, MachineCommand, MachineEvent,
        background_command::{
            Capability, Command, ReconcileEntry, Response, TerminalReport, TerminalStatus,
        },
    },
    server::{
        background_commands::{
            CommandError, StartOutcome, StartParams, handle_terminal_report,
            reconcile::reconcile_machine, start_command, stop_command,
            withdraw_notice_for_result_read,
        },
        client_commands::actor::tests::{ACTOR, Desk, HUB},
        session_actor::commands::Fault,
    },
    store::background_commands::BackgroundCommandState as State,
};

const HOST: &str = "host-a";

/// What a Machine does with a start.
#[derive(Clone, Copy, PartialEq)]
pub(in crate::server) enum Says {
    Started,
    /// It starts the command, and nobody hears of it.
    Nothing,
}

pub(in crate::server) struct Machine {
    starts: Arc<Mutex<Vec<String>>>,
}

impl Machine {
    pub(in crate::server) fn connect(state: &Arc<AppState>, says: Says) -> Self {
        let (tx, told) = mpsc::unbounded_channel();
        let control = &state.machine_control;
        let version = MACHINE_PROTOCOL_VERSION;
        let connection = control.install(HOST.into(), "e".into(), false, version, tx);
        let ready = Capability {
            ready: true,
            max_concurrent: 4,
            detail: None,
        };
        control.set_background_commands_capability(&connection, Some(ready));
        let starts = Arc::<Mutex<Vec<String>>>::default();
        tokio::spawn(answer(
            Arc::clone(state),
            connection,
            told,
            Arc::clone(&starts),
            says,
        ));
        Self { starts }
    }

    pub(in crate::server) fn starts(&self) -> usize {
        self.starts.lock().len()
    }
}

async fn answer(
    state: Arc<AppState>,
    connection: ConnectionToken,
    mut told: mpsc::UnboundedReceiver<MachineCommand>,
    starts: Arc<Mutex<Vec<String>>>,
    says: Says,
) {
    while let Some(told) = told.recv().await {
        let MachineCommand::BackgroundCommand {
            request_id,
            request,
        } = told
        else {
            continue;
        };
        let response = match *request {
            Command::Start { command_id, .. } => {
                starts.lock().push(command_id.clone());
                if says == Says::Nothing {
                    continue;
                }
                Response::Started {
                    command_id,
                    started_at_ms: 5,
                    deadline_ms: i64::MAX,
                }
            }
            Command::Reconcile { expected_ids, .. } => {
                let entry = |id: String| {
                    if starts.lock().contains(&id) {
                        ReconcileEntry::Running {
                            command_id: id,
                            session_id: ACTOR.into(),
                            started_at_ms: 5,
                            deadline_ms: i64::MAX,
                            output_total_bytes: 0,
                        }
                    } else {
                        ReconcileEntry::NotFoundTombstoned { command_id: id }
                    }
                };
                Response::Reconciled {
                    entries: expected_ids.into_iter().map(entry).collect(),
                    all_manifests: Vec::new(),
                }
            }
            Command::Stop { command_id, .. } => Response::Stopped {
                terminal: Some(Box::new(report(&command_id, TerminalStatus::Stopped, true))),
                command_id,
                cleanup_confirmed: true,
            },
            Command::StopScope { .. } => Response::ScopeStopped {
                stopped_ids: starts.lock().clone(),
                all_confirmed: true,
            },
            _ => continue,
        };
        let said = MachineEvent::BackgroundCommandResponse {
            request_id,
            response: Box::new(response),
        };
        state.machine_control.record_remote(&connection, said);
    }
}

fn report(command: &str, status: TerminalStatus, clean: bool) -> TerminalReport {
    TerminalReport {
        command_id: command.into(),
        session_id: ACTOR.into(),
        status,
        exit_code: Some(0),
        reason: None,
        cleanup_confirmed: clean,
        output_tail: "done".into(),
        output_total_bytes: 4,
        output_truncated: false,
        finished_at_ms: 9,
    }
}

fn params(session: &str, operation: &str) -> StartParams {
    StartParams {
        session_id: session.into(),
        owner_user_id: "system".into(),
        provider_account_id: String::new(),
        target_machine_id: HOST.into(),
        workspace_root: "/w".into(),
        source_path: None,
        operation_id: operation.into(),
        command: "make".into(),
        cwd: None,
        timeout_seconds: 60,
        expected_clear_generation: None,
    }
}

async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let wait = async {
        while !done().await {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let limit = Duration::from_secs(20);
    tokio::time::timeout(limit, wait).await.expect(what);
}

/// Start a command, and get its ID.
pub(in crate::server) async fn run_in(state: &Arc<AppState>, session: &str, op: &str) -> String {
    match start_command(state, params(session, op)).await {
        Ok(StartOutcome::Running(record)) => record.command_id,
        other => panic!("{other:?}"),
    }
}

pub(in crate::server) async fn stops(state: &Arc<AppState>, session: &str, command: &str) {
    let stopped = stop_command(state, session, command, "test").await;
    assert_eq!(stopped.unwrap().state, State::Stopped);
}

pub(in crate::server) async fn ends(state: &Arc<AppState>, command: &str) {
    let done = report(command, TerminalStatus::Completed, true);
    let ended = handle_terminal_report(state, HOST, done, true).await;
    assert_eq!(ended.unwrap().state, State::Completed);
}

pub(in crate::server) async fn reads(state: &Arc<AppState>, session: &str, command: &str) {
    withdraw_notice_for_result_read(state, session, command).await;
}

pub(in crate::server) fn notice_of(command: &str) -> String {
    completion_id_for_bg_command(command)
}

struct Case {
    desk: Desk,
    machine: Machine,
}

impl Case {
    async fn new(says: Says) -> Self {
        let mut desk = Desk::new("codex").await;
        // What is for the session stays in its queue.
        assert!(
            desk.ask(ACTOR, &json!({"type": "set_paused", "paused": true}))
                .await
        );
        let state = &desk.fixture.state;
        let store = state.store.as_ref().unwrap();
        store.fence_session_for_test(ACTOR).await.unwrap();
        let moved = "UPDATE settings SET value='{\"state\":\"moved\",\"generation\":1}' \
                     WHERE substr(key, 1, 15)='session_ledger:'";
        store.execute_for_test(moved).await.unwrap();
        let machine = Machine::connect(state, says);
        Self { desk, machine }
    }

    fn state(&self) -> &Arc<AppState> {
        &self.desk.fixture.state
    }

    fn store(&self) -> &Store {
        self.state().store.as_ref().unwrap()
    }

    async fn start(&self, operation: &str) -> Result<StartOutcome, CommandError> {
        start_command(self.state(), params(ACTOR, operation)).await
    }

    async fn running(&self) -> Record {
        match self.start("operation").await {
            Ok(StartOutcome::Running(record)) => record,
            other => panic!("{other:?}"),
        }
    }

    /// The start gets to the step that never ends, and the process with it.
    async fn dies(&self, faults: &[Fault]) {
        self.desk.fail(faults);
        let died = self.desk.commands.died.notified();
        let state = Arc::clone(self.state());
        let start =
            tokio::spawn(async move { start_command(&state, params(ACTOR, "operation")).await });
        tokio::time::timeout(Duration::from_secs(20), died)
            .await
            .expect("it dies");
        start.abort();
        self.state()
            .background_commands
            .inflight_starts
            .lock()
            .clear();
    }

    /// What the next process does first, and again 30 s later.
    async fn next_process(&self) {
        for _ in 0..2 {
            follow_all(self.state()).await;
            reconcile_machine(self.state(), HOST, false).await;
        }
        follow_all(self.state()).await;
    }

    fn leases(&self) -> i64 {
        self.desk
            .scalar("SELECT COUNT(*) FROM core_session_leases WHERE state<>'ended'")
    }

    async fn no_lease(&self) {
        until("the lease ends", async || self.leases() == 0).await;
    }

    async fn rows(&self) -> Vec<Record> {
        let rows = self.store().list_background_commands(ACTOR, None, 50);
        rows.await.unwrap()
    }

    /// The notices in the queue of the session.
    fn queued(&self) -> Vec<String> {
        let value = self.desk.value(ACTOR);
        let rows = value["queue"].as_array().unwrap().iter();
        rows.map(|row| row["cmid"].as_str().unwrap().to_owned())
            .collect()
    }

    async fn notice(&self, command: &str) -> Option<(NoticeDeliveryState, Option<String>)> {
        let id = completion_id_for_bg_command(command);
        let notice = self.store().background_command_notice(ACTOR, &id).await;
        notice.unwrap().map(|notice| (notice.state, notice.reason))
    }

    async fn ends(&self, command: &str) {
        ends(self.state(), command).await;
    }
}

#[tokio::test]
async fn a_command_starts_with_a_lease_and_its_end_is_told_once() {
    let case = Case::new(Says::Started).await;
    let record = case.running().await;
    assert_eq!((case.machine.starts(), case.leases()), (1, 1));
    // The same request again is the same command.
    let again = case.start("operation").await;
    assert!(
        matches!(again, Ok(StartOutcome::Replayed(first)) if first.command_id == record.command_id)
    );
    case.next_process().await;
    assert_eq!((case.machine.starts(), case.leases()), (1, 1));

    let id = record.command_id;
    case.ends(&id).await;
    case.no_lease().await;
    let notice = completion_id_for_bg_command(&id);
    // The Machine reports an end more than once.
    case.ends(&id).await;
    case.next_process().await;
    assert_eq!(case.queued(), [notice]);
    assert_eq!(
        case.notice(&id).await,
        Some((NoticeDeliveryState::Enqueued, None))
    );
    assert_eq!(case.machine.starts(), 1);
}

/// Before and after each commit of a start, also between the row and the lease.
#[tokio::test]
async fn a_crash_at_any_step_of_a_start_starts_nothing_and_leaves_no_lease() {
    use Fault::{DiesAfter, DiesBefore, Nothing};
    for (faults, recorded) in [
        (&[DiesBefore][..], false),
        (&[DiesAfter], false),
        (&[Nothing, DiesBefore], true),
        (&[Nothing, DiesAfter], true),
    ] {
        let case = Case::new(Says::Started).await;
        case.dies(faults).await;
        assert_eq!(case.rows().await.len(), usize::from(recorded), "{faults:?}");
        case.next_process().await;
        case.no_lease().await;
        assert_eq!(case.machine.starts(), 0, "{faults:?}");
        let told = case.queued().len();
        assert_eq!(told, usize::from(recorded), "the agent hears of a loss");
        for row in case.rows().await {
            assert_eq!(row.state, State::Failed);
        }
        case.next_process().await;
        assert_eq!((case.queued().len(), case.machine.starts()), (told, 0));
    }
}

/// The Machine has the start, and the Controller ends before it hears so.
#[tokio::test]
async fn a_start_without_an_answer_is_found_and_not_given_again() {
    let case = Case::new(Says::Nothing).await;
    let state = Arc::clone(case.state());
    let start =
        tokio::spawn(async move { start_command(&state, params(ACTOR, "operation")).await });
    until("the start leaves", async || case.machine.starts() == 1).await;
    start.abort();
    let starts = &case.state().background_commands.inflight_starts;
    starts.lock().clear();
    case.next_process().await;
    let rows = case.rows().await;
    assert_eq!(rows[0].state, State::Running);
    assert_eq!((case.machine.starts(), case.leases()), (1, 1));
}

/// Before and after the commit in which the session takes the notice.
#[tokio::test]
async fn a_crash_while_an_end_is_told_tells_it_once() {
    for fault in [
        Fault::DiesBefore,
        Fault::DiesAfter,
        Fault::Before,
        Fault::After,
    ] {
        let case = Case::new(Says::Started).await;
        let id = case.running().await.command_id;
        case.desk.fail(&[fault]);
        case.ends(&id).await;
        until("the step is tried", async || {
            case.desk.commands.faults.lock().is_empty()
        })
        .await;
        case.next_process().await;
        case.no_lease().await;
        let notice = completion_id_for_bg_command(&id);
        assert_eq!(case.queued(), [notice], "{fault:?}");
    }
}

/// An end is kept for a session that nobody has, and told when its actor may act.
#[tokio::test]
async fn an_end_waits_while_the_session_is_held_or_moves() {
    for mark in [
        SessionMark::Moving,
        SessionMark::Unavailable("somebody has to look".into()),
    ] {
        let case = Case::new(Says::Started).await;
        let id = case.running().await.command_id;
        let hub = &case.state().hub;
        hub.mark_session(ACTOR, mark);
        case.ends(&id).await;
        case.next_process().await;
        assert!(case.queued().is_empty());
        assert_eq!(case.leases(), 1);
        let kept = Some((NoticeDeliveryState::Enqueued, None));
        assert_eq!(case.notice(&id).await, kept);
        let refused = case.start("another").await;
        assert!(matches!(refused, Err(CommandError::Refused { .. })));
        assert_eq!(case.machine.starts(), 1);

        hub.mark_session(ACTOR, SessionMark::Moved);
        case.next_process().await;
        case.no_lease().await;
        assert_eq!(case.queued().len(), 1);
        assert_eq!(case.notice(&id).await, kept);
    }
}

/// The start cannot read the ledger, so nobody knows whose session it is.
#[tokio::test]
async fn nobody_starts_or_tells_anything_while_every_session_is_held() {
    let case = Case::new(Says::Started).await;
    let id = case.running().await.command_id;
    let hub = &case.state().hub;
    hub.hold_every_session("the ledger is gone".into());
    case.ends(&id).await;
    case.next_process().await;
    assert!(case.queued().is_empty());
    let kept = Some((NoticeDeliveryState::Enqueued, None));
    assert_eq!(case.notice(&id).await, kept);
    for session in [ACTOR, HUB] {
        assert_eq!(hub.work_owner(session), WorkOwner::Nobody);
        let refused = start_command(case.state(), params(session, "another")).await;
        assert!(refused.is_err(), "{refused:?}");
    }
    assert_eq!(case.machine.starts(), 1);
}

/// An old copy can say that a command has not started yet. It never starts again, and
/// while restored sessions wait nobody asks the Machine to clean up after it.
#[tokio::test]
async fn delivery_a5_a_restored_command_is_neither_started_nor_cleaned_up() {
    let case = Case::new(Says::Started).await;
    case.running().await;
    assert_eq!(case.machine.starts(), 1);
    let old = "UPDATE background_commands SET state='starting'";
    case.store().execute_for_test(old).await.unwrap();
    let before = case.rows().await;
    case.store().suppose_restored(&[ACTOR]);
    case.next_process().await;
    assert_eq!(case.machine.starts(), 1);
    assert_eq!(case.rows().await, before);
    // Somebody has released all of it, and it is still not started.
    case.store().suppose_restored(&[]);
    case.next_process().await;
    assert_eq!(case.machine.starts(), 1);
}

#[tokio::test]
async fn a_result_that_was_read_takes_the_notice_back() {
    let case = Case::new(Says::Started).await;
    let id = case.running().await.command_id;
    case.ends(&id).await;
    until("it is told", async || case.queued().len() == 1).await;
    withdraw_notice_for_result_read(case.state(), ACTOR, &id).await;
    let read = Some((NoticeDeliveryState::Consumed, Some("result_read".into())));
    assert_eq!(case.notice(&id).await, read);
    case.next_process().await;
    assert!(case.queued().is_empty());
    case.no_lease().await;
}

#[tokio::test]
async fn a_stop_ends_the_lease_and_tells_nobody() {
    let case = Case::new(Says::Started).await;
    let id = case.running().await.command_id;
    let stopped = stop_command(case.state(), ACTOR, &id, "test").await;
    assert_eq!(stopped.unwrap().state, State::Stopped);
    case.no_lease().await;
    case.next_process().await;
    assert!(case.queued().is_empty());
}

/// What the process left behind keeps the session from being deleted, but the agent
/// hears of the end at once.
#[tokio::test]
async fn the_lease_lasts_until_the_command_is_cleaned_up() {
    let case = Case::new(Says::Started).await;
    let id = case.running().await.command_id;
    let done = report(&id, TerminalStatus::Completed, false);
    handle_terminal_report(case.state(), HOST, done, true).await;
    follow(case.state(), ACTOR, &id).await.unwrap();
    let cleaning = "SELECT COUNT(*) FROM core_session_leases WHERE state='cleanup'";
    until("the lease says so", async || {
        case.desk.scalar(cleaning) == 1
    })
    .await;
    assert_eq!(case.queued().len(), 1);
    let clean = case
        .store()
        .confirm_background_command_cleanup(&id, now_ms());
    assert!(clean.await.unwrap());
    case.next_process().await;
    case.no_lease().await;
    assert_eq!(case.queued().len(), 1);
}

/// The session of the Hub beside it has the way of today, without a lease.
#[tokio::test]
async fn a_session_of_the_hub_has_no_lease() {
    let case = Case::new(Says::Started).await;
    let started = start_command(case.state(), params(HUB, "operation")).await;
    let Ok(StartOutcome::Running(record)) = started else {
        panic!("{started:?}")
    };
    let all = "SELECT COUNT(*) FROM core_session_leases";
    assert_eq!(case.desk.scalar(all), 0);
    case.state().hub.set_paused(HUB, true);
    case.ends(&record.command_id).await;
    let queue = || case.state().hub.queue_and_drafts(HUB, |_| true).unwrap().0;
    until("the Hub queues it", async || queue().len() == 1).await;
    case.next_process().await;
    assert_eq!((queue().len(), case.desk.scalar(all)), (1, 0));
}

/// A session that is deleted for good must come back to the Hub first.
#[tokio::test]
async fn a_deletion_ends_the_commands_and_drops_their_notices() {
    let case = Case::new(Says::Started).await;
    let ended = case.running().await.command_id;
    case.ends(&ended).await;
    until("it is told", async || case.queued().len() == 1).await;
    assert!(case.start("another").await.is_ok());
    assert_eq!(case.leases(), 1);
    give_up(case.state(), ACTOR).await.unwrap();
    case.no_lease().await;
    assert!(case.queued().is_empty());
    let waiting = case.store().waiting_notices(ACTOR).await.unwrap();
    assert!(waiting.is_empty(), "{waiting:?}");
}
