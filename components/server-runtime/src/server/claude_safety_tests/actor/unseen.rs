//! An actor stores first that a prompt leaves, and tells the Hub then. Whoever asks
//! the Hub in between whether the session is idle hears yes. That costs no prompt: a
//! prompt leaves only once the Hub gave it the session's slot, and the Hub decides
//! about the slot and about a new worker under one lock.
use super::*;
use crate::{
    core::{ActorView, NamedReleaseCarry},
    supervisor::ProviderGeneration,
};

const S: &str = "s";
const NEW: &str = "1.0.1";

struct Scene {
    machine: Machine,
    hub: HubController,
    host: Arc<Host>,
    /// What the Hub knew before the prompt left.
    before: ActorView,
    request: EffectRequest,
    _directory: tempfile::TempDir,
}

impl Scene {
    /// A session of Claude whose worker is idle. Its actor has stored that "a"
    /// leaves, and the Hub has not heard of it.
    async fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let hub = HubController::start(directory.path(), &machine).await;
        hub.add_session(S).await;
        hub.submit(S, "first", "first").await;
        assert!(machine.wait_for(1).await, "{}", hub.explain().await);
        machine.echo(S, "first", "first");
        machine.finish(S);
        until("its turn is over", || {
            machine.unread(S) == 0
                && hub.hub().status(S) == Some(crate::core::Status::Running)
                && !hub.hub().session_has_in_flight_prompt(S)
        })
        .await;
        let host = home_of(directory.path(), Some(hub.hub())).await;
        let command = Command::Begin {
            identity: Identity::default(),
            status: Status::Running,
            settings: Settings::default(),
        };
        give(&host, S, "begin", &command).await;
        let before = hub.hub().actor_view(S).unwrap();
        let request = decided(&host, S, "a").await;
        let scene = Self {
            machine,
            hub,
            host,
            before,
            request,
            _directory: directory,
        };
        assert!(scene.hub.hub().session_has_in_flight_prompt(S));
        scene.unseen();
        assert!(!scene.hub.hub().session_has_in_flight_prompt(S));
        scene
    }

    fn unseen(&self) {
        self.hub.hub().show_actor(S, Some(self.before.clone()));
    }

    /// The automatic change to a newer release, from where it has looked for one.
    fn update(&self) -> Result<(), String> {
        let meta = self.hub.hub().session_info(S).unwrap().meta;
        let digest = format!("sha256:{}", "b".repeat(64));
        let carry = NamedReleaseCarry {
            session_id: S.into(),
            auth_generation: meta.provider_auth_generation.unwrap(),
            version: NEW.into(),
            digest: digest.clone(),
        };
        let target = ProviderGeneration {
            account_id: Some(&meta.provider_account_id),
            version: NEW,
            digest: &digest,
            auth_generation: meta.provider_auth_generation,
            behavior: meta.provider_behavior.as_ref(),
        };
        let supervisor = &self.hub.state().supervisor;
        supervisor.reload_session_provider(&meta, target, true, Some(&carry))
    }

    fn release(&self) -> String {
        let launch = self.machine.launched(S).unwrap();
        launch.provider_version
    }

    /// How often each prompt reached a worker, once nothing more arrives.
    async fn sent(&self) -> Vec<String> {
        assert_eq!(self.machine.overlapping(), 0);
        let sent = self.machine.settled().await;
        sent.into_iter().map(|prompt| prompt.id).collect()
    }
}

async fn until(what: &str, done: impl Fn() -> bool) {
    for _ in 0..1_500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{what}");
}

