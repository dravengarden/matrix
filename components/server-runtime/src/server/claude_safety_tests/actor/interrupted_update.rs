//! The connection to the Machine ends while a worker is replaced by one of a newer
//! release. What the Machine still has decides, and nothing is replaced again.
use super::*;
use crate::{core::NamedReleaseCarry, supervisor::ProviderGeneration};

const S: &str = "s";
const OLD: &str = "1.0.0";
const NEW: &str = "1.0.1";
/// Longer than the Machine needs for a replacement that reached it.
const DONE: Duration = Duration::from_mins(6);

struct Scene {
    machine: Machine,
    hub: HubController,
    /// Of a session that is an actor.
    host: Option<Arc<Host>>,
    _directory: tempfile::TempDir,
}

impl Scene {
    /// A session of Claude whose worker is idle.
    async fn new(actor: bool) -> Self {
        Self::of(None, actor).await
    }

    /// Of `provider`, on its default account.
    async fn of(provider: Option<&str>, actor: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let hub = HubController::start(directory.path(), &machine).await;
        match provider {
            Some(provider) => hub.add_session_of(provider, S).await,
            None => hub.add_session(S).await,
        }
        hub.submit(S, "first", "first").await;
        assert!(machine.wait_for(1).await, "{}", hub.explain().await);
        machine.echo(S, "first", "first");
        machine.finish(S);
        let mut scene = Self {
            machine,
            hub,
            host: None,
            _directory: directory,
        };
        scene.becomes(crate::core::Status::Running).await;
        if actor {
            let hub = Some(scene.hub.hub());
            let host = home_of(scene._directory.path(), hub).await;
            let command = Command::Begin {
                identity: Identity::default(),
                status: Status::Running,
                settings: Settings::default(),
            };
            give(&host, S, "begin", &command).await;
            scene.host = Some(host);
        }
        scene
    }

