//! What a session's actor finds out about a prompt that the Machine accepted and no
//! agent showed: a person's prompt and a notice alike.
use super::{
    evidence::{
        Told, listen, look, look_if, nothing_in_the_hub, over, settle, shown, shown_apart, text,
        until,
    },
    lost_workers::{edit, kept},
    notices::{NOTICE, tell},
    *,
};
use tokio::sync::broadcast;

use crate::{
    matrix_session_rules::work::{Command as ToSession, NoticeSource, Role, Work, WorkKind},
    server::{
        claude_safety_tests::hub::Gate,
        delivery_trial::{NotInTrial, Route},
        session_actor::evidence::Evidence,
    },
    store::fixtures::SqliteWriteLatch,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sent {
    Prompt,
    Notice,
}

impl Sent {
    const BOTH: [Self; 2] = [Self::Prompt, Self::Notice];

    const fn id(self) -> &'static str {
        match self {
            Self::Prompt => "a",
            Self::Notice => NOTICE,
        }
    }

    fn text(self) -> String {
        match self {
            Self::Prompt => "a".to_owned(),
            Self::Notice => format!("text of {NOTICE}"),
        }
    }

    fn command(self) -> Command {
        match self {
            Self::Prompt => submit("a"),
            Self::Notice => tell(NOTICE),
        }
    }

    fn draft(self) -> Vec<(Kind, Option<String>)> {
        vec![(Kind::Recovery, Some(self.text()))]
    }
}

/// The Machine accepted the prompt, and "b" waits behind it.
async fn accepted(directory: &Path, machine: &Machine, sent: Sent) -> (Actors, Told) {
    let (actors, told) = accepted_alone(directory, machine, sent).await;
    give(&actors.host, "s", "second", &submit("b")).await;
    machine.settled().await;
    (actors, told)
}

async fn accepted_alone(directory: &Path, machine: &Machine, sent: Sent) -> (Actors, Told) {
    let (actors, told) = shown(directory, machine).await;
    actors.add_session("s").await;
    actors
        .hub
        .hub()
        .mark_session("s", crate::core::SessionMark::Moved);
    maintain(&actors);
    give(&actors.host, "s", "first", &sent.command()).await;
    give(&actors.host, "s", "drain", &drain()).await;
    assert!(machine.wait_for(1).await, "{}", actors.hub.explain().await);
    actors.stage("s", Some(Stage::Delivered)).await;
    machine.settled().await;
    (actors, told)
}

async fn again(directory: &Path, machine: &Machine) -> Actors {
    let (mut actors, told) = shown(directory, machine).await;
    maintain(&actors);
    listen(&mut actors, told);
    actors
}

fn count(sent: &[super::super::machine::Delivered], id: &str) -> usize {
    sent.iter().filter(|one| one.id == id).count()
}

#[tokio::test]
async fn delivery_a3_both_searches_keep_a_prompt_that_no_agent_showed() {
    for sent in Sent::BOTH {
        for echoed in [false, true] {
            for restarted in [false, true] {
                let case = format!("{sent:?}, echoed {echoed}, restarted {restarted}");
                let directory = tempfile::tempdir().unwrap();
                let machine = Machine::default();
                let (mut actors, told) = accepted(directory.path(), &machine, sent).await;
                if echoed {
                    machine.echo("s", sent.id(), &sent.text());
                    machine.settled().await;
                }
                if restarted {
                    drop(told);
                    actors.end(End::Crash).await;
                    machine.lose_worker("s");
                    actors = again(directory.path(), &machine).await;
                } else {
                    listen(&mut actors, told);
                    machine.lose_worker("s");
                    over(&actors).await;
                }
                settle(&actors).await;
                let expected = if echoed { Vec::new() } else { sent.draft() };
                assert_eq!(kept(&actors), expected, "{case}");
                nothing_in_the_hub(&actors).await;
                let all = machine.settled().await;
                assert_eq!(count(&all, sent.id()), 1, "{case}: sent again");
                assert!(count(&all, "b") <= 1, "{case}");
                actors.end(End::Crash).await;

                let actors = again(directory.path(), &machine).await;
                settle(&actors).await;
                let mut now = kept(&actors);
                now.retain(|(_, text)| text.as_ref() == Some(&sent.text()));
                assert_eq!(now, expected, "{case}, in the next process");
                let all = machine.settled().await;
                assert_eq!(count(&all, sent.id()), 1, "{case}: sent again");
                actors.end(End::Release).await;
            }
        }
    }
}

