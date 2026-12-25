//! The prompts of a session whose old row in the main Store still has a queue or a
//! draft from before the move. Nobody may change that row, and it holds back no
//! prompt of the actor. The agent here is signed in, so prompts can leave.
use std::sync::Mutex;

use super::*;
use crate::core::{SessionMeta, StoreWrite};
use crate::server::background_jobs::retry_store_write;
use crate::server::claude_safety_tests::login;
use crate::server::client_commands::actor::{Admission, Place, submit};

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
fn signed_in(dir: &Path, machine: &Machine, queued: bool) {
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

async fn say(controller: &HubController, text: &str) {
    let (caller, cmid) = (RequestCaller::Person, Some(text.to_owned()));
    let content = (text.to_owned(), Vec::new());
    let said = submit(
        controller.state(),
        &caller,
        MOVED,
        content,
        cmid,
        Place::Back,
    );
    assert_eq!(said.await, Admission::Accepted);
}

/// The worker has this prompt as the only new one, and its turn ends.
async fn turn_of(controller: &HubController, machine: &Machine, text: &str, count: usize) {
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
            give(&controller, Rule::Pause { on: false }).await;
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

/// The record of a prompt is stored, and the process ends before the worker has it.
/// Or the record cannot be stored, and the prompt does not leave.
#[test]
fn a_prompt_of_an_actor_leaves_after_its_record_and_never_by_a_start() {
    for recorded in [true, false] {
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        signed_in(dir, &machine, false);
        process(async {
            let controller = runs(dir, &machine).await;
            shifts(&controller, dir, "home").await;
            let store = controller.store();
            if recorded {
                machine.lose_launches(true);
            } else {
                let broken = "CREATE TRIGGER no_record BEFORE INSERT ON settings
                    WHEN NEW.key LIKE '%in_flight%' BEGIN SELECT RAISE(ABORT,'broken'); END";
                store.execute_for_test(broken).await.unwrap();
            }
            say(&controller, "go").await;
            if recorded {
                until("its record is stored", async || {
                    let state = store.load_in_flight_prompt_state(MOVED).await.unwrap();
                    !state.prompts.is_empty()
                })
                .await;
            }
            nothing_leaves(&machine, 0).await;
            let state = store.load_in_flight_prompt_state(MOVED).await.unwrap();
            assert_eq!(!state.prompts.is_empty(), recorded);
            controller.end(End::Crash).await;
        });
        gone(dir);
        machine.lose_launches(false);
        let db = Connection::open(dir.join("matrix.sqlite")).unwrap();
        db.execute_batch("DROP TRIGGER IF EXISTS no_record")
            .unwrap();
        drop(db);
        process(async {
            let controller = runs(dir, &machine).await;
            nothing_leaves(&machine, 0).await;
            controller.end(End::Release).await;
        });
        gone(dir);
    }
}