    async fn becomes(&self, status: crate::core::Status) {
        for _ in 0..500 {
            if self.hub.hub().status(S) == Some(status)
                && self.machine.unread(S) == 0
                && !self.hub.hub().session_has_in_flight_prompt(S)
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("not {status:?}: {}", self.hub.explain().await);
    }

    fn update(&self) {
        let meta = self.hub.hub().session_info(S).unwrap().meta;
        let digest = format!("sha256:{}", "b".repeat(64));
        let login = meta.provider_auth_generation;
        let carry = login.map(|auth_generation| NamedReleaseCarry {
            session_id: S.into(),
            auth_generation,
            version: NEW.into(),
            digest: digest.clone(),
        });
        let target = ProviderGeneration {
            account_id: Some(&meta.provider_account_id),
            version: NEW,
            digest: &digest,
            auth_generation: meta.provider_auth_generation,
            behavior: meta.provider_behavior.as_ref(),
        };
        let supervisor = &self.hub.state().supervisor;
        let reload = supervisor.reload_session_provider(&meta, target, true, carry.as_ref());
        reload.unwrap();
        assert!(self.starting());
    }

    fn starting(&self) -> bool {
        self.hub.hub().status(S) == Some(crate::core::Status::Starting)
    }

    /// The Machine has not confirmed the prepared worker, so nothing asked it to
    /// replace the one it has.
    async fn update_unprepared(&self) {
        self.machine.hold_events(true);
        self.update();
        let prepared = || self.machine.commands().last().unwrap().contains("ensure");
        self.until("the new worker is prepared", prepared).await;
        assert_eq!(self.stops(), 0);
        self.machine.hold_events(false);
    }

    /// The request to replace the worker gets lost.
    async fn update_unheard(&self) {
        self.machine.lose_resets(true);
        self.update();
        self.until("the stop has left", || self.stops() == 1).await;
        self.machine.lose_resets(false);
    }

    async fn until(&self, what: &str, done: impl Fn() -> bool) {
        for _ in 0..500 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{what}: {}", self.hub.explain().await);
    }

    fn stops(&self) -> usize {
        let commands = self.machine.commands();
        let stops = commands.iter().filter(|one| one.starts_with("stop_"));
        stops.count()
    }

    async fn after(&self, later: Duration) {
        let router = &self.hub.state().runtime_router;
        let runtime = router.runtime(MACHINE).unwrap();
        runtime.settle_interrupted_reloads(later);
        let looked = || !runtime.interrupted_reloads_asked();
        self.until("the pump has looked", looked).await;
    }

    /// The release that the session and its next worker have.
    fn release(&self) -> String {
        self.hub
            .hub()
            .session_info(S)
            .unwrap()
            .meta
            .provider_version
    }

    async fn sent(&self) -> Vec<String> {
        assert_eq!(self.machine.overlapping(), 0);
        let sent = self.machine.settled().await;
        sent.into_iter().map(|prompt| prompt.id).collect()
    }

    /// The owner's next prompt goes once, to a worker of `release`.
    async fn takes_a_prompt(self, release: &str, launches: usize) {
        assert_eq!(self.sent().await, ["first"], "nothing goes by itself");
        if let Some(host) = &self.host {
            let mut request = decided(host, S, "next").await;
            let prompts = handler(&self.hub, host);
            // After a reconnect the starts of the account may go first.
            for _ in 0..100 {
                let reply = ask(&prompts, copy(&request)).await;
                if reply.outcome == EffectOutcome::Applied {
                    break;
                }
                assert_eq!(reply.result[PASSES], json!(true), "{reply:?}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                request = again(host, S, Origin::Owner).await;
            }
        } else {
            self.hub.submit(S, "next", "next").await;
        }
        assert!(
            self.machine.wait_for(2).await,
            "{}",
            self.hub.explain().await
        );
        assert_eq!(self.sent().await, ["first", "next"]);
        assert_eq!(self.machine.launched(S).unwrap().provider_version, release);
        assert_eq!(self.release(), release);
        assert_eq!(self.machine.launches(), launches);
        self.hub.end(End::Crash).await;
    }
}

/// The stop never left: the old worker is kept at once.
#[tokio::test]
async fn an_update_that_was_only_prepared_keeps_the_worker() {
    for actor in [false, true] {
        let mut scene = Scene::new(actor).await;
        scene.update_unprepared().await;
        scene.hub.reconnect(&scene.machine).await;
        scene.after(Duration::ZERO).await;
        scene.becomes(crate::core::Status::Running).await;
        assert_eq!(scene.stops(), 0);
        scene.takes_a_prompt(OLD, 1).await;
    }
}

/// The stop left and may have arrived: the old worker is kept once the Machine
/// must be done with it, and not asked to go again.
#[tokio::test]
async fn an_update_whose_stop_got_lost_keeps_the_worker_later() {
    for actor in [false, true] {
        let mut scene = Scene::new(actor).await;
        scene.update_unheard().await;
        scene.hub.reconnect(&scene.machine).await;
        scene.after(Duration::ZERO).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(scene.starting(), "the stop may still take effect");
        scene.after(DONE).await;
        scene.becomes(crate::core::Status::Running).await;
        assert_eq!(scene.stops(), 1);
        scene.takes_a_prompt(OLD, 1).await;
    }
}

/// The same without a named account, where the first look at the old worker
/// already gives its release back unless a stop has left.
#[tokio::test]
async fn an_update_on_a_default_account_whose_stop_got_lost_keeps_the_worker() {
    let mut scene = Scene::of(Some(PROVIDER), false).await;
    scene.update_unheard().await;
    scene.hub.reconnect(&scene.machine).await;
    scene.after(Duration::ZERO).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(scene.starting(), "the stop may still take effect");
    scene.after(DONE).await;
    scene.becomes(crate::core::Status::Running).await;
    scene.takes_a_prompt(OLD, 1).await;
}

/// The Machine has replaced the worker, and nobody heard of it.
#[tokio::test]
async fn an_update_that_was_done_unheard_takes_the_new_worker() {
    for actor in [false, true] {
        let mut scene = Scene::new(actor).await;
        scene.machine.hold_events(true);
        scene.machine.answer_commands(true);
        scene.update();
        scene
            .until("the worker is replaced", || scene.machine.launches() == 2)
            .await;
        scene.machine.hold_events(false);
        scene.hub.reconnect(&scene.machine).await;
        scene.becomes(crate::core::Status::Running).await;
        scene.after(DONE).await;
        assert_eq!(scene.stops(), 1);
        scene.takes_a_prompt(NEW, 2).await;
    }
}

/// The broker of the Machine starts anew: it knows no worker at first, but the old
/// one still runs and registers a little later. The session keeps it.
#[tokio::test]
async fn an_update_whose_worker_registers_later_keeps_it() {
    for (actor, stop_left) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut scene = Scene::new(actor).await;
        if stop_left {
            scene.update_unheard().await;
        } else {
            scene.update_unprepared().await;
        }
        scene.machine.restart_broker();
        scene.hub.reconnect(&scene.machine).await;
        for seconds in [0, 5, 30] {
            scene.after(Duration::from_secs(seconds)).await;
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert!(
                scene.starting(),
                "{seconds}: a missing worker may still run"
            );
        }
        assert_eq!(scene.machine.launches(), 1, "nothing starts beside it");
        scene.machine.register_workers();
        tokio::time::sleep(Duration::from_millis(200)).await;
        scene
            .after(if stop_left { DONE } else { Duration::ZERO })
            .await;
        scene.becomes(crate::core::Status::Running).await;
        assert_eq!(scene.stops(), usize::from(stop_left));
        scene.takes_a_prompt(OLD, 1).await;
    }
}

/// Neither worker is there. The session is stopped, and starts for a prompt only.
#[tokio::test]
async fn an_update_that_left_no_worker_stops_the_session() {
    for (actor, stop_left) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut scene = Scene::new(actor).await;
        if stop_left {
            scene.update_unheard().await;
        } else {
            scene.update_unprepared().await;
        }
        scene.machine.lose_workers();
        scene.hub.reconnect(&scene.machine).await;
        scene.after(Duration::ZERO).await;
        scene.after(DONE / 2).await;
        assert!(scene.starting(), "a worker may still register");
        scene.after(2 * DONE).await;
        assert_eq!(scene.hub.hub().status(S), Some(crate::core::Status::Exited));
        assert_eq!(scene.stops(), usize::from(stop_left));
        assert_eq!(scene.machine.launches(), 1, "nothing starts by itself");
        scene.takes_a_prompt(NEW, 2).await;
    }
}

