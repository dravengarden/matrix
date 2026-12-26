//! A new Provider release that a client wants "when idle", for both kinds of
//! sessions. It waits while a turn runs and where the client can see it, and no
//! prompt that waits is lost or sent to the worker that is replaced.
use std::collections::HashMap;

use axum::{Json, extract::Path, extract::State as HttpState};
use tokio::{net::UnixStream, sync::watch, task::JoinHandle};

use super::{
    clears::{soon, until},
    *,
};
use crate::core::{ActorPromptEnd, Of};
use crate::runtime_wire::{Frame, write_frame};
use crate::server::{
    ResolvedProviderGeneration, peer_notices::tests::worker, send_delivery::tests::connect_workers,
    session_provider_updates,
};

/// It needs no login here, so its default account can run.
const PROVIDER: &str = "test-native";

/// A release that the catalog knows and, if so, the Machine of the sessions has.
async fn release(desk: &Desk, version: &str, installed: bool) -> ResolvedProviderGeneration {
    release_of(PROVIDER, desk, version, installed).await
}

/// The same for a Provider that is otherwise as Codex is, but needs no login.
pub(super) async fn release_of(
    provider: &str,
    desk: &Desk,
    version: &str,
    installed: bool,
) -> ResolvedProviderGeneration {
    let state = &desk.fixture.state;
    let changes = [
        ("/id", json!(provider)),
        ("/version", json!(version)),
        ("/authentication/required", json!(false)),
    ];
    let package = crate::server::agents::tests_support::changed_package("codex", &changes);
    let fingerprint = package.contract_fingerprint.clone();
    let (version, digest) = state.provider_catalog.install_fixture_package(package);
    if installed {
        let meta = desk.hub().session_info(HUB).unwrap().meta;
        let project = meta.workspace_id.unwrap();
        let inventory = json!({
            "workspaces": [{"id": project, "display_name": project,
                "canonical_path": meta.workspace_source_path}],
            "plugins": [{"plugin_id": provider, "plugin_version": version, "state": "active",
                "generation_digest": digest, "contract_fingerprint": fingerprint}],
        });
        let machine = format!(
            "INSERT INTO machines(id, display_name, connection_mode, platform, architecture, \
             status, inventory) VALUES ('{0}', '{0}', 'outbound_wss', 'linux', 'x86_64', \
             'online', '{inventory}') ON CONFLICT(id) DO UPDATE SET inventory = excluded.inventory",
            meta.machine_id
        );
        let store = state.store.as_ref().unwrap();
        store.execute_for_test(&machine).await.unwrap();
    }
    ResolvedProviderGeneration {
        version,
        digest,
        auth_generation: None,
        behavior: crate::provider_behavior::legacy_behavior("codex"),
        named_carry: None,
        service_lineage: false,
        retention_minimum: 0,
    }
}

struct Upgrade {
    desk: Desk,
    session: &'static str,
    new: ResolvedProviderGeneration,
    worker: Option<UnixStream>,
    stop: watch::Sender<bool>,
    reports: JoinHandle<()>,
}

impl Upgrade {
    /// A session on an old release, in a turn or without a worker, with a prompt
    /// that waits.
    async fn new(session: &'static str, in_a_turn: bool) -> Self {
        let mut desk = Desk::on("default", PROVIDER).await;
        let hub = desk.hub().clone();
        let old = release(&desk, "1.0.0", false).await;
        let new = release(&desk, "1.1.0", true).await;
        for id in [HUB, ACTOR] {
            hub.set_agent_session_id(id, "native".into());
            let update = json!({"sessionUpdate": "user_message_chunk",
                "content": {"type": "text", "text": "question"}});
            hub.push(id, crate::agent_model::Event::Update { update });
            hub.set_status(id, Status::Exited, None);
            let meta = hub.session_info(id).unwrap().meta;
            hub.repin_dormant_provider(&meta, &old.version, &old.digest, &old.behavior, None)
                .unwrap();
        }
        let reports = Reports::new(Arc::clone(&desk.host), SCOPE.into(), hub.clone());
        let (stop, stopped) = watch::channel(false);
        let reports = tokio::spawn(reports.run(stopped));
        let workers = if in_a_turn {
            let mut snapshot = worker(session, "busy");
            snapshot.current_turn_id = Some("turn-1".into());
            vec![snapshot]
        } else {
            Vec::new()
        };
        let (_, peer) = connect_workers(&desk.fixture, workers).await;
        if in_a_turn {
            until("a turn", || hub.status(session) == Some(Status::Busy)).await;
            hub.set_background_tasks(session, 0);
            if session == ACTOR {
                until("the actor hears of the turn", || {
                    state_of(&desk.host, ACTOR).flight.taken
                })
                .await;
            }
        } else {
            let pause = json!({"type": "set_paused", "paused": true});
            assert!(desk.ask(session, &pause).await);
        }
        assert!(desk.ask(session, &submit("a")).await);
        Self {
            desk,
            session,
            new,
            worker: Some(peer),
            stop,
            reports,
        }
    }

