//! The prompts of a session whose old row in the main Store still has a queue or a
//! draft from before the move. Nobody may change that row, and it holds back no
//! prompt of the actor. The agent here is signed in, so prompts can leave.
use std::collections::HashMap;
use std::sync::Mutex;

use tokio::sync::mpsc::UnboundedReceiver;

use super::*;
use crate::agent_model::Status;
use crate::core::{SessionMeta, StoreWrite, settings_keys};
use crate::machine_protocol::{MACHINE_PROTOCOL_VERSION, MachineCommand};
use crate::matrix_session_rules::session::Stage;
use crate::server::background_jobs::retry_store_write;
use crate::server::claude_safety_tests::login;
use crate::server::client_ws;
use crate::server::session_actor::evidence::{Evidence, Sources};
use crate::store::preferences::faults::hit;

/// Every write that the writer of the main Store gave up, in any thread.
struct Refused;

static REFUSED: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Fields(String);

impl tracing::field::Visit for Fields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0 += &format!("{field}={value:?} ");
    }
}

impl tracing::Subscriber for Refused {
    fn enabled(&self, of: &tracing::Metadata<'_>) -> bool {
        *of.level() == tracing::Level::ERROR && of.target().contains("background_jobs")
    }

    fn event(&self, event: &tracing::Event<'_>) {
        let mut fields = Fields(String::new());
        event.record(&mut fields);
        REFUSED.lock().unwrap().push(fields.0);
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::Id {
        tracing::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::Id, _: &tracing::Id) {}
    fn enter(&self, _: &tracing::Id) {}
    fn exit(&self, _: &tracing::Id) {}
}

fn refused() -> Vec<String> {
    std::mem::take(&mut *REFUSED.lock().unwrap())
}

/// The session of an agent that is signed in, with what `prepared` leaves in it.
pub(super) fn signed_in(dir: &Path, machine: &Machine, queued: bool) {
    process(async {
        let controller = HubController::start(dir, machine).await;
        let profile = login::sign_in_to_codex(&controller.store()).await;
        let named = |meta: &mut SessionMeta| {
            meta.provider_account_id = profile.account_id.clone();
            meta.provider_auth_generation = Some(profile.generation);
        };
        controller.add_changed_session(CODEX, MOVED, named).await;
        controller.end(End::Release).await;
    });
    process(prepared(dir, machine, queued));
}

/// The worker went to sleep before the last Controller ended, so queued work may
/// start it again.
pub(super) fn asleep(dir: &Path) {
    let db = Connection::open(dir.join("matrix.sqlite")).unwrap();
    let key = format!("{}{MOVED}", settings_keys::SESSION_HIBERNATED_PREFIX);
    let stored = "INSERT INTO settings (key,value,updated_at_ms) VALUES (?,'true',1)
        ON CONFLICT(key) DO UPDATE SET value='true'";
    db.execute(stored, [key]).unwrap();
}

/// What a person does in the app, whoever has the session.
async fn person(controller: &HubController, command: Value) {
    let done = asked(controller, &RequestCaller::Person, command.clone()).await;
    assert!(done, "{command}");
}

/// Whether the command was taken.
pub(super) async fn asked(
    controller: &HubController,
    caller: &RequestCaller,
    mut command: Value,
) -> bool {
    command["session_id"] = json!(MOVED);
    let (who, mut held) = (owner(), HashMap::new());
    let (state, text) = (controller.state(), command.to_string());
    client_ws::handle_command(state, &who, caller, &text, &mut held, None).await
}

pub(super) async fn resume(controller: &HubController) {
    person(controller, json!({"type": "set_paused", "paused": false})).await;
}

/// The first prompt that waits, now.
pub(super) async fn send_now(controller: &HubController) {
    let (queue, _) = controller.hub().queue_and_drafts(MOVED, |_| true).unwrap();
    let id = queue[0].id.clone();
    let send = json!({"type": "request_send_queued", "id": id, "cmid": "now"});
    person(controller, send).await;
}

pub(super) async fn say(controller: &HubController, text: &str) {
    person(
        controller,
        json!({"type": "submit", "text": text, "cmid": text}),
    )
    .await;
}

/// The worker has this prompt as the only new one, and its turn ends.
pub(super) async fn turn_of(
    controller: &HubController,
    machine: &Machine,
    text: &str,
    count: usize,
) {
    assert!(
        machine.wait_for(count).await,
        "{}",
        controller.explain().await
    );
    let sent = machine.settled().await;
    assert_eq!((sent.len(), sent[count - 1].id.as_str()), (count, text));
    machine.echo(MOVED, text, text);
    machine.finish(MOVED);
    until("the turn ends", async || {
        controller.hub().handover_refusal(MOVED).is_none()
    })
    .await;
    let stored = controller.hub().store_barrier().unwrap().await;
    assert!(stored.unwrap().unwrap());
}

/// Two whole turns. The old row stays as it was at the move, byte for byte, and the
/// fence of the main Store refuses no write on the way.
fn two_turns(queued: bool) {
    let _ = tracing::subscriber::set_global_default(Refused);
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    signed_in(dir, &machine, queued);
    let rows = || {
        let (queue, drafts, _) = stored(dir);
        (queue, drafts)
    };
    let left = process(async {
        let controller = runs(dir, &machine).await;
        shifts(&controller, dir, "home").await;
        let left = rows();
        assert_eq!(left.0.contains("waits"), queued);
        assert!(left.1.contains("a draft"));
        refused();
        let first = if queued { "waits" } else { "go" };
        if queued {
            resume(&controller).await;
            nothing_leaves(&machine, 0).await;
            assert_eq!(items(&controller), waiting(), "a resume wakes nobody here");
            send_now(&controller).await;
        } else {
            say(&controller, first).await;
        }
        turn_of(&controller, &machine, first, 1).await;
        assert_eq!(rows(), left);
        say(&controller, "more").await;
        turn_of(&controller, &machine, "more", 2).await;
        assert_eq!(items(&controller), [Vec::new(), waiting()[1].clone()]);
        assert_eq!(rows(), left);
        assert_eq!(refused(), Vec::<String>::new());
        // The same writer would have said so here.
        let write = StoreWrite::UpdateTitle {
            session_id: MOVED.into(),
            title: "late".into(),
        };
        assert!(!retry_store_write(&controller.store(), &write).await);
        assert_eq!(refused().len(), 1);
        controller.end(End::Crash).await;
        left
    });
    gone(dir);
    assert_eq!(rows(), left);
    process(async {
        let controller = runs(dir, &machine).await;
        nothing_leaves(&machine, 2).await;
        shifts(&controller, dir, "main").await;
        assert_eq!(items(&controller), [Vec::new(), waiting()[1].clone()]);
        nothing_leaves(&machine, 2).await;
        controller.end(End::Release).await;
    });
    gone(dir);
}

#[test]
fn prompts_leave_once_from_a_session_that_moved_with_a_draft() {
    two_turns(false);
}

#[test]
fn prompts_leave_once_from_a_session_that_moved_with_a_queued_prompt() {
    two_turns(true);
}

/// A resume wakes a worker that sleeps, for the prompt that waits. A session that
/// ended in another way stays as it is until a person sends the prompt. An actor does
/// both as the Hub does.
#[test]
fn a_resume_wakes_only_a_sleeping_worker_alike_in_the_hub_and_with_an_actor() {
    for (home, sleeps) in [(false, true), (true, true), (false, false), (true, false)] {
        let case = format!("actor={home} sleeps={sleeps}");
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        signed_in(dir, &machine, true);
        if sleeps {
            asleep(dir);
        }
        process(async {
            let controller = runs(dir, &machine).await;
            if home {
                shifts(&controller, dir, "home").await;
            }
            nothing_leaves(&machine, 0).await;
            resume(&controller).await;
            if sleeps {
                assert!(machine.wait_for(1).await, "{case}");
            }
            let sent = machine.settled().await.len();
            assert_eq!(sent, usize::from(sleeps), "{case} after the resume");
            if !sleeps {
                assert_eq!(items(&controller), waiting(), "{case}");
                send_now(&controller).await;
                assert!(machine.wait_for(1).await, "{case}");
                let sent = machine.settled().await.len();
                assert_eq!(sent, 1, "{case} after \"send now\"");
            }
            controller.end(End::Release).await;
        });
        gone(dir);
    }
}

/// The message IDs of the prompts whose records the main Store has.
async fn records(controller: &HubController) -> Vec<Value> {
    let state = controller.store().load_in_flight_prompt_state(MOVED).await;
    let prompts = state.unwrap().prompts.into_iter();
    prompts.map(|row| row.prompt["cmid"].clone()).collect()
}

/// The record of a prompt is refused, so nothing of it left. The prompt goes back to
/// the queue with its worker alive, and leaves when a later Controller finds that
/// worker, once and with a record. An actor does this as the Hub does.
#[test]
fn a_prompt_whose_record_is_refused_leaves_once_after_a_restart_alike_in_the_hub() {
    for home in [false, true] {
        let case = format!("actor={home} recorded=false");
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        signed_in(dir, &machine, false);
        process(async {
            let controller = runs(dir, &machine).await;
            if home {
                shifts(&controller, dir, "home").await;
            }
            let broken = "CREATE TRIGGER no_record BEFORE INSERT ON settings
                WHEN NEW.key LIKE 'session_in_flight_prompts:%'
                BEGIN SELECT RAISE(ABORT,'broken'); END";
            controller.store().execute_for_test(broken).await.unwrap();
            say(&controller, "go").await;
            until("the worker starts", async || machine.launches() == 1).await;
            let sent = machine.settled().await.len();
            assert_eq!(sent, 0, "{case} before the restart");
            assert!(records(&controller).await.is_empty(), "{case}");
            assert_eq!(items(&controller)[0], ["go"], "{case}");
            controller.end(End::Crash).await;
        });
        gone(dir);
        let db = Connection::open(dir.join("matrix.sqlite")).unwrap();
        db.execute_batch("DROP TRIGGER no_record").unwrap();
        drop(db);
        process(async {
            let controller = runs(dir, &machine).await;
            assert!(machine.wait_for(1).await, "{case} after the restart");
            let sent = machine.settled().await.len();
            assert_eq!(sent, 1, "{case} after the restart");
            assert_eq!(records(&controller).await, ["go"], "{case}");
            controller.end(End::Release).await;
        });
        gone(dir);
    }
}

/// How far the ledger got with the effect of the prompt, and the step of the prompt
/// for its actor.
#[derive(Debug, PartialEq, Eq)]
struct InLedger {
    execution: String,
    outcome: String,
    may_have_sent: bool,
    step: Option<String>,
    /// Of the session, as its actor has it.
    status: Value,
}

pub(super) fn state_file(dir: &Path) -> PathBuf {
    state(dir).join("home.sqlite3")
}

fn in_ledger(dir: &Path) -> InLedger {
    let db = Connection::open(state_file(dir)).unwrap();
    let query = "SELECT execution, outcome, may_have_sent, (SELECT state FROM actors
        WHERE actor=?) FROM effects WHERE class=3 ORDER BY receipt DESC LIMIT 1";
    let read = db.query_row(query, [format!("session:{MOVED}")], |row| {
        let state: Vec<u8> = row.get(3)?;
        let state: Value = serde_json::from_slice(&state).unwrap();
        Ok(InLedger {
            execution: row.get(0)?,
            outcome: row.get(1)?,
            may_have_sent: row.get(2)?,
            step: sent_of(&state).and_then(|sent| Some(sent["stage"].as_str()?.to_lowercase())),
            status: state["state"]["state"]["status"].clone(),
        })
    });
    read.unwrap()
}

