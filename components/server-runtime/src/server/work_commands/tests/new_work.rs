//! New work of each kind, asked for through the Store as every caller does, with made-up
//! sessions that refuse, give a lease up, or lose a command or its answer.
use super::*;
use crate::{
    matrix_session_rules::work::{Answer, Command as ToSession, Look, Refusal, Seen},
    server::managed_calls::moved_session::tests::{Fake, Lost},
    store::{
        agent_api_operations::peer_watches::{
            PeerWatch, PeerWatchAdmission, PeerWatchAdmissionMode,
        },
        background_commands::{AdmitBackgroundCommandOutcome, BackgroundCommandState},
        session_fence::HAS_MOVED,
        workflows::{AdmitWorkflowOutcome, WorkflowState},
    },
};

#[derive(Clone, Default)]
struct Desks(Arc<Fake>);

impl Desk for Desks {
    async fn give(&self, session: &str, command: ToSession) -> Result<Option<Answer>> {
        self.0.give(session, command).await
    }

    async fn look(&self, session: &str, items: Look) -> Result<Seen> {
        self.0.look(session, items).await
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Got {
    New,
    Before,
    No,
    /// Its session is with an actor.
    Left,
}

const KINDS: [&str; 4] = ["bg", "w", "c", "p"];

/// Ask for the work `n` of this kind, for the `time`th time.
async fn ask(store: &Store, kind: &str, n: usize, time: usize) -> Result<Got> {
    let (operation, id) = (format!("{kind}-{n}"), format!("a-{kind}-{n}-{time}"));
    Ok(match kind {
        "bg" => {
            let new = AdmitBackgroundCommand {
                command_id: id,
                session_id: "a".into(),
                owner_user_id: "owner".into(),
                provider_account_id: String::new(),
                target_machine_id: "host-a".into(),
                operation_id: operation,
                args_hash: "h".into(),
                expected_clear_generation: None,
                command_preview: "run".into(),
                cwd: "/tmp".into(),
                deadline_ms: 100,
                now_ms: 30,
            };
            match store.admit_background_command(new).await? {
                AdmitBackgroundCommandOutcome::Admitted(_) => Got::New,
                AdmitBackgroundCommandOutcome::Replayed(_) => Got::Before,
                AdmitBackgroundCommandOutcome::Refused {
                    code: HAS_MOVED, ..
                } => Got::Left,
                AdmitBackgroundCommandOutcome::Refused { code, .. } => {
                    assert_eq!(code, "session_unavailable");
                    Got::No
                }
            }
        }
        "w" => {
            let mut new = workflow(&id, "a", 30);
            new.operation_id = operation;
            match store.admit_workflow(new).await? {
                AdmitWorkflowOutcome::Admitted(_) => Got::New,
                AdmitWorkflowOutcome::IdempotentReplay(_) => Got::Before,
                AdmitWorkflowOutcome::ParentMissingOrTrashed => Got::No,
                AdmitWorkflowOutcome::ParentHasMoved => Got::Left,
                other => panic!("{other:?}"),
            }
        }
        "c" => {
            let ids = ["a", id.as_str(), &format!("k{id}"), operation.as_str()];
            let (record, request) = managed_call(ids, "look", true, 30);
            match store.admit_managed_call(&record, &request).await {
                Ok(first) if first.call_id == id => Got::New,
                Ok(_) => Got::Before,
                Err(error) if error.to_string().contains("Trash") => Got::No,
                Err(error) if error.to_string() == HAS_MOVED => Got::Left,
                Err(error) => return Err(error),
            }
        }
        _ => {
            let new = PeerWatch {
                sender: "a".into(),
                target: "b".into(),
                prompt: operation,
                owner: None,
                kind: "submit".into(),
                started_at_ms: 1,
                generation: "g".into(),
                sender_created_at_ms: None,
                target_created_at_ms: None,
                terminal: None,
                reminders: String::new(),
            };
            let mode = PeerWatchAdmissionMode::Live;
            match store.admit_peer_watch(&new, mode).await? {
                PeerWatchAdmission::Admitted => Got::New,
                _ => Got::No,
            }
        }
    })
}

impl Moved {
    async fn count(&self, sql: &str) -> i64 {
        let ledger = self.home.service.ledger().await.unwrap();
        ledger
            .read(|db| Ok(db.query_row(sql, [], |row| row.get(0))?))
            .unwrap()
    }

    /// The rows of this kind that are not over.
    async fn open(&self, kind: &str) -> i64 {
        self.count(match kind {
            "bg" => "SELECT count(*) FROM core_tasks_commands WHERE active=1",
            "w" => "SELECT count(*) FROM core_workflows_runs WHERE held=1",
            "c" => "SELECT count(*) FROM core_calls_records WHERE active=1",
            _ => "SELECT count(*) FROM core_watches_rows",
        })
        .await
    }
}

async fn moved(dir: &Path) -> (Moved, Arc<Fake>) {
    let store = open_store(dir).await;
    for id in SESSIONS {
        store.insert_session(&session(id)).await.unwrap();
    }
    drop(store);
    let moved = start(dir).await;
    moved.move_all(dir).await;
    let desk = Desks::default();
    moved.connect_to(desk.clone()).await;
    (moved, desk.0)
}

#[tokio::test]
async fn new_work_needs_the_word_of_its_session() {
    let dir = tempfile::tempdir().unwrap();
    let (moved, desk) = moved(dir.path()).await;
    for kind in KINDS {
        desk.does(None, Some(Refusal::Trashed), false);
        assert_eq!(ask(&moved.store, kind, 0, 0).await.unwrap(), Got::No);
        assert_eq!(
            moved.open(kind).await,
            0,
            "{kind} of a session in the Trash"
        );
        desk.does(None, None, false);
        assert_eq!(ask(&moved.store, kind, 0, 1).await.unwrap(), Got::New);
        assert_eq!(moved.open(kind).await, 1);
        let held = desk.held();
        // A watch says only that it is there.
        let again = if kind == "p" { Got::New } else { Got::Before };
        assert_eq!(ask(&moved.store, kind, 0, 2).await.unwrap(), again);
        assert_eq!(moved.open(kind).await, 1);
        if kind != "p" {
            assert_eq!(desk.held(), held, "{kind} leaves no lease behind");
        }
        // The session gives the lease up before the work could start.
        desk.does(None, None, true);
        let late = ask(&moved.store, kind, 1, 0).await.unwrap();
        if kind == "c" {
            // The runner asks before it starts a call, and ends it.
            assert_eq!(late, Got::New);
            let call = moved.store.managed_call("a", "a-c-1-0").await.unwrap();
            let call = call.unwrap();
            assert!(!moved.store.managed_call_may_start(&call).await.unwrap());
        } else {
            assert_eq!(late, Got::No, "{kind}");
            assert_eq!(moved.open(kind).await, 1, "{kind} is over");
        }
        desk.does(None, None, false);
    }
    let told = moved.count("SELECT count(*) FROM core_notices_rows").await;
    assert_eq!(told, 0, "the caller knows it already");
    let run = moved.store.get_workflow_by_id("a-w-1-0").await.unwrap();
    assert_eq!(run.unwrap().state, WorkflowState::Failed);
    moved.stop().await;
}

/// Whatever gets lost, a repeat of the request finds the one that was recorded, and
/// only the session's word lets it start.
#[tokio::test]
async fn a_lost_answer_records_nothing_twice() {
    let dir = tempfile::tempdir().unwrap();
    let (moved, desk) = moved(dir.path()).await;
    let mut unclear = 0;
    for kind in KINDS {
        for at in 0..4 {
            for (which, lost) in [Lost::Command, Lost::Answer].into_iter().enumerate() {
                let n = 10 + 2 * at + which;
                let case = format!("{kind} {at} {lost:?}");
                let before = moved.open(kind).await;
                desk.does(Some((at, lost)), None, false);
                let first = ask(&moved.store, kind, n, 0).await;
                desk.does(None, None, false);
                unclear += usize::from(first.is_err());
                let again = ask(&moved.store, kind, n, 1).await.unwrap();
                assert_ne!(again, Got::No, "{case}");
                assert_eq!(moved.open(kind).await, before + 1, "{case}");
                let id = format!("a-{kind}-{n}-{}", usize::from(again == Got::New));
                match kind {
                    "c" => {
                        let call = moved.store.managed_call("a", &id).await.unwrap().unwrap();
                        assert!(moved.store.managed_call_may_start(&call).await.unwrap());
                    }
                    "bg" => {
                        let command = moved.store.background_command_by_id(&id).await.unwrap();
                        let command = command.unwrap();
                        assert_eq!(command.state, BackgroundCommandState::Starting, "{case}");
                        end(&moved.store, &id).await;
                    }
                    "w" => {
                        let sql = "UPDATE core_workflows_runs SET held=0";
                        let ledger = moved.home.service.ledger().await.unwrap();
                        let class = crate::actor_ledger::WriteClass::Control;
                        ledger
                            .core::<crate::store::workflows::ledger::WorkflowTables, _>(
                                class,
                                move |tx| Ok(tx.execute(sql, [])?),
                            )
                            .await
                            .unwrap();
                    }
                    _ => {}
                }
            }
        }
    }
    assert!(unclear > 6, "{unclear}");
    let started = "SELECT count(*) FROM effects";
    assert_eq!(moved.count(started).await, 0, "nobody has let one start");
    moved.stop().await;
}

/// So that the limits of a session do not count.
async fn end(store: &Store, id: &str) {
    let end = SettleBackgroundCommand {
        command_id: id.into(),
        state: Ended::Completed,
        cleanup_state: Cleanup::Confirmed,
        exit_code: Some(0),
        reason: None,
        output_preview: None,
        output_total_bytes: 0,
        output_truncated: false,
        finished_at_ms: 20,
        now_ms: 20,
        enqueue_notice: false,
        notice_text: None,
    };
    store.settle_background_command(end).await.unwrap();
}

/// While the domains are still in the main Store. Nothing begins for a session that
/// is with an actor, and what began before can end and be told.
#[tokio::test]
async fn a_session_that_left_begins_nothing_in_the_main_store() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_store(dir.path()).await;
    for id in SESSIONS {
        store.insert_session(&session(id)).await.unwrap();
    }
    for kind in KINDS {
        assert_eq!(ask(&store, kind, 0, 0).await.unwrap(), Got::New, "{kind}");
    }
    store.fence_session_for_test("a").await.unwrap();
    for kind in KINDS {
        // A watch only says which session has none.
        let refused = if kind == "p" { Got::No } else { Got::Left };
        assert_eq!(ask(&store, kind, 1, 0).await.unwrap(), refused, "{kind}");
    }
    assert!(store.managed_call("a", "a-c-1-0").await.unwrap().is_none());
    let begun = store.background_command_by_id("a-bg-1-0").await.unwrap();
    assert!(begun.is_none());
    assert!(store.get_workflow_by_id("a-w-1-0").await.unwrap().is_none());
    // A repeat finds the first one.
    for kind in ["bg", "w"] {
        assert_eq!(
            ask(&store, kind, 0, 1).await.unwrap(),
            Got::Before,
            "{kind}"
        );
    }
    let end = SettleBackgroundCommand {
        command_id: "a-bg-0-0".into(),
        state: Ended::Completed,
        cleanup_state: Cleanup::Confirmed,
        exit_code: Some(0),
        reason: None,
        output_preview: None,
        output_total_bytes: 0,
        output_truncated: false,
        finished_at_ms: 40,
        now_ms: 40,
        enqueue_notice: true,
        notice_text: Some("done".into()),
    };
    store.settle_background_command(end).await.unwrap();
    let told = "bg-command-notice:a-bg-0-0";
    let told = store.background_command_notice("a", told).await.unwrap();
    assert!(told.is_some());

    let back = "DELETE FROM settings WHERE key='session_ledger:session:a'";
    store.execute_for_test(back).await.unwrap();
    for kind in KINDS {
        assert_eq!(ask(&store, kind, 1, 1).await.unwrap(), Got::New, "{kind}");
    }
}
