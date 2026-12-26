//! The same for a session with an actor: a prompt that a worker accepted and never
//! showed, and a late echo.
use super::{
    evidence::{Told, listen, look, nothing_in_the_hub, over, settle, shown, text, until},
    renamed::take,
    *,
};
use crate::{
    actor_runtime::Line, core::attempt_cmid, matrix_session_rules::session::Kind,
    server::session_actor::evidence::Evidence,
};

async fn begun(directory: &Path, machine: &Machine) -> Actors {
    let (mut actors, told) = begun_unheard(directory, machine).await;
    listen(&mut actors, told);
    actors
}

/// Nobody brings the actor what the Hub reports until somebody listens.
async fn begun_unheard(directory: &Path, machine: &Machine) -> (Actors, Told) {
    let (actors, told) = shown(directory, machine).await;
    actors.add_session("s").await;
    (actors.hub.hub()).mark_session("s", crate::core::SessionMark::Moved);
    maintain(&actors);
    (actors, told)
}

pub(super) fn kept(actors: &Actors) -> Vec<(Kind, Option<String>)> {
    let state = state(&actors.host, "s");
    let rows = state.drafts.iter();
    rows.map(|item| (item.kind, text(actors, &item.id)))
        .collect()
}

#[tokio::test]
async fn a_prompt_whose_worker_is_gone_becomes_one_draft_unless_the_agent_showed_it() {
    for echoed in [false, true] {
        for next in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let machine = Machine::default();
            let actors = begun(directory.path(), &machine).await;
            give(&actors.host, "s", "work", &submit("a")).await;
            actors.stage("s", Some(Stage::Delivered)).await;
            if echoed {
                machine.echo("s", "a", "a");
            }
            machine.settled().await;
            assert_eq!(kept(&actors), []);
            machine.lose_worker("s");
            over(&actors).await;
            if next {
                // It gets a new worker, but not while somebody still looks for the other
                // one. Then it is as any prompt in the queue of a crashed session.
                give(&actors.host, "s", "next", &submit("b")).await;
            }
            settle(&actors).await;
            if next && !echoed {
                assert_eq!(state(&actors.host, "s").queue.len(), 1);
                let (queue, _) = actors.hub.hub().queue_and_drafts("s", |_| true).unwrap();
                assert_eq!((queue.len(), queue[0].text.as_str()), (1, "b"));
                assert_eq!(machine.settled().await.len(), 1);
                let now = Rule::SendNow {
                    id: "b".to_owned(),
                    by: Origin::Owner,
                    command: None,
                };
                give(&actors.host, "s", "client/now", &decide(now, None)).await;
            }
            if next {
                assert!(machine.wait_for(2).await, "{}", actors.hub.explain().await);
                machine.settled().await;
            }
            let case = format!("echoed {echoed}, next {next}");
            let draft = vec![(Kind::Recovery, Some("a".to_owned()))];
            let expected = if echoed { Vec::new() } else { draft };
            assert_eq!(kept(&actors), expected, "{case}");
            actors.end(End::Crash).await;
            machine.lose_worker("s");
            let (mut actors, told) = shown(directory.path(), &machine).await;
            maintain(&actors);
            listen(&mut actors, told);
            settle(&actors).await;
            let of_a = |rows: Vec<(Kind, Option<String>)>| -> Vec<_> {
                let mut rows = rows;
                rows.retain(|(_, text)| text.as_deref() == Some("a"));
                rows
            };
            assert_eq!(of_a(kept(&actors)), expected, "{case}, after a restart");
            let sent = machine.settled().await;
            assert_eq!(sent.iter().filter(|one| one.id == "a").count(), 1, "{case}");
            actors.end(End::Release).await;
        }
    }
}

/// Nobody finds the prompt that was sent.
async fn lose_trace(actors: &Actors) {
    let epoch = state(&actors.host, "s").sent.unwrap().epoch;
    let absent = actors.hub.hub().actor_view("s").unwrap().way.unwrap();
    let absent = absent.sought;
    let gone = decide(
        Rule::NoTrace {
            epoch,
            own: absent.clone(),
            absent,
        },
        None,
    );
    give(&actors.host, "s", "gone", &gone).await;
}