/// The prompt that left the queue, wherever the stored state has it.
fn sent_of(state: &Value) -> Option<&Value> {
    let fields = state.as_object()?;
    let here = fields.get("sent").filter(|sent| sent.is_object());
    here.or_else(|| fields.values().find_map(sent_of))
}

/// Until the record of a prompt is stored, whose worker never starts.
async fn record_without_a_worker(controller: &HubController, machine: &Machine) {
    machine.lose_launches(true);
    say(controller, "go").await;
    until("its record is stored", async || {
        records(controller).await == ["go"]
    })
    .await;
    // The Machine was asked for the worker, and no frame had the prompt.
    let sent = machine.settled().await.len();
    assert_eq!(sent, 0, "recorded=true before the restart");
    let commands = machine.commands();
    let has = |kind: &str| commands.iter().any(|command| command.starts_with(kind));
    assert!(has("ensure_session") && !has("prompt"), "{commands:?}");
}

/// The process that ends once the record is there: by a kill, or after the connection
/// is lost, when it is about to store that the prompt did not leave.
#[test]
#[ignore = "the child process of the two tests below"]
fn child() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let machine = Machine::default();
    process(async {
        let controller = runs(&dir, &machine).await;
        shifts(&controller, &dir, "home").await;
        record_without_a_worker(&controller, &machine).await;
        hit("after the record").unwrap();
        // The report that the start ended comes from another task, and may be stored
        // before the process ends. From here on it stays in this channel.
        let _unheard = if std::env::var("MATRIX_ACTOR_TEST_POINT").as_deref() == Ok("AfterSettle") {
            until("the actor has the start", async || {
                in_ledger(&dir).status == json!("starting")
            })
            .await;
            Some(controller.hub().listen_for_actors())
        } else {
            None
        };
        controller.disconnect();
        tokio::time::sleep(Duration::from_secs(60)).await;
        unreachable!("the process ends first");
    });
}