/// Until somebody has looked, the text is there to be read, once, also after a restart.
#[tokio::test]
async fn delivery_a3_warning_shows_the_text_while_it_is_in_doubt() {
    for sent in Sent::BOTH {
        for echoed in [false, true] {
            let case = format!("{sent:?}, echoed {echoed}");
            let directory = tempfile::tempdir().unwrap();
            let machine = Machine::default();
            let (mut actors, told) = accepted(directory.path(), &machine, sent).await;
            listen(&mut actors, told);
            let doubt = |actors: &Actors| actors.hub.hub().prompt_in_doubt("s");
            assert!(doubt(&actors).is_none(), "{case}: its turn runs");
            machine.crash_worker("s");
            until("the prompt is in doubt", || doubt(&actors).is_some()).await;
            assert_eq!(doubt(&actors).unwrap().text, sent.text(), "{case}");
            let (queue, drafts) = actors.hub.hub().queue_and_drafts("s", |_| true).unwrap();
            let rows: Vec<_> = queue.iter().chain(&drafts).map(|row| &row.text).collect();
            assert_eq!(rows, ["b"], "{case}: nobody can send it from here");
            actors.end(End::Crash).await;

            let actors = again(directory.path(), &machine).await;
            assert_eq!(doubt(&actors).unwrap().text, sent.text(), "{case}");
            if echoed {
                let way = actors.hub.hub().actor_view("s").unwrap().way.unwrap();
                let ids = way.sought.clone();
                let found = actors.hub.hub().settle_actor_prompt("s", &way, &ids, true);
                found.await.unwrap();
            } else {
                settle(&actors).await;
            }
            assert!(doubt(&actors).is_none(), "{case}");
            let expected = if echoed { Vec::new() } else { sent.draft() };
            assert_eq!(kept(&actors), expected, "{case}");
            assert_eq!(count(&machine.settled().await, sent.id()), 1, "{case}");
            actors.end(End::Release).await;
        }
    }
}

/// An echo that comes in the middle of the turn lets the text go, and the turn goes on.
#[tokio::test]
async fn delivery_a3_echo_takes_the_text_and_the_next_prompt_leaves_once() {
    for sent in Sent::BOTH {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let (mut actors, told) = accepted(directory.path(), &machine, sent).await;
        listen(&mut actors, told);
        let item = state(&actors.host, "s").sent.unwrap().item.id;
        machine.echo("s", sent.id(), &sent.text());
        until("the text is gone", || text(&actors, &item).is_none()).await;
        assert_eq!(machine.settled().await.len(), 1, "{sent:?}: its turn runs");
        machine.finish("s");
        assert!(machine.wait_for(2).await, "{}", actors.hub.explain().await);
        let all = machine.settled().await;
        assert_eq!((all.len(), count(&all, "b")), (2, 1), "{sent:?}");
        assert_eq!(kept(&actors), [], "{sent:?}");
        actors.end(End::Release).await;
    }
}