/// Nobody could tell whether the prompt arrived, and its draft was made too early.
/// The echo proves that the agent has the prompt, also to a later process.
#[tokio::test]
async fn a_late_echo_takes_back_the_draft_that_nobody_changed() {
    for (edited, restarted) in [(false, false), (true, false), (false, true), (true, true)] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let mut actors = begun(directory.path(), &machine).await;
        give(&actors.host, "s", "work", &submit("a")).await;
        actors.stage("s", Some(Stage::Delivered)).await;
        machine.settled().await;
        lose_trace(&actors).await;
        if edited {
            edit(&actors).await;
        }
        if restarted {
            let before = kept(&actors);
            actors.end(End::Crash).await;
            let (next, told) = shown(directory.path(), &machine).await;
            actors = next;
            maintain(&actors);
            listen(&mut actors, told);
            settle(&actors).await;
            assert_eq!((before.len(), kept(&actors)), (1, before));
        }
        machine.echo("s", "a", "a");
        machine.settled().await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        let better = vec![(Kind::Recovery, Some("better".to_owned()))];
        let expected = if edited { better } else { Vec::new() };
        assert_eq!(kept(&actors), expected, "edited {edited}, {restarted}");
        assert_eq!(machine.settled().await.len(), 1, "sent again");
        actors.end(End::Release).await;
    }
}

/// The handler under the name of another provider: the lane does not offer it a Claude
/// prompt yet.
struct Offered(Prompts);

impl EffectHandler for Offered {
    fn session_places(&self) -> Option<Arc<Semaphore>> {
        self.0.session_places()
    }

    fn line(&self, request: &EffectRequest) -> Option<Line> {
        let line = self.0.line(request)?;
        Some(Line {
            provider: PROVIDER.to_owned(),
            ..line
        })
    }

    fn dispatch(&self, request: EffectRequest) -> BoxFuture<'_, anyhow::Result<EffectReply>> {
        self.0.dispatch(request)
    }

    fn dispatch_from(
        &self,
        request: EffectRequest,
        place: OwnedSemaphorePermit,
    ) -> BoxFuture<'_, anyhow::Result<EffectReply>> {
        self.0.dispatch_from(request, place)
    }
}

async fn offer_all(actors: &mut Actors) {
    actors.stop.send_replace(true);
    for task in std::mem::take(&mut actors.tasks) {
        task.await.unwrap();
    }
    actors.stop = watch::channel(false).0;
    actors.run_with(Offered(handler(&actors.hub, &actors.host)));
}

/// The worker has the prompt "a", and somebody has looked at the session before.
pub(super) async fn working(
    directory: &Path,
    machine: &Machine,
    claude: bool,
) -> (Actors, Evidence) {
    let (mut actors, told, evidence) = working_unheard(directory, machine, claude).await;
    listen(&mut actors, told);
    (actors, evidence)
}

async fn working_unheard(
    directory: &Path,
    machine: &Machine,
    claude: bool,
) -> (Actors, Told, Evidence) {
    let begun = asleep_unheard(directory, machine, claude).await;
    give(&begun.0.host, "s", "work", &submit("a")).await;
    begun.0.stage("s", Some(Stage::Delivered)).await;
    begun
}