/// The worker is replaced in between. The prompt that was about to leave comes back
/// as certainly not sent, and goes once, to the new worker.
#[tokio::test]
async fn a_worker_replaced_before_the_hub_hears_of_a_prompt_costs_no_prompt() {
    let scene = Scene::new().await;
    // Nobody hears yet that the new worker is ready.
    scene.machine.hold_events(true);
    scene.machine.answer_commands(true);
    scene.update().unwrap();
    assert_eq!(
        scene.hub.hub().status(S),
        Some(crate::core::Status::Starting)
    );
    let prompts = handler(&scene.hub, &scene.host);
    let reply = ask(&prompts, copy(&scene.request)).await;
    assert_eq!(reply.outcome, EffectOutcome::NotApplied, "{reply:?}");
    assert_eq!(reply.result[PASSES], json!(true), "{reply:?}");
    assert_eq!(scene.sent().await, ["first"]);

    // Now it is heard.
    scene.machine.send_held(S);
    until("the new worker runs", || {
        scene.hub.hub().status(S) == Some(crate::core::Status::Running) && scene.release() == NEW
    })
    .await;
    assert_eq!(scene.sent().await, ["first"], "nothing goes by itself");
    let request = again(&scene.host, S, Origin::Owner).await;
    let reply = ask(&prompts, request).await;
    assert_eq!(reply.outcome, EffectOutcome::Applied, "{reply:?}");
    assert_eq!(scene.sent().await, ["first", "a"]);
    assert_eq!(scene.machine.launches(), 2);
    drop(prompts);
    scene.hub.end(End::Release).await;
}

/// The new worker is ready before anybody offers the prompt.
#[tokio::test]
async fn a_prompt_offered_after_the_change_goes_to_the_new_worker() {
    let scene = Scene::new().await;
    scene.update().unwrap();
    until("the new worker runs", || {
        scene.hub.hub().status(S) == Some(crate::core::Status::Running) && scene.release() == NEW
    })
    .await;
    let prompts = handler(&scene.hub, &scene.host);
    let reply = ask(&prompts, copy(&scene.request)).await;
    assert_eq!(reply.outcome, EffectOutcome::Applied, "{reply:?}");
    assert_eq!(scene.sent().await, ["first", "a"]);
    assert_eq!(scene.machine.launches(), 2);
    drop(prompts);
    scene.hub.end(End::Release).await;
}

/// The prompt has left, the Machine says nothing, and the Hub has still not heard of
/// it from the actor. Its slot is taken, so nothing stops or replaces the worker.
#[tokio::test]
async fn nothing_stops_the_worker_of_a_prompt_that_left_unseen() {
    let scene = Scene::new().await;
    scene.machine.set_silent(true);
    let prompts = handler(&scene.hub, &scene.host);
    let asked = try_ask(&prompts, copy(&scene.request));
    let look = async {
        assert!(scene.machine.wait_for(2).await);
        scene.unseen();
        let (hub, supervisor) = (scene.hub.hub(), &scene.hub.state().supervisor);
        assert_eq!(hub.status(S), Some(crate::core::Status::Running));
        assert!(!hub.actor_view(S).unwrap().leaving);

        let refused = scene.update().unwrap_err();
        assert!(refused.contains("current turn"), "{refused}");
        let refused = supervisor.hibernate_session(S).unwrap_err();
        assert!(refused.contains("current turn"), "{refused}");
        let epoch = hub.rollover_policy_epoch();
        let idle =
            supervisor.hibernate_idle_session(S, Duration::ZERO, None, epoch, None, |_| true);
        assert!(idle.is_err(), "its context is not renewed");
        let device = hub.session_machine_id(S).unwrap();
        let candidates = crate::server::session_reclaim::candidates(scene.hub.state(), &device);
        let chosen = crate::server::session_reclaim::choose(&candidates, Duration::ZERO);
        assert_eq!(chosen, None, "no memory or slot is reclaimed from it");
        assert!(hub.handover_refusal(S).is_some());
    };
    tokio::select! {
        ended = asked => panic!("nobody answered: {ended:?}"),
        () = look => {}
    }
    assert_eq!(scene.sent().await, ["first", "a"]);
    assert_eq!(
        (scene.machine.launches(), scene.release()),
        (1, "1.0.0".into())
    );
    let commands = scene.machine.commands();
    let stops = |one: &&String| one.starts_with("hibernate") || one.starts_with("stop");
    assert_eq!(commands.iter().find(stops), None);
    drop(prompts);
    scene.hub.end(End::Crash).await;
}