/// The Controller restarts in the middle of the turn, and only the next process hears
/// the echo.
#[tokio::test]
async fn delivery_a3_restart_before_the_echo_is_heard_sends_nothing_again() {
    const LIMIT: Duration = Duration::from_secs(2);
    for sent in Sent::BOTH {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let (actors, told) = accepted(directory.path(), &machine, sent).await;
        let before = (actors, told);
        let mut actors = echoed_unheard(directory.path(), &machine, sent, before).await;
        let item = state(&actors.host, "s").sent.unwrap().item.id;
        actors.hub.reconnect(&machine).await;
        let mut evidence = Evidence::after(LIMIT);
        look_for(&actors, &mut evidence, LIMIT * 2).await;
        assert_eq!(text(&actors, &item), Some(sent.text()), "{sent:?}");
        assert_eq!(kept(&actors), [], "{sent:?}: its worker is there");
        machine.drop_replays(0);
        machine.send_held("s");
        let gone = async {
            while text(&actors, &item).is_some() {
                assert_eq!(kept(&actors), [], "{sent:?}: its worker is there");
                look(&actors, &mut evidence).await;
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        let limit = Duration::from_secs(60);
        let gone = tokio::time::timeout(limit, gone).await;
        assert!(gone.is_ok(), "{sent:?}: {}", actors.hub.explain().await);
        assert_eq!(kept(&actors), [], "{sent:?}");
        assert_eq!(machine.settled().await.len(), 1, "{sent:?}: its turn runs");
        machine.finish("s");
        assert!(machine.wait_for(2).await, "{}", actors.hub.explain().await);
        look_for(&actors, &mut evidence, LIMIT).await;
        let all = machine.settled().await;
        let counts = (all.len(), count(&all, sent.id()), count(&all, "b"));
        assert_eq!(counts, (2, 1, 1), "{sent:?}");
        assert_eq!(kept(&actors), [], "{sent:?}");
        nothing_in_the_hub(&actors).await;
        actors.end(End::Release).await;
    }
}

/// The same, but the worker is away for longer than the limit, so there is a draft first.
#[tokio::test]
async fn delivery_a3_late_echo_after_a_restart_takes_the_draft_that_nobody_changed() {
    const LIMIT: Duration = Duration::from_secs(2);
    for sent in Sent::BOTH {
        for edited in [false, true] {
            let case = format!("{sent:?}, edited {edited}");
            let directory = tempfile::tempdir().unwrap();
            let machine = Machine::default();
            let before = accepted_alone(directory.path(), &machine, sent).await;
            let mut actors = echoed_unheard(directory.path(), &machine, sent, before).await;
            machine.part_worker("s");
            actors.hub.reconnect(&machine).await;
            // As after the grace of a start: the Machine is there, the worker is not.
            until("the turn is given up", || {
                let router = &actors.hub.state().runtime_router;
                let settled = |id: &str| {
                    let runtime = router.runtime(id);
                    runtime.is_some_and(|runtime| runtime.inventory_settled())
                };
                let hub = actors.hub.hub();
                hub.finalize_settled_runtime_reconciliation(settled);
                hub.status("s") == Some(crate::core::Status::Interrupted)
            })
            .await;
            let mut evidence = Evidence::after(LIMIT);
            look_for(&actors, &mut evidence, LIMIT / 2).await;
            assert_eq!(kept(&actors), [], "{case}: too early");
            look_for(&actors, &mut evidence, LIMIT * 3).await;
            assert_eq!(kept(&actors), sent.draft(), "{case}");
            if edited {
                edit(&actors).await;
            }
            machine.drop_replays(0);
            machine.hold_events(false);
            machine.rejoin_worker("s");
            until("the echo is heard", || {
                let hub = actors.hub.hub();
                hub.is_cmid_already_echoed("s", sent.id())
            })
            .await;
            if !edited {
                until("the draft is gone", || kept(&actors).is_empty()).await;
            }
            look_for(&actors, &mut evidence, LIMIT).await;
            let better = vec![(Kind::Recovery, Some("better".to_owned()))];
            let expected = if edited { better } else { Vec::new() };
            assert_eq!(kept(&actors), expected, "{case}");
            assert_eq!(machine.settled().await.len(), 1, "{case}: sent again");
            nothing_in_the_hub(&actors).await;
            actors.end(End::Release).await;
        }
    }
}

/// The agent shows the prompt while nobody listens, and the Controller ends. The next
/// one is not connected yet.
async fn echoed_unheard(
    directory: &Path,
    machine: &Machine,
    sent: Sent,
    (mut actors, told): (Actors, Told),
) -> Actors {
    listen(&mut actors, told);
    until("everything is heard", || machine.unread("s") == 0).await;
    machine.hold_events(true);
    machine.echo("s", sent.id(), &sent.text());
    machine.settled().await;
    assert_eq!(machine.unread("s"), 1, "nobody has heard the echo");
    assert!(!actors.hub.hub().is_cmid_already_echoed("s", sent.id()));
    actors.end(End::Crash).await;
    machine.drop_replays(usize::MAX);
    let (mut actors, told) = shown_apart(directory, machine, &Gate::default()).await;
    let store = actors.hub.store();
    assert!(!store.prompt_echoed("s", sent.id()).await.unwrap());
    maintain(&actors);
    listen(&mut actors, told);
    actors
}

async fn look_for(actors: &Actors, evidence: &mut Evidence, time: Duration) {
    let until = tokio::time::Instant::now() + time;
    while tokio::time::Instant::now() < until {
        look(actors, evidence).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A Machine that is back without the worker says so for a while before that counts.
#[tokio::test]
async fn delivery_a3_idle_or_gone_waits_for_a_worker_that_may_come_back() {
    const LIMIT: Duration = Duration::from_secs(4);
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let (mut actors, told) = accepted(directory.path(), &machine, Sent::Prompt).await;
    listen(&mut actors, told);
    machine.lose_acks(false);
    actors.hub.disconnect();
    machine.part_worker("s");
    actors.hub.reconnect(&machine).await;
    let mut evidence = Evidence::after(LIMIT);
    look_for(&actors, &mut evidence, LIMIT / 2).await;
    assert_eq!(kept(&actors), [], "too early");
    // It was there in between, so the time begins again.
    machine.rejoin_worker("s");
    machine.settled().await;
    look_for(&actors, &mut evidence, Duration::from_millis(500)).await;
    assert_eq!(kept(&actors), [], "it is there");
    actors.hub.disconnect();
    machine.part_worker("s");
    actors.hub.reconnect(&machine).await;
    look_for(&actors, &mut evidence, LIMIT / 2).await;
    let seen = state(&actors.host, "s");
    let explained = actors.hub.explain().await;
    assert_eq!(kept(&actors), [], "too early: {seen:?}\n{explained}");
    look_for(&actors, &mut evidence, LIMIT * 2).await;
    assert_eq!(kept(&actors), Sent::Prompt.draft());
    assert_eq!(count(&machine.settled().await, "a"), 1, "sent again");
    actors.end(End::Release).await;
}

/// The Controller runs for so long that a Machine which is away counts as settled. That
/// says nothing about its worker, also when the Hub has given the turn up.
#[tokio::test]
async fn delivery_a3_offline_machine_decides_nothing() {
    const LIMIT: Duration = Duration::from_secs(3);
    for given_up in [false, true] {
        for back in [false, true] {
            let case = format!("given up {given_up}, back {back}");
            let directory = tempfile::tempdir().unwrap();
            let machine = Machine::default();
            let (mut actors, told) = accepted(directory.path(), &machine, Sent::Prompt).await;
            listen(&mut actors, told);
            let mut evidence = Evidence::after(LIMIT);
            look_for(&actors, &mut evidence, Duration::from_millis(500)).await;
            actors.hub.disconnect();
            actors.hub.state().runtime_router.remove(MACHINE);
            if given_up {
                let hub = actors.hub.hub();
                hub.set_status("s", crate::core::Status::Interrupted, None);
                over(&actors).await;
            }
            let until = tokio::time::Instant::now() + LIMIT * 2;
            while tokio::time::Instant::now() < until {
                look_if(&actors, &mut evidence, |_| true).await;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            assert_eq!(kept(&actors), [], "{case}: away");
            if !back {
                machine.part_worker("s");
            }
            actors.hub.reconnect(&machine).await;
            if back {
                machine.echo("s", "a", "a");
                until_shown(&actors, "a").await;
                look_for(&actors, &mut evidence, LIMIT * 2).await;
                assert_eq!(kept(&actors), [], "{case}");
            } else {
                look_for(&actors, &mut evidence, LIMIT / 2).await;
                assert_eq!(kept(&actors), [], "{case}: too early");
                look_for(&actors, &mut evidence, LIMIT * 2).await;
                assert_eq!(kept(&actors), Sent::Prompt.draft(), "{case}");
            }
            assert_eq!(count(&machine.settled().await, "a"), 1, "{case}");
            actors.end(End::Release).await;
        }
    }
}

async fn until_shown(actors: &Actors, item: &str) {
    until("the text is gone", || text(actors, item).is_none()).await;
}

/// The Trash sends nothing, and still finds out what became of a prompt.
#[tokio::test]
async fn delivery_a3_trash_settles_a_prompt_that_no_agent_showed() {
    for sent in Sent::BOTH {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let (mut actors, told) = accepted(directory.path(), &machine, sent).await;
        listen(&mut actors, told);
        machine.lose_worker("s");
        over(&actors).await;
        actors.hub.trash("s", true).await;
        settle(&actors).await;
        assert!(state(&actors.host, "s").sent.is_none(), "{sent:?}");
        let mut found = kept(&actors);
        found.retain(|(_, text)| text.as_ref() == Some(&sent.text()));
        assert_eq!(found, sent.draft());
        actors.hub.trash("s", false).await;
        settle(&actors).await;
        let all = machine.settled().await;
        assert_eq!(count(&all, sent.id()), 1, "{sent:?}: sent again");
        actors.end(End::Release).await;
    }
}

/// The message ID was given up before, so nothing is sent under it. The text stays, once,
/// for a person, and the queue goes on.
#[tokio::test]
async fn delivery_a3_retired_prompt_stays_as_one_draft() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let (mut actors, told) = shown(directory.path(), &machine).await;
    listen(&mut actors, told);
    actors.add_session("s").await;
    let hub = actors.hub.hub();
    hub.mark_session("s", crate::core::SessionMark::Moved);
    maintain(&actors);
    give(&actors.host, "s", "start", &submit("z")).await;
    assert!(machine.wait_for(1).await, "{}", actors.hub.explain().await);
    machine.finish("s");
    actors.stage("s", None).await;
    let store = actors.hub.state().store.clone().unwrap();
    let record = crate::prompt_origin::PromptDispatchRecord {
        session_id: "s".into(),
        cmid: "a".into(),
        origin: crate::prompt_origin::DeliveryOrigin::Owner,
        trigger: crate::prompt_origin::DeliveryOrigin::Owner,
        dispatched_at_ms: 1,
        undelivered_retired: false,
        dispatch_seq: 0,
    };
    let noted = store.record_prompt_dispatch_if_compatible(&record).await;
    assert!(noted.unwrap());
    let retired = ["a".to_owned()];
    let retire = store.update_pending_with_notice_ops("s", &[], &[], &[], &[], &retired);
    retire.await.unwrap();
    give(&actors.host, "s", "first", &submit("a")).await;
    give(&actors.host, "s", "second", &submit("b")).await;
    until("the text is a draft", || {
        kept(&actors) == Sent::Prompt.draft()
    })
    .await;
    assert!(machine.wait_for(2).await, "{}", actors.hub.explain().await);
    let all = machine.settled().await;
    assert_eq!((count(&all, "a"), count(&all, "b")), (0, 1));
    machine.finish("s");
    actors.end(End::Crash).await;
    let actors = again(directory.path(), &machine).await;
    settle(&actors).await;
    assert_eq!(kept(&actors), Sent::Prompt.draft());
    assert_eq!(machine.settled().await.len(), 2);
    actors.end(End::Release).await;
}

/// A finding about another attempt changes nothing, and its record stays.
#[tokio::test]
async fn delivery_a3_race_with_another_attempt_changes_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let (mut actors, told) = accepted(directory.path(), &machine, Sent::Prompt).await;
    listen(&mut actors, told);
    let hub = actors.hub.hub();
    let way = hub.actor_view("s").unwrap().way.unwrap();
    let before = state(&actors.host, "s");
    for (generation, epoch) in [(1, 0), (0, 1), (1, 1)] {
        let mut other = way.clone();
        other.generation += generation;
        other.epoch += epoch;
        let ids = way.sought.clone();
        let heard = hub.settle_actor_prompt("s", &other, &ids, false);
        heard.await.unwrap();
        let after = state(&actors.host, "s");
        assert_eq!(
            (after.sent, after.drafts),
            (before.sent.clone(), Vec::new())
        );
        assert_eq!(text(&actors, &way.item).as_deref(), Some("a"));
    }
    assert_eq!(machine.settled().await.len(), 1);
    actors.end(End::Release).await;
}

/// Stops inside the second attempt, after its checks began and before it is written.
struct Held {
    prompts: Prompts,
    latch: Arc<Mutex<Option<Arc<SqliteWriteLatch>>>>,
}

impl EffectHandler for Held {
    fn session_places(&self) -> Option<Arc<Semaphore>> {
        self.prompts.session_places()
    }

    fn line(&self, request: &EffectRequest) -> Option<crate::actor_runtime::Line> {
        self.prompts.line(request)
    }

    fn dispatch(&self, request: EffectRequest) -> BoxFuture<'_, anyhow::Result<EffectReply>> {
        self.prompts.dispatch(request)
    }

    fn dispatch_from(
        &self,
        request: EffectRequest,
        place: OwnedSemaphorePermit,
    ) -> BoxFuture<'_, anyhow::Result<EffectReply>> {
        let latch = self.latch.lock().take();
        let reply = self.prompts.dispatch_from(request, place);
        Box::pin(SqliteWriteLatch::scope_optional(latch, reply))
    }
}

/// The worker gives the prompt back, and its echo comes while the next attempt is
/// prepared. That attempt writes nothing, and the queue goes on.
#[tokio::test]
async fn delivery_a3_stop_holds_back_a_prompt_that_is_shown_during_its_preparation() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let (mut actors, told) = shown(directory.path(), &machine).await;
    actors.stop_effects().await;
    actors.stop = watch::channel(false).0;
    let armed = Arc::new(Mutex::new(None));
    actors.run_with(Held {
        prompts: handler(&actors.hub, &actors.host),
        latch: Arc::clone(&armed),
    });
    listen(&mut actors, told);
    actors.add_session("s").await;
    let hub = actors.hub.hub().clone();
    hub.mark_session("s", crate::core::SessionMark::Moved);
    maintain(&actors);
    give(&actors.host, "s", "first", &submit("a")).await;
    assert!(machine.wait_for(1).await, "{}", actors.hub.explain().await);
    actors.stage("s", Some(Stage::Delivered)).await;
    let records = || {
        let stored = hub.setting(&crate::store::persisted_in_flight_key("s"));
        crate::store::parse_persisted_in_flight_state(stored.as_ref()).prompts
    };
    until("everything is heard", || machine.unread("s") == 0).await;
    let command = records().pop().unwrap().command_id;
    machine.return_prompt("s", &command, "a", "a");
    until("it came back", || {
        records().is_empty() && state(&actors.host, "s").queue.len() == 1
    })
    .await;
    give(&actors.host, "s", "second", &submit("b")).await;

    let mut errors = hub.subscribe();
    let latch = SqliteWriteLatch::new("prompt_dispatches::record");
    *armed.lock() = Some(Arc::clone(&latch));
    machine.finish("s");
    let reached = tokio::time::timeout(Duration::from_secs(60), latch.reached());
    assert!(reached.await.is_ok(), "{}", actors.hub.explain().await);
    assert_eq!(machine.delivered().len(), 1);
    machine.echo("s", "a", "a");
    until("the attempt is over", || !hub.sends_actor_prompt("s")).await;
    latch.release();

    assert!(machine.wait_for(2).await, "{}", actors.hub.explain().await);
    let all = machine.settled().await;
    let ids: Vec<_> = all.iter().map(|one| one.id.as_str()).collect();
    assert_eq!(ids, ["a", "b"], "sent again");
    actors.stage("s", Some(Stage::Delivered)).await;
    let now = state(&actors.host, "s");
    assert_eq!((now.queue.len(), now.drafts.len()), (0, 0));
    assert_eq!(text(&actors, "a"), None);
    nothing_in_the_hub(&actors).await;
    loop {
        match errors.try_recv() {
            Ok(event) => assert!(
                !matches!(event.outbound(), crate::core::Outbound::Error { .. }),
                "{event:?}"
            ),
            Err(broadcast::error::TryRecvError::Lagged(_)) => {}
            Err(_) => break,
        }
    }
    actors.end(End::Release).await;
}