/// How the child process ends that has `variable` set to `point`.
fn ends_at(dir: &Path, variable: &str, point: &str) -> std::process::ExitStatus {
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&format!("{module}::child"), "--exact", "--ignored"])
        .env(DIR, dir)
        .env(variable, point)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    gone(dir);
    status
}

/// A kill between the record of a prompt and its frame. No start sends the prompt:
/// nobody can tell that it did not leave, so it becomes a draft.
#[test]
fn a_prompt_with_a_record_never_leaves_by_a_start_after_a_kill() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    signed_in(dir, &machine, false);
    let status = ends_at(dir, KILL_AT, "after the record");
    assert_eq!(status.signal(), Some(9), "{status}");
    becomes_a_draft(dir, &machine);
}

/// The connection is lost before any frame had the prompt, and the process ends before
/// the ledger has that. The next one cannot know it, so a person decides here too.
#[test]
fn a_prompt_whose_outcome_was_not_stored_becomes_a_draft_and_never_leaves_by_itself() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    signed_in(dir, &machine, false);
    let status = ends_at(dir, "MATRIX_ACTOR_TEST_POINT", "BeforeSettle");
    assert_eq!(status.code(), Some(73), "{status}");
    becomes_a_draft(dir, &machine);
}

/// The ledger lost the effect of the prompt, or nobody can read its outcome. Only a
/// stored "not applied" lets it go again, so nothing leaves.
#[test]
fn a_prompt_whose_outcome_is_missing_or_unreadable_never_leaves_by_itself() {
    let changes = [
        "DELETE FROM effects WHERE class=3",
        "UPDATE effects SET outcome='torn' WHERE class=3",
        "UPDATE effects SET execution='Stopped', outcome='torn' WHERE class=3",
        "UPDATE effects SET execution='Stopped', outcome='Unknown' WHERE class=3",
    ];
    in_pairs(changes, |change| {
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        signed_in(dir, &machine, false);
        let status = ends_at(dir, KILL_AT, "after the record");
        assert_eq!(status.signal(), Some(9), "{status}");
        let db = Connection::open(state(dir).join("home.sqlite3")).unwrap();
        db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        assert_eq!(db.execute(change, []).unwrap(), 1, "{change}");
        drop(db);
        process(async {
            let controller = runs(dir, &machine).await;
            // Some rounds of maintenance.
            tokio::time::sleep(Duration::from_secs(8)).await;
            let sent = machine.settled().await.len();
            assert_eq!(sent, 0, "{change}: {}", controller.explain().await);
            controller.end(End::Release).await;
        });
        gone(dir);
    });
}