/// The Machine has another worker than the one that the update left. The session
/// waits and says so, starts nothing beside it, and a person ends that.
#[tokio::test]
async fn an_update_beside_an_unknown_worker_waits_for_a_reload() {
    for (actor, stop_left) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut scene = Scene::new(actor).await;
        if stop_left {
            scene.update_unheard().await;
        } else {
            scene.update_unprepared().await;
        }
        scene.machine.is_of_release(S, "0.9.0");
        scene.hub.reconnect(&scene.machine).await;
        let wait = || {
            let list = scene.hub.hub().session_list();
            list.into_iter().find(|one| one.id == S).unwrap()
        };
        scene.after(Duration::ZERO).await;
        assert_eq!(wait().resource_wait, None);
        tokio::time::sleep(Duration::from_millis(200)).await;
        for _ in 0..3 {
            scene.after(3 * DONE).await;
            assert!(scene.starting(), "a worker is there");
            // The pump takes what the look gave it.
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        let shown = wait().resource_wait;
        assert_eq!(
            shown.as_deref(),
            Some(crate::core::wait_reason::OTHER_RELEASE)
        );
        assert!(wait().resource_wait_action.is_some());
        assert_eq!(scene.sent().await, ["first"]);
        assert_eq!(scene.machine.launches(), 1);
        let reload = scene.hub.state().supervisor.reload_session(S, false);
        reload.unwrap();
        scene.becomes(crate::core::Status::Running).await;
        assert_eq!(wait().resource_wait, None);
        scene.takes_a_prompt(NEW, 2).await;
    }
}