/// The host of a session that only an owner's plain prompt may enter.
async fn guarded(directory: &Path, asked: &Arc<Mutex<Vec<String>>>) -> Arc<Host> {
    let directory = directory.join("actors");
    std::fs::create_dir_all(&directory).unwrap();
    let host = open(&directory).await.unwrap();
    let asked = Arc::clone(asked);
    let entry = move |_: &str, route: Route<'_>| {
        asked.lock().push(format!("{route:?}"));
        match route {
            Route::Other(_) => Err(NotInTrial("not here")),
            _ => Ok(()),
        }
    };
    let actor = SessionActor::new(host.cas().clone()).guarded_by(Arc::new(entry));
    let host = host.with_rust_actor(actor);
    host.ledger().install_core::<SessionTables>().unwrap();
    Arc::new(host)
}

#[tokio::test]
async fn delivery_a3_bypass_is_refused_before_anything_is_taken() {
    let directory = tempfile::tempdir().unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let host = guarded(directory.path(), &asked).await;
    begin(&host, "s").await;
    let new = |id: &str, kind| New {
        id: id.into(),
        cmid: Some(id.into()),
        kind,
        text: Given::Given,
    };
    let of = |origin: Origin, front, managed| Rule::Submit {
        new: new("x", Kind::Prompt),
        origin: Some(origin.clone()),
        by: origin,
        front,
        managed,
    };
    let owner = Origin::Owner;
    let peer = Origin::Peer {
        from_session: "other".into(),
    };
    let first = Rule::SubmitFirst {
        new: new("x", Kind::Prompt),
        origin: Some(Origin::Owner),
        by: Origin::Owner,
        now: true,
    };
    let draft = Rule::AddDraft {
        new: new("x", Kind::Prompt),
        by: Origin::Owner,
    };
    let steer = Rule::Steer {
        id: None,
        operation: "x".into(),
    };
    let texts = [
        of(owner.clone(), true, false),
        of(owner, false, true),
        of(peer, false, false),
        of(Origin::Automation, false, false),
        first,
        draft,
        steer,
    ];
    let mut commands: Vec<_> = texts.map(|rule| decide(rule, Some("x"))).into();
    let work = |command| Command::Work {
        command,
        open: true,
        unread: false,
        context: Context::Open,
    };
    commands.push(tell(NOTICE));
    commands.push(work(ToSession::Round {
        call: "x".into(),
        text: "x".into(),
    }));
    commands.push(work(ToSession::Lease {
        work: Work {
            kind: WorkKind::Call,
            id: "x".into(),
        },
        role: Role::Owner,
        deadline_ms: i64::MAX,
    }));
    // Its source is not what its name says.
    commands.push(work(ToSession::Tell {
        notice: "background-command:x".into(),
        text: "x".into(),
        source: NoticeSource::ManagedCall,
        clear_generation: None,
        ends: None,
    }));
    let before = state(&host, "s");
    for (n, command) in commands.iter().enumerate() {
        let error = try_give(&host, "s", &format!("no/{n}"), command).await;
        let error = error.expect_err(&format!("{command:?}"));
        assert!(error.is::<NotInTrial>(), "{command:?}: {error:#}");
        assert_eq!(state(&host, "s"), before, "{command:?}");
    }
    assert_eq!(asked.lock().len(), commands.len());
    give(&host, "s", "client/a", &submit("a")).await;
    let last = asked.lock().last().cloned().unwrap();
    assert!(
        last.starts_with("OwnerPrompt") && last.contains("text: \"a\""),
        "{last}"
    );
    assert_ne!(state(&host, "s"), before);
    // Whatever takes work away, and evidence, asks nobody.
    let count = asked.lock().len();
    let pause = decide(Rule::Pause { on: true }, None);
    give(&host, "s", "pause", &pause).await;
    let stop = Rule::AskStop { by: Origin::Owner };
    give(&host, "s", "stop", &decide(stop, None)).await;
    // The same ID again is a repeat.
    give(&host, "s", "client/again", &submit("a")).await;
    assert_eq!(asked.lock().len(), count);
    host.shutdown().await.unwrap();
}
