//! What an execution recovery does with a notice that the actor of a session sent. The
//! Hub's store writer is there and never answers: an actor waits for none of its commits.
use super::*;
use crate::core::{
    ActorPrompt, ActorPromptEnd, ActorPromptWait, ActorView, Hub, PersistenceHealth, StoreReceiver,
    StoreSink,
};
use crate::prompt_origin::DeliveryOrigin;
use crate::remote_runtime::{RemoteRuntime, tests::snapshot};

const NOTICE: &str = "call-notice:n";

struct World {
    hub: Hub,
    runtime: Arc<RemoteRuntime>,
    wait: ActorPromptWait,
    command: String,
    _writes: StoreReceiver,
}

/// The notice waits in the connection of the Machine.
fn world() -> World {
    world_of("codex")
}

fn world_of(provider: &str) -> World {
    let (sink, writes) = StoreSink::channel(256, Arc::new(PersistenceHealth::default()));
    let hub = Hub::with_store(Some(sink));
    let text = |text: &str| text.to_owned();
    let origin = crate::model::SessionOrigin::Web;
    hub.create_local_session(
        text("s"),
        text(provider),
        text("/tmp"),
        text("t"),
        origin,
        false,
    );
    hub.show_actor("s", Some(ActorView::default()));
    let runtime = RemoteRuntime::for_test(hub.clone(), vec![snapshot("s")]);
    hub.set_status("s", Status::Running, None);
    let (_, wait) = hub.begin_actor_prompt("s", prompt()).unwrap();
    let content = vec![serde_json::json!({"type": "text", "text": "done"})];
    let command = runtime.prompt("s", content, Some(text(NOTICE)));
    assert_eq!(wait.command().as_ref(), Some(&command));
    World {
        hub,
        runtime,
        wait,
        command,
        _writes: writes,
    }
}

fn prompt() -> ActorPrompt {
    let text = |text: &str| text.to_owned();
    let by = DeliveryOrigin::controller(text("managed_call"));
    ActorPrompt {
        text: text("done"),
        content: Vec::new(),
        cmid: Some(text(NOTICE)),
        attempt: crate::core::attempt_cmid("s", 1, 1),
        epoch: 1,
        supervision: None,
        requested: false,
        origin: Some(by.clone()),
        trigger: by,
    }
}

impl World {
    fn nothing_in_the_hub(&self) {
        let (queue, drafts) = self.hub.own_rows("s");
        assert!(queue.is_empty() && drafts.is_empty());
        let pending = self.runtime.pending_for_test();
        let prompt = |command: &CoreCommand| matches!(command, CoreCommand::Prompt { .. });
        assert!(!pending.iter().any(prompt), "it can still leave");
    }
}

/// As for its other prompts, and as the Hub makes a draft of its own: nobody sends it
/// again by itself.
#[tokio::test]
async fn a_recovery_leaves_a_notice_uncertain_for_its_actor() {
    let mut world = world();
    let session = snapshot("s").launch.unwrap();
    world.runtime.retry_execution_recovery(session).unwrap();
    let end = world.wait.end.try_recv().expect("the actor hears it");
    assert!(matches!(end, ActorPromptEnd::Unconfirmed { .. }), "{end:?}");
    world.nothing_in_the_hub();
}

/// It waits again if no byte of it was written, and else it is uncertain.
#[tokio::test]
async fn an_aborted_recovery_gives_a_notice_back_to_its_actor() {
    for written in [false, true] {
        let mut world = world();
        let shared = &world.runtime.shared;
        let fence = RecoveryFence {
            id: 7,
            pre_recovery_epoch: "old".into(),
            state: RecoveryFenceState::Parking,
            command_id: None,
        };
        (shared.recovery_fences.lock()).insert("s".into(), fence);
        if written {
            let command = world.command.clone();
            shared.attempted_sends.lock().insert(command);
        }
        let before = HashMap::new();
        let abort = abort_failed_execution_recovery(shared, "s", 7, &before, "given up");
        let limit = std::time::Duration::from_secs(5);
        let abort = tokio::time::timeout(limit, abort).await;
        abort.expect("it waits for no commit of the Hub");
        let end = world.wait.end.try_recv().expect("the actor hears it");
        let uncertain = matches!(end, ActorPromptEnd::Unconfirmed { .. });
        let stays = matches!(end, ActorPromptEnd::Returned { passes: false, .. });
        assert_eq!((uncertain, stays), (written, !written), "{end:?}");
        world.nothing_in_the_hub();
    }
}

/// Offered again while it is on its way, it is not "not sent": it may leave any moment.
#[tokio::test]
async fn an_attempt_on_its_way_is_not_taken_twice() {
    let mut world = world();
    let again = world.hub.begin_actor_prompt("s", prompt());
    assert_eq!(again.err(), Some(crate::core::ATTEMPT_TAKEN));
    assert!(world.wait.end.try_recv().is_err(), "the first one goes on");
    assert_eq!(world.wait.command().as_ref(), Some(&world.command));
}

/// A worker that was replaced gives the notice back. Its actor hears it, and the Machine
/// keeps the return until the actor has stored it.
#[tokio::test(start_paused = true)]
async fn delivery_a1_g5_a_return_of_a_former_worker_reaches_the_actor() {
    for (provider, other) in [("codex", false), ("claude-code", false), ("codex", true)] {
        let mut world = world_of(provider);
        let shared = &world.runtime.shared;
        let mut now = snapshot("s");
        now.worker_epoch = "epoch-2".into();
        shared.workers.lock().insert("s".into(), now);
        let event = RuntimeEvent::UndeliveredPrompt {
            command_id: if other {
                "another".into()
            } else {
                world.command.clone()
            },
            cmid: Some(NOTICE.into()),
            content: Vec::new(),
            error: "not taken".into(),
        };
        let key = ("s".to_owned(), "epoch-1".to_owned());
        let settle = || settle_event_undelivered(shared, &key, 9, &event, false, None);
        let settled = settle().await;
        // Nobody stores here what the actor hears.
        let kept = provider == "codex" && !other;
        assert_eq!(settled.is_err(), kept, "{provider} {other}");
        assert_eq!(settle().await.is_err(), kept, "{provider} {other}");
        let end = world.wait.end.try_recv().ok();
        let expected = match &end {
            Some(ActorPromptEnd::Returned { passes: false, .. }) => kept,
            Some(ActorPromptEnd::Unconfirmed { .. }) => provider == "claude-code",
            None => other,
            _ => false,
        };
        assert!(expected, "{provider} {other}: {end:?}");
        let (queue, drafts) = world.hub.own_rows("s");
        assert!(queue.is_empty() && drafts.is_empty());
    }
}