/// The process before ended without an outcome for the prompt.
fn becomes_a_draft(dir: &Path, machine: &Machine) {
    let ended = in_ledger(dir);
    let step = Some("leaving".to_owned());
    assert_eq!((ended.execution.as_str(), ended.step), ("Running", step));
    assert_eq!(ended.outcome, "Unknown");
    assert!(ended.may_have_sent);
    process(async {
        let controller = runs(dir, machine).await;
        let sent = machine.settled().await.len();
        let after = in_ledger(dir);
        assert_eq!(sent, 0, "actor=true recorded=true after the restart");
        assert_eq!(after.execution, "Abandoned");
        let view = controller.hub().actor_view(MOVED).unwrap();
        assert_eq!(view.way.map(|way| way.stage), Some(Stage::Unconfirmed));
        // `serve` goes on looking for such prompts, once the Machine has said what it has.
        let (hub, store) = (controller.hub(), controller.store());
        let router = &controller.state().runtime_router;
        let from = Sources {
            hub: &hub,
            store: Some(&store),
            router,
        };
        let settled = |id: &str| (router.runtime(id)).is_some_and(|one| one.inventory_settled());
        let mut evidence = Evidence::default();
        until("the prompt is decided", async || {
            evidence.settle(&from, settled).await
        })
        .await;
        until("it is a draft", async || {
            let (queue, drafts) = (controller.hub())
                .queue_and_drafts(MOVED, |_| true)
                .unwrap();
            queue.is_empty() && drafts.len() == 2
        })
        .await;
        nothing_leaves(machine, 0).await;
        controller.end(End::Release).await;
    });
    gone(dir);
}