    async fn wish(&self) {
        let wish = Json(serde_json::from_value(json!({"when_idle": true})).unwrap());
        let state = HttpState(Arc::clone(&self.desk.fixture.state));
        let path = Path(self.session.to_owned());
        let answer = session_provider_updates::configure(state, path, wish).await;
        assert!(answer.status().is_success());
    }

    /// One round of the job that looks for updates.
    async fn round(&self) {
        let state = &self.desk.fixture.state;
        session_provider_updates::pass(state, &self.stop.subscribe(), &mut HashMap::new()).await;
    }

    fn release(&self) -> String {
        let meta = self.desk.hub().session_info(self.session).unwrap().meta;
        meta.provider_version
    }

    /// The offer that every client sees, if it waits for the session to be idle.
    fn waits(&self) -> bool {
        let mut sessions = self.desk.hub().session_list().into_iter();
        let meta = sessions.find(|meta| meta.id == self.session).unwrap();
        let offer = meta.provider_update_available;
        offer.is_some_and(|offer| offer.when_idle && offer.version == self.new.version)
    }

    async fn pause(&mut self, paused: bool) {
        let pause = json!({"type": "set_paused", "paused": paused});
        assert!(self.desk.ask(self.session, &pause).await);
    }

    /// The turn, or the start of a worker, is over.
    async fn ready(&self) {
        let hub = self.desk.hub();
        hub.set_status(self.session, Status::Running, None);
        hub.set_background_tasks(self.session, 0);
    }

    /// The prompt that is on its way, by its message ID.
    fn sent(&mut self) -> Option<String> {
        if self.session == ACTOR {
            return self.desk.state().sent.and_then(|sent| sent.item.cmid);
        }
        self.desk.left.try_recv().ok().and_then(|sent| sent.cmid)
    }