/// A session that has had no prompt, and somebody has looked at it.
pub(super) async fn asleep_unheard(
    directory: &Path,
    machine: &Machine,
    claude: bool,
) -> (Actors, Told, Evidence) {
    let (mut actors, told) = shown(directory, machine).await;
    if claude {
        actors.hub.start_without_gap();
        actors.hub.add_session("s").await;
        offer_all(&mut actors).await;
    } else {
        actors.hub.add_session_of(PROVIDER, "s").await;
    }
    begin(&actors.host, "s").await;
    (actors.hub.hub()).mark_session("s", crate::core::SessionMark::Moved);
    maintain(&actors);
    let mut evidence = Evidence::default();
    while look(&actors, &mut evidence).await {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    (actors, told, evidence)
}

/// Until the store has the echo, for a process that comes later. The acknowledgement
/// to the Machine does not say that: this session has its transcript in the main Store,
/// and there it goes out when the row is queued.
async fn until_echoed(actors: &Actors) {
    let store = actors.hub.store();
    for _ in 0..3_000 {
        if store.prompt_echoed("s", "a").await.unwrap() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("no echo: {}", actors.hub.explain().await);
}

/// Until the draft is gone, or the echo was judged and the draft stays.
async fn look_until(actors: &Actors, evidence: &mut Evidence, expected: &[(Kind, Option<String>)]) {
    let mut judged = 0;
    for _ in 0..600 {
        judged += u32::from(!look(actors, evidence).await);
        tokio::time::sleep(Duration::from_millis(50)).await;
        if expected.is_empty() && kept(actors).is_empty() || judged == 40 {
            break;
        }
    }
    let explained = actors.hub.explain().await;
    assert_eq!(kept(actors), expected, "{explained}");
    assert!(expected.is_empty() || judged > 0, "{explained}");
}

pub(super) async fn edit(actors: &Actors) {
    let edit = Rule::EditDraft {
        id: state(&actors.host, "s").drafts[0].id.clone(),
        text: crate::matrix_session_rules::session::Text::Given,
        by: Origin::Owner,
    };
    give(&actors.host, "s", "edit", &decide(edit, Some("better"))).await;
}

/// Storing the draft takes so long that nobody waits for it any more, and the echo
/// comes meanwhile. Its word is behind the draft, so a person can still be faster.
#[tokio::test]
async fn an_echo_before_the_draft_is_stored_takes_it_back() {
    for claude in [true, false] {
        for edited in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let machine = Machine::default();
            let (mut actors, mut told, mut evidence) =
                working_unheard(directory.path(), &machine, claude).await;
            actors.hub.disconnect();
            machine.part_worker("s");
            actors.hub.reconnect(&machine).await;
            let gave_up = async {
                loop {
                    let began = std::time::Instant::now();
                    look(&actors, &mut evidence).await;
                    if began.elapsed() >= Duration::from_secs(10) {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            };
            let limit = Duration::from_secs(90);
            tokio::time::timeout(limit, gave_up).await.unwrap();
            machine.rejoin_worker("s");
            machine.echo("s", "a", "a");
            until_echoed(&actors).await;
            // One after the other, because the draft is there for a moment only.
            let mut order = vec![kept(&actors)];
            while told.bring_one().await {
                let now = kept(&actors);
                if order.last() != Some(&now) {
                    order.push(now);
                }
                if edited && order.len() == 2 {
                    break;
                }
            }
            let draft = vec![(Kind::Recovery, Some("a".to_owned()))];
            let mut wanted = vec![Vec::new(), draft];
            if edited {
                edit(&actors).await;
            } else {
                wanted.push(Vec::new());
            }
            assert_eq!(order, wanted, "claude {claude}, edited {edited}");
            listen(&mut actors, told);
            let better = vec![(Kind::Recovery, Some("better".to_owned()))];
            let expected = if edited { better } else { Vec::new() };
            look_until(&actors, &mut evidence, &expected).await;
            assert_eq!(machine.settled().await.len(), 1, "sent again");
            actors.end(End::Release).await;
        }
    }
}

/// The Controller ends after the echo is stored and before its actor hears of it.
#[tokio::test]
async fn an_echo_that_the_actor_did_not_hear_of_takes_the_draft_back_after_a_restart() {
    for edited in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let (actors, told) = begun_unheard(directory.path(), &machine).await;
        give(&actors.host, "s", "work", &submit("a")).await;
        actors.stage("s", Some(Stage::Delivered)).await;
        machine.settled().await;
        lose_trace(&actors).await;
        machine.echo("s", "a", "a");
        until_echoed(&actors).await;
        if edited {
            edit(&actors).await;
        }
        let before = kept(&actors);
        assert_eq!(before.len(), 1);
        drop(told);
        actors.end(End::Crash).await;
        let (mut actors, told) = shown(directory.path(), &machine).await;
        maintain(&actors);
        listen(&mut actors, told);
        assert_eq!(kept(&actors), before, "edited {edited}");
        let expected = if edited { before } else { Vec::new() };
        look_until(&actors, &mut Evidence::default(), &expected).await;
        assert_eq!(machine.settled().await.len(), 1, "sent again");
        actors.end(End::Release).await;
    }
}

/// Somebody has looked at the session before, and the Machine tells nothing of its
/// end: the worker is only missing.
#[tokio::test]
async fn a_prompt_whose_worker_is_missing_after_a_reconnect_becomes_one_draft() {
    for claude in [true, false] {
        for missing in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let machine = Machine::default();
            let (mut actors, mut evidence) = working(directory.path(), &machine, claude).await;
            actors.hub.disconnect();
            if missing {
                machine.part_worker("s");
            }
            actors.hub.reconnect(&machine).await;
            for _ in 0..100 {
                look(&actors, &mut evidence).await;
                if !kept(&actors).is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let draft = vec![(Kind::Recovery, Some("a".to_owned()))];
            let expected = if missing { draft } else { Vec::new() };
            assert_eq!(
                kept(&actors),
                expected,
                "claude {claude}, missing {missing}"
            );
            give(&actors.host, "s", "client/again", &drain()).await;
            assert_eq!(
                machine.settled().await.len(),
                1,
                "claude {claude}: sent again"
            );
            if claude {
                forget_dispatches(&actors);
            }
            // The worker was there after all.
            if missing {
                machine.rejoin_worker("s");
            }
            machine.echo("s", "a", "a");
            until_kept(&actors, &[]).await;
            assert_eq!(machine.settled().await.len(), 1, "claude {claude}");
            actors.end(End::Release).await;
        }
    }
}

/// The connection ends between two events of the worker. When the worker comes back
/// it repeats the one that was lost before it echoes the prompt.
#[tokio::test]
async fn a_late_echo_is_heard_after_an_event_that_the_connection_lost() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut actors = begun(directory.path(), &machine).await;
    settle(&actors).await;
    machine.lose_events_after(Some(1));
    give(&actors.host, "s", "work", &submit("a")).await;
    actors.stage("s", Some(Stage::Delivered)).await;
    until("only the start of the turn is heard", || {
        machine.last_seq("s") == 2 && machine.unread("s") == 1
    })
    .await;
    actors.hub.disconnect();
    machine.part_worker("s");
    machine.lose_events_after(None);
    actors.hub.reconnect(&machine).await;
    settle(&actors).await;
    assert_eq!(kept(&actors), [(Kind::Recovery, Some("a".to_owned()))]);
    machine.rejoin_worker("s");
    machine.echo("s", "a", "a");
    until_kept(&actors, &[]).await;
    assert_eq!(machine.settled().await.len(), 1, "sent again");
    actors.end(End::Release).await;
}

/// So many prompts left since then that the Hub knows none of before.
fn forget_dispatches(actors: &Actors) {
    let (hub, by) = (
        actors.hub.hub(),
        crate::prompt_origin::DeliveryOrigin::Owner,
    );
    for n in 0.. {
        if hub.prompt_dispatch_record("s", "a").is_none() {
            return;
        }
        hub.record_prompt_dispatch("s", format!("later-{n}"), by.clone(), by.clone(), n);
    }
}

async fn until_kept(actors: &Actors, expected: &[(Kind, Option<String>)]) {
    for _ in 0..250 {
        if kept(actors) == expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(kept(actors), expected);
}

/// Its message ID belonged to another prompt, so it left under that of the attempt.
#[tokio::test]
async fn a_late_echo_under_the_id_of_the_attempt_takes_back_the_draft() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = begun(directory.path(), &machine).await;
    take(&actors.hub, "s", "a").await;
    give(&actors.host, "s", "work", &submit("a")).await;
    actors.stage("s", Some(Stage::Delivered)).await;
    let sent = machine.settled().await;
    let epoch = state(&actors.host, "s").sent.unwrap().epoch;
    let attempt = attempt_cmid("s", 1, epoch);
    assert_eq!(sent[0].id, attempt);
    lose_trace(&actors).await;
    assert_eq!(kept(&actors).len(), 1);
    machine.echo("s", &attempt, "a");
    until_kept(&actors, &[]).await;
    assert_eq!(machine.settled().await.len(), 1, "sent again");
    actors.end(End::Release).await;
}

/// The Hub makes no draft of a notice that an actor sent. The actor does, with the whole
/// text: after a restart, or when its lane has waited its four minutes for the answer.
/// Here the lane waits five seconds.
#[tokio::test]
async fn a_notice_that_was_lost_with_its_connection_is_a_draft_of_the_actor() {
    use super::super::login::MACHINE;
    use super::notices::tell;
    use crate::remote_runtime::notice_recovery::{Look, recover_notices_of_connection};

    const NOTICE: &str = "call-notice:lost";
    for restart in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let (mut actors, told) = shown(directory.path(), &machine).await;
        actors.stop_effects().await;
        actors.stop = watch::channel(false).0;
        let soon = Duration::from_secs(5);
        actors.run_with(handler(&actors.hub, &actors.host).with_patience(soon));
        actors.add_session("s").await;
        (actors.hub.hub()).mark_session("s", crate::core::SessionMark::Moved);
        maintain(&actors);
        listen(&mut actors, told);
        settle(&actors).await;
        machine.lose_prompts(true);
        give(&actors.host, "s", "tell", &tell(NOTICE)).await;
        give(&actors.host, "s", "drain", &drain()).await;
        until("it is lost", || machine.lost_prompt().is_some()).await;
        machine.lose_prompts(false);
        if restart {
            actors.end(End::Crash).await;
            let (next, told) = shown(directory.path(), &machine).await;
            actors = next;
            (actors.hub.hub()).mark_session("s", crate::core::SessionMark::Moved);
            maintain(&actors);
            listen(&mut actors, told);
        } else {
            actors.hub.disconnect();
            actors.hub.reconnect(&machine).await;
        }
        let (hub, store) = (actors.hub.hub(), actors.hub.store());
        let runtime = actors.hub.state().runtime_router.runtime(MACHINE).unwrap();
        let mut evidence = Evidence::default();
        until_drafted(&actors, &mut evidence, async || {
            let unseen = |_: String, _: String| async { Ok(Some(false)) };
            let look = &mut Look::default();
            recover_notices_of_connection(&hub, &store, &runtime, MACHINE, look, unseen).await;
        })
        .await;
        let draft = (Kind::Recovery, Some(format!("text of {NOTICE}")));
        assert_eq!(kept(&actors), [draft], "restart {restart}");
        assert!(state(&actors.host, "s").queue.is_empty());
        // A person sees this one draft, and the Hub has none of its own.
        let seen = actors.hub.seen("s", &format!("text of {NOTICE}"));
        assert_eq!(seen, (0, 1, 0), "restart {restart}");
        nothing_in_the_hub(&actors).await;
        assert!(machine.settled().await.is_empty(), "sent again");
        actors.end(End::Release).await;
    }
}

/// Until the actor keeps a draft. `round` runs between two looks.
async fn until_drafted(actors: &Actors, evidence: &mut Evidence, round: impl AsyncFn()) {
    for _ in 0..600 {
        round().await;
        look(actors, evidence).await;
        if !kept(actors).is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!(
        "no draft: {:?}\n{}",
        state(&actors.host, "s"),
        actors.hub.explain().await
    );
}