/// The Controller sees the Machine as connected, as in `serve`. Without that it does not
/// compare what the actors have with its workers in the first ten minutes.
fn sees_the_machine(controller: &HubController) -> UnboundedReceiver<MachineCommand> {
    let (commands, sent) = tokio::sync::mpsc::unbounded_channel();
    let (id, epoch) = (login::MACHINE.to_owned(), "epoch".to_owned());
    let control = &controller.state().machine_control;
    control.install(id, epoch, false, MACHINE_PROTOCOL_VERSION, commands);
    sent
}

/// The main Store has why the session waits.
fn waits_in_store(dir: &Path) -> bool {
    let db = Connection::open(dir.join("matrix.sqlite")).unwrap();
    let key = format!("{}{MOVED}", settings_keys::SESSION_RESOURCE_WAIT_PREFIX);
    let query =
        "SELECT EXISTS(SELECT 1 FROM settings WHERE key=? AND value LIKE '%Machine connection%')";
    db.query_row(query, [key], |row| row.get(0)).unwrap()
}

/// The connection to the Machine is lost instead, before any frame had the prompt, and
/// the process still stores that. The prompt certainly did not leave, so it waits for the
/// Machine, and the next process sends it, once. An actor does this as the Hub does.
#[test]
fn a_prompt_that_no_frame_had_leaves_once_after_a_lost_connection_alike_in_the_hub() {
    for home in [false, true] {
        let case = format!("actor={home}");
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        signed_in(dir, &machine, false);
        process(async {
            let controller = runs(dir, &machine).await;
            if home {
                shifts(&controller, dir, "home").await;
            }
            record_without_a_worker(&controller, &machine).await;
            controller.disconnect();
            // A crash does not wait for this: the case above is the other order.
            until("the end is stored", async || match home {
                true => in_ledger(dir).outcome == "NotApplied",
                // The row, and then why it waits. Without that nothing sends it.
                false => stored(dir).0.contains("\"go\"") && waits_in_store(dir),
            })
            .await;
            controller.end(End::Crash).await;
        });
        gone(dir);
        let commands = machine.commands();
        let prompts = commands.iter().filter(|one| one.starts_with("prompt"));
        assert_eq!(prompts.count(), 0, "{case}: {commands:?}");
        machine.lose_launches(false);
        process(async {
            let controller = runs(dir, &machine).await;
            // The actor may not have heard that the start of the worker ended.
            let _commands = sees_the_machine(&controller);
            let left = machine.wait_for(1).await;
            assert!(left, "{case}: {}", controller.explain().await);
            assert_eq!(machine.settled().await.len(), 1, "{case}");
            assert!(items(&controller)[0].is_empty(), "{case}");
            controller.end(End::Release).await;
        });
        gone(dir);
    }
}