    async fn end(self) {
        self.reports.abort();
        self.desk.host.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn a_live_worker_is_replaced_after_its_turn_and_the_queue_goes_to_the_new_one() {
    for session in [HUB, ACTOR] {
        let mut test = Upgrade::new(session, true).await;
        let hub = test.desk.hub().clone();
        test.wish().await;
        test.round().await;
        assert!(test.waits(), "{session}: the client sees what waits");
        assert_eq!(
            (test.release().as_str(), hub.status(session)),
            ("1.0.0", Some(Status::Busy))
        );

        // A pause holds the prompt, but not the update.
        test.pause(true).await;
        test.ready().await;
        until("the turn is over", || {
            !hub.session_has_in_flight_prompt(session)
        })
        .await;
        test.round().await;
        assert_eq!(test.release(), "1.1.0", "{session}");
        assert_eq!(hub.status(session), Some(Status::Starting));
        assert!(!hub.provider_update_when_idle(session), "it is done");
        assert_eq!(test.desk.ids(session, "queue").len(), 1);

        // Nothing leaves for the worker that is replaced.
        if session == ACTOR {
            // Before it hears that, the Hub refuses what it offers.
            until("the actor hears of it", || {
                state_of(&test.desk.host, ACTOR).status == RuleStatus::Starting
            })
            .await;
        }
        test.pause(false).await;
        if session == ACTOR {
            test.desk.drain().await;
        }
        assert_eq!(test.sent(), None, "{session}");
        assert_eq!(test.desk.ids(session, "queue").len(), 1);
        test.round().await;
        assert_eq!(
            hub.status(session),
            Some(Status::Starting),
            "one update only"
        );

        test.ready().await;
        soon("the prompt", async {
            while test.sent().as_deref() != Some("a") {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await;
        // An actor keeps it first and tells the Hub then.
        until("the Hub hears that it left the queue", || {
            test.desk.ids(session, "queue").is_empty()
        })
        .await;
        assert_eq!(
            test.desk.scalar("SELECT count(*) FROM effects"),
            i64::from(session == ACTOR)
        );
        test.end().await;
    }
}

/// The queue goes first: a prompt that is on its way is work that runs. Its
/// turn ends on the old worker and is not sent again to the new one.
#[tokio::test]
async fn an_update_waits_for_a_prompt_and_its_turn_and_repeats_neither() {
    for session in [HUB, ACTOR] {
        let mut test = Upgrade::new(session, true).await;
        let hub = test.desk.hub().clone();
        test.wish().await;
        test.ready().await;
        soon("the prompt", async {
            while test.sent().as_deref() != Some("a") {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await;
        // An actor keeps it first and tells the Hub then.
        until("the Hub hears that it is on its way", || {
            hub.session_has_in_flight_prompt(session)
        })
        .await;
        test.round().await;
        assert!(test.waits(), "{session}");
        assert_eq!(test.release(), "1.0.0");
        assert!(hub.provider_update_when_idle(session), "the wish is kept");

        // The worker takes it and works. The update waits for the end of the turn.
        if session == ACTOR {
            let epoch = test.desk.state().sent.unwrap().epoch;
            // As the lane does it: only by this the Hub knows whose echo comes, and it
            // tells the actor itself.
            let prompt = crate::core::ActorPrompt {
                text: "text of a".into(),
                content: Vec::new(),
                cmid: Some("a".into()),
                attempt: crate::core::attempt_cmid(ACTOR, 1, epoch),
                epoch,
                supervision: None,
                requested: false,
                origin: None,
                trigger: crate::prompt_origin::DeliveryOrigin::Owner,
            };
            let (request, wait) = hub.begin_actor_prompt(ACTOR, prompt).unwrap();
            let meta = hub.session_info(ACTOR).unwrap().meta;
            let runtime = test
                .desk
                .fixture
                .state
                .runtime_router
                .runtime(&meta.machine_id);
            let content = vec![json!({"type": "text", "text": "text of a"})];
            let command = runtime
                .unwrap()
                .try_prompt_traced(ACTOR, content, Some("a".into()), None)
                .unwrap();
            let (this, arrived) = (Of::Command(&command), ActorPromptEnd::Delivered);
            assert!(hub.end_actor_prompt(ACTOR, this, arrived));
            drop((request, wait));
            let ack = Frame::CommandAck {
                busy: None,
                session_id: ACTOR.into(),
                command_id: command,
                accepted: true,
                reason: None,
            };
            let worker = test.worker.as_mut().unwrap();
            write_frame(worker, &ack).await.unwrap();
            let from_seq = None;
            test.desk.worker(Rule::Delivered { epoch, from_seq }).await;
        }
        hub.set_status(session, Status::Busy, None);
        let update = json!({"sessionUpdate": "user_message_chunk",
            "content": {"type": "text", "text": "text of a"}});
        let shown = crate::agent_model::Event::Update { update };
        hub.push_tagged(session, shown, Some("a".into()));
        test.round().await;
        assert!(test.waits(), "{session}");
        assert_eq!(
            (test.release().as_str(), hub.status(session)),
            ("1.0.0", Some(Status::Busy)),
            "the turn goes on"
        );
        if session == ACTOR {
            until("the actor hears that it works", || {
                state_of(&test.desk.host, ACTOR).status == RuleStatus::Busy
            })
            .await;
        }

        // The new worker does not get the prompt of that turn again.
        test.ready().await;
        until("the turn is over", || {
            !hub.session_has_in_flight_prompt(session)
        })
        .await;
        test.round().await;
        assert_eq!(test.release(), "1.1.0", "{session}");
        test.ready().await;
        if session == ACTOR {
            until("the actor hears of the new worker", || {
                state_of(&test.desk.host, ACTOR).status == RuleStatus::Running
            })
            .await;
            test.desk.drain().await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert_eq!(test.sent(), None, "{session}: once only");
        assert!(test.desk.ids(session, "queue").is_empty());
        assert_eq!(
            hub.last_user_prompt_cmid(session).as_deref(),
            Some("a"),
            "the turn is still in the transcript"
        );
        assert_eq!(
            test.desk.scalar("SELECT count(*) FROM effects"),
            i64::from(session == ACTOR)
        );
        test.end().await;
    }
}

/// The actor has stored that the prompt leaves, and the Hub has not heard of it. The
/// update takes the session for idle and goes on. The prompt has not left yet, and
/// cannot while the worker is replaced. Once it has the slot, the update waits.
#[tokio::test]
async fn an_update_before_the_hub_hears_of_a_prompt_costs_no_prompt() {
    for has_slot in [false, true] {
        let mut test = Upgrade::new(ACTOR, true).await;
        let hub = test.desk.hub().clone();
        test.wish().await;
        test.pause(true).await;
        test.ready().await;
        until("the turn is over", || {
            let state = state_of(&test.desk.host, ACTOR);
            state.status == RuleStatus::Running
                && !state.flight.taken
                && !hub.session_has_in_flight_prompt(ACTOR)
        })
        .await;
        let before = hub.actor_view(ACTOR).unwrap();
        test.pause(false).await;
        test.desk.drain().await;
        assert_eq!(test.sent().as_deref(), Some("a"));
        assert!(hub.session_has_in_flight_prompt(ACTOR));
        hub.show_actor(ACTOR, Some(before));
        assert!(!hub.session_has_in_flight_prompt(ACTOR), "the gap");

        let prompt = || crate::core::ActorPrompt {
            text: "text of a".into(),
            content: Vec::new(),
            cmid: Some("a".into()),
            attempt: crate::core::attempt_cmid(ACTOR, 1, 1),
            epoch: 1,
            supervision: None,
            requested: false,
            origin: None,
            trigger: crate::prompt_origin::DeliveryOrigin::Owner,
        };
        let slot = has_slot.then(|| hub.begin_actor_prompt(ACTOR, prompt()).unwrap());
        test.round().await;
        if has_slot {
            assert!(test.waits());
            assert_eq!(test.release(), "1.0.0");
            assert_eq!(hub.status(ACTOR), Some(Status::Running));
        } else {
            assert_eq!(test.release(), "1.1.0");
            assert_eq!(hub.status(ACTOR), Some(Status::Starting));
            assert!(hub.begin_actor_prompt(ACTOR, prompt()).is_err());
        }
        drop(slot);
        test.end().await;
    }
}

/// Without a worker only the binding changes, and the queue stays as it is.
#[tokio::test]
async fn a_session_without_a_worker_only_gets_a_new_binding() {
    for session in [HUB, ACTOR] {
        let mut test = Upgrade::new(session, false).await;
        let hub = test.desk.hub().clone();
        let before = test.desk.seen(session);
        test.wish().await;
        test.round().await;
        assert!(test.waits(), "{session}: it has only just ended");
        assert_eq!(test.release(), "1.0.0");

        let meta = hub.session_info(session).unwrap().meta;
        let state = Arc::clone(&test.desk.fixture.state);
        assert!(session_provider_updates::repin_dormant(&state, &meta, &test.new).await);
        assert_eq!(test.release(), "1.1.0");
        assert_eq!(hub.status(session), Some(Status::Exited), "nothing starts");
        assert_eq!(test.desk.seen(session), before);
        assert_eq!(test.sent(), None);
        // The wish asked for this release, so the next round forgets it.
        test.round().await;
        assert!(!test.waits() && !hub.provider_update_when_idle(session));
        test.end().await;
    }
}

/// After a restart of the Controller every idle session looks as if it had no
/// worker, until its Machine reports. A new binding in between belongs to no
/// worker: the Machine keeps the old one and refuses every start on the new.
#[tokio::test]
async fn a_binding_changes_only_after_the_machine_said_there_is_no_worker() {
    for session in [HUB, ACTOR] {
        let test = Upgrade::new(session, false).await;
        let state = Arc::clone(&test.desk.fixture.state);
        let meta = test.desk.hub().session_info(session).unwrap().meta;
        let runtime = state.runtime_router.runtime(&meta.machine_id).unwrap();
        until("the Machine reported", || {
            runtime.reports_no_worker(session)
        })
        .await;

        runtime.await_inventory_for_test(true);
        assert!(!session_provider_updates::repin_dormant(&state, &meta, &test.new).await);
        assert_eq!(test.release(), "1.0.0", "{session}: nothing is known yet");

        runtime.await_inventory_for_test(false);
        assert!(session_provider_updates::repin_dormant(&state, &meta, &test.new).await);
        assert_eq!(test.release(), "1.1.0", "{session}");
        test.end().await;
    }
}