/// The process ends after the ledger has that the prompt did not leave, and before the
/// actor hears that the start of its worker ended. Nothing repeats that report. The next
/// process compares the two once the Machine is there, and the prompt leaves, once.
#[test]
fn a_prompt_leaves_once_when_its_actor_never_heard_that_the_start_ended() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    signed_in(dir, &machine, false);
    let status = ends_at(dir, "MATRIX_ACTOR_TEST_POINT", "AfterSettle");
    assert_eq!(status.code(), Some(73), "{status}");
    let ended = in_ledger(dir);
    assert_eq!(
        (ended.outcome.as_str(), ended.status),
        ("NotApplied", json!("starting"))
    );
    process(async {
        let controller = runs(dir, &machine).await;
        // Until then it waits: for the actor a worker still starts.
        nothing_leaves(&machine, 0).await;
        let _commands = sees_the_machine(&controller);
        let left = machine.wait_for(1).await;
        assert!(left, "{}", controller.explain().await);
        // Some more rounds of maintenance.
        tokio::time::sleep(Duration::from_secs(8)).await;
        assert_eq!(machine.settled().await.len(), 1);
        assert!(items(&controller)[0].is_empty());
        controller.end(End::Release).await;
    });
    gone(dir);
}

/// The same loss while the Controller goes on, and then a stop. A worker runs when the
/// next Controller starts, so the prompt leaves: exactly once, as in the Hub.
#[test]
fn a_prompt_returned_by_a_lost_connection_meets_a_live_worker_alike_in_the_hub() {
    let sends = [false, true].map(|home| {
        let case = format!("actor={home}");
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        signed_in(dir, &machine, false);
        process(async {
            let controller = runs(dir, &machine).await;
            if home {
                shifts(&controller, dir, "home").await;
            }
            record_without_a_worker(&controller, &machine).await;
            controller.disconnect();
            until("the prompt is back in the queue", async || {
                items(&controller)[0] == ["go"]
            })
            .await;
            controller.end(End::Release).await;
        });
        gone(dir);
        machine.lose_launches(false);
        machine.launch_late();
        let sent = process(async {
            let controller = runs(dir, &machine).await;
            let hub = controller.hub();
            until(&format!("{case}: the worker is seen"), async || {
                let info = hub.session_info(MOVED).unwrap();
                !matches!(info.meta.status, Status::Exited | Status::Starting)
            })
            .await;
            let left = machine.wait_for(1).await;
            assert!(left, "{case}: {}", controller.explain().await);
            let sent = machine.settled().await.len();
            let waits = items(&controller)[0].len();
            assert_eq!(sent + waits, 1, "{case} {}", controller.explain().await);
            controller.end(End::Release).await;
            sent
        });
        gone(dir);
        sent
    });
    assert_eq!(sends, [1, 1], "the Hub, then the actor");
}
