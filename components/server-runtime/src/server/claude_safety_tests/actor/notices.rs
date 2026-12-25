//! H34: a notice that the actor of a session was told leaves once, under its own
//! ID, by the way and at the pace of every other prompt of its account.
use super::{
    evidence::{nothing_in_the_hub, shown},
    *,
};
use crate::{
    core::{ActorPromptEnd, Of},
    matrix_session_rules::work::{Command as ToSession, NoticeSource, NoticeState},
    session_rows as rows,
};

pub(super) const NOTICE: &str = "call-notice:n";

fn work(command: ToSession) -> Command {
    Command::Work {
        command,
        open: true,
        unread: false,
        context: Context::Open,
    }
}

pub(super) fn tell(notice: &str) -> Command {
    work(ToSession::Tell {
        notice: notice.into(),
        text: format!("text of {notice}"),
        source: NoticeSource::ManagedCall,
        clear_generation: None,
        ends: None,
    })
}

fn untell(notice: &str) -> Command {
    let notice = notice.into();
    work(ToSession::Untell { notice })
}

fn row(host: &Host, session: &str, notice: &str) -> rows::Notice {
    let read = |db: &_| rows::notice(db, session, notice);
    host.ledger().read(read).unwrap().unwrap()
}

/// The actor decided to send this notice; what the handler gets.
pub(super) async fn told(host: &Host, session: &str, notice: &str) -> EffectRequest {
    give(host, session, &format!("tell/{notice}"), &tell(notice)).await;
    give(host, session, &format!("drain/{notice}"), &drain()).await;
    let request = leaving(host, session, Origin::controller("managed_call"));
    assert_eq!(request.payload["cmid"], notice);
    request
}

/// Once, with the ID of the notice, and its row follows the turn.
#[tokio::test]
async fn a_told_notice_leaves_once_under_its_own_id() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = Actors::start(directory.path(), &machine).await;
    actors.add_session("s").await;
    give(&actors.host, "s", "tell", &tell(NOTICE)).await;
    give(&actors.host, "s", "drain", &drain()).await;
    assert!(machine.wait_for(1).await, "{}", actors.hub.explain().await);
    actors.stage("s", Some(Stage::Delivered)).await;
    assert_not_in_the_hub(&actors, "s", NOTICE);
    // The same work reports it again.
    give(&actors.host, "s", "tell again", &tell(NOTICE)).await;
    let sent = machine.settled().await;
    assert_eq!(sent.len(), 1);
    let text = format!("text of {NOTICE}");
    assert_eq!((sent[0].id.as_str(), &sent[0].text), (NOTICE, &text));
    let state = NoticeState::Sent { turn_over: false };
    let row = row(&actors.host, "s", NOTICE);
    assert_eq!(Some(row.state.as_str()), state.name());
    actors.end(End::Release).await;
}

/// Its work settled before the handler had it. Neither the frame nor another
/// attempt leaves.
#[tokio::test]
async fn a_notice_that_was_read_or_withdrawn_does_not_leave() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let hub = HubController::start(directory.path(), &machine).await;
    let host = home(directory.path()).await;
    hub.add_session_of(PROVIDER, "s").await;
    begin(&host, "s").await;
    let request = told(&host, "s", NOTICE).await;
    give(&host, "s", "untell", &untell(NOTICE)).await;
    let prompts = handler(&hub, &host);
    let reply = ask(&prompts, copy(&request)).await;
    assert_eq!(reply.outcome, EffectOutcome::NotApplied, "{reply:?}");
    give(&host, "s", "returned", &returned(&host)).await;
    let left = state(&host, "s");
    assert!(left.sent.is_none() && left.queue.is_empty(), "{left:?}");
    let withdrawn = NoticeState::Withdrawn.name();
    assert_eq!(Some(row(&host, "s", NOTICE).state.as_str()), withdrawn);
    // Nobody asks for the old one twice. The actor has no prompt that leaves any
    // more, so it does not say that this one certainly stayed.
    let again = try_ask(&prompts, request).await.unwrap_err();
    assert_eq!(
        again.to_string(),
        "the actor does not know whether this prompt left before"
    );
    // A name alone is no notice: this one was never told.
    let mut foreign = decided(&host, "s", "typed").await;
    foreign.payload["cmid"] = json!("call-notice:foreign");
    let reply = ask(&prompts, foreign).await;
    assert_eq!(reply.outcome, EffectOutcome::NotApplied);
    assert!(machine.settled().await.is_empty());
}

/// The first prompt of the lane comes back to its actor before the handler reads it.
struct ComesBack {
    prompts: Prompts,
    host: Arc<Host>,
    asked: Arc<Mutex<Vec<bool>>>,
}

impl EffectHandler for ComesBack {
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
        Box::pin(async move {
            if self.asked.lock().is_empty() {
                give(&self.host, "s", "untell", &untell(NOTICE)).await;
                give(&self.host, "s", "returned", &returned(&self.host)).await;
            }
            let reply = self.prompts.dispatch_from(request, place).await;
            self.asked.lock().push(reply.is_ok());
            reply
        })
    }
}

/// The lane reports the error as unknown. That is an answer about a prompt that the
/// actor no longer has, so it holds nothing, and the next prompt leaves.
#[tokio::test]
async fn an_unknown_end_of_an_old_prompt_holds_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut actors = Actors::start(directory.path(), &machine).await;
    actors.stop_effects().await;
    actors.add_session("s").await;
    let asked = Arc::new(Mutex::new(Vec::new()));
    actors.stop = watch::channel(false).0;
    actors.run_with(ComesBack {
        prompts: handler(&actors.hub, &actors.host),
        host: Arc::clone(&actors.host),
        asked: Arc::clone(&asked),
    });
    tokio::time::sleep(LANE_LOOKED).await;
    give(&actors.host, "s", "tell", &tell(NOTICE)).await;
    give(&actors.host, "s", "drain", &drain()).await;
    // The actor has taken the report of the lane.
    let reported = || {
        let count = "SELECT count(*) FROM effects JOIN effect_schedule USING(effect_id)
             WHERE execution='Abandoned' AND reported=1
             AND NOT EXISTS(SELECT 1 FROM deliveries)";
        let read = |db: &crate::actor_ledger::Connection| {
            Ok(db.query_row(count, [], |row| row.get::<_, i64>(0))?)
        };
        actors.host.ledger().read(read).unwrap()
    };
    for _ in 0..500 {
        if reported() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(reported(), 1);
    assert_eq!(*asked.lock(), [false]);
    assert!(machine.settled().await.is_empty());
    let left = state(&actors.host, "s");
    assert!(left.sent.is_none() && left.queue.is_empty() && left.drafts.is_empty());
    assert!(!left.paused && !left.stop_asked && left.delivery_hold.is_none());
    assert_eq!(left.stop, stop::State::default());
    let withdrawn = NoticeState::Withdrawn.name();
    assert_eq!(
        Some(row(&actors.host, "s", NOTICE).state.as_str()),
        withdrawn
    );

    give(&actors.host, "s", "client/next", &submit("next")).await;
    assert!(machine.wait_for(1).await, "{}", actors.hub.explain().await);
    actors.stage("s", Some(Stage::Delivered)).await;
    let sent = machine.settled().await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].id, "next");
    assert_eq!(*asked.lock(), [false, true]);
    actors.end(End::Release).await;
}

fn waits(host: &Host) -> Vec<Option<String>> {
    let queue = state(host, "s").queue;
    queue.into_iter().map(|item| item.cmid).collect()
}

fn is(host: &Host, expected: NoticeState) -> bool {
    Some(row(host, "s", NOTICE).state.as_str()) == expected.name()
}

/// The connection ends while a notice waits in it for the worker. It certainly did not
/// leave, so it is the head of the actor's queue again at once. When the Machine is back,
/// it leaves once.
#[tokio::test]
async fn a_notice_that_never_left_a_lost_connection_waits_again() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut actors = Actors::start(directory.path(), &machine).await;
    actors.add_session("s").await;
    maintain(&actors);
    machine.lose_launches(true);
    give(&actors.host, "s", "tell", &tell(NOTICE)).await;
    give(&actors.host, "s", "drain", &drain()).await;
    let asked = async {
        while machine.asked_to_start().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let limit = Duration::from_secs(60);
    tokio::time::timeout(limit, asked).await.unwrap();
    actors.hub.disconnect();
    actors.stage("s", None).await;
    assert_eq!(waits(&actors.host), [Some(NOTICE.to_owned())]);
    assert!(is(&actors.host, NoticeState::Waiting));
    assert!(machine.settled().await.is_empty());
    assert_not_in_the_hub(&actors, "s", &format!("text of {NOTICE}"));
    machine.lose_launches(false);
    actors.hub.reconnect(&machine).await;
    assert!(machine.wait_for(1).await, "{}", actors.hub.explain().await);
    actors.stage("s", Some(Stage::Delivered)).await;
    assert_eq!(machine.settled().await.len(), 1);
    actors.end(End::Release).await;
}

/// The Machine refuses a notice, twice, and no worker had it. It waits at the head of the
/// actor's queue, also over a crash, until somebody lets the queue go on. Then it leaves
/// once.
#[tokio::test]
async fn a_refused_notice_waits_again_and_leaves_once() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = Actors::start(directory.path(), &machine).await;
    actors.add_session("s").await;
    machine.refuse_prompts(Some("the worker takes no prompt"));
    give(&actors.host, "s", "tell", &tell(NOTICE)).await;
    give(&actors.host, "s", "drain", &drain()).await;
    let refused = async {
        while state(&actors.host, "s").came_back.is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let limit = Duration::from_secs(60);
    tokio::time::timeout(limit, refused).await.unwrap();
    machine.refuse_prompts(None);
    assert_eq!(waits(&actors.host), [Some(NOTICE.to_owned())]);
    assert!(is(&actors.host, NoticeState::Waiting));
    assert!(machine.settled().await.is_empty());
    assert_not_in_the_hub(&actors, "s", &format!("text of {NOTICE}"));
    actors.end(End::Crash).await;
    let actors = Actors::start(directory.path(), &machine).await;
    assert!(machine.settled().await.is_empty(), "sent by a restart");
    assert_eq!(waits(&actors.host), [Some(NOTICE.to_owned())]);
    // Maintenance does not try a refusal again that says nothing about waiting.
    give(&actors.host, "s", "retry", &drain()).await;
    assert!(machine.settled().await.is_empty(), "sent by maintenance");
    // As when its worker is there again, or the queue changes.
    let rule = Rule::Drain {
        by: Drain::Automatic,
        row: None,
        revive: true,
    };
    give(&actors.host, "s", "go on", &decide(rule, None)).await;
    let left = machine.wait_for(1).await;
    let now = state(&actors.host, "s");
    assert!(left, "{now:?}\n{}", actors.hub.explain().await);
    actors.stage("s", Some(Stage::Delivered)).await;
    give(&actors.host, "s", "tell again", &tell(NOTICE)).await;
    give(&actors.host, "s", "once more", &drain()).await;
    assert_eq!(machine.settled().await.len(), 1);
    actors.end(End::Release).await;
}

/// The Machine cannot say whether the agent has the notice. It is unconfirmed at once and
/// never sent again by itself: not when the refusal comes twice, when the queue goes on,
/// when the same work reports it again, or after a crash.
#[tokio::test]
async fn an_unclear_refusal_never_sends_a_notice_again() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = Actors::start(directory.path(), &machine).await;
    actors.add_session("s").await;
    machine.refuse_prompts(Some("delivery_ambiguous: the worker changed"));
    give(&actors.host, "s", "tell", &tell(NOTICE)).await;
    give(&actors.host, "s", "drain", &drain()).await;
    actors.stage("s", Some(Stage::Unconfirmed)).await;
    machine.refuse_prompts(None);
    assert!(is(&actors.host, NoticeState::Unconfirmed));
    give(&actors.host, "s", "again", &drain()).await;
    give(&actors.host, "s", "tell again", &tell(NOTICE)).await;
    assert_eq!(machine.settled().await.len(), 1);
    assert!(waits(&actors.host).is_empty());
    assert_not_in_the_hub(&actors, "s", &format!("text of {NOTICE}"));
    actors.end(End::Crash).await;
    let actors = Actors::start(directory.path(), &machine).await;
    give(&actors.host, "s", "after", &drain()).await;
    assert_eq!(machine.settled().await.len(), 1, "sent again");
    assert!(waits(&actors.host).is_empty());
    actors.end(End::Release).await;
}

/// The same for a Claude session, whose actor sends nothing through the lane yet.
#[tokio::test]
async fn an_unclear_refusal_never_sends_a_notice_to_claude_again() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let hub = HubController::start(directory.path(), &machine).await;
    let host = home(directory.path()).await;
    hub.add_session("s").await;
    begin(&host, "s").await;
    let request = told(&host, "s", NOTICE).await;
    machine.refuse_prompts(Some("delivery_ambiguous: the worker changed"));
    let prompts = handler(&hub, &host);
    assert!(try_ask(&prompts, copy(&request)).await.is_err());
    machine.refuse_prompts(None);
    // What the lane tells the actor then.
    let epoch = state(&host, "s").sent.unwrap().epoch;
    give(
        &host,
        "s",
        "end",
        &decide(Rule::Unconfirmed { epoch }, None),
    )
    .await;
    let again = try_ask(&prompts, request).await;
    assert!(again.is_err(), "offered again: {again:?}");
    assert_eq!(machine.settled().await.len(), 1);
    assert_eq!(hub.seen("s", &format!("text of {NOTICE}")).0, 0);
}

/// The Machine proves only after the wait was given up that no agent has the notice. By
/// then it counts as uncertain, and that stays: no copy waits anywhere, and nothing sends
/// it again.
#[tokio::test]
async fn a_late_refusal_changes_nothing_about_an_uncertain_notice() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let (actors, _told) = shown(directory.path(), &machine).await;
    actors.add_session("s").await;
    let hub = actors.hub.hub();
    hub.mark_session("s", crate::core::SessionMark::Moved);
    assert!(hub.is_actor_session("s"));
    machine.lose_prompts(true);
    give(&actors.host, "s", "tell", &tell(NOTICE)).await;
    give(&actors.host, "s", "drain", &drain()).await;
    let sent = async {
        while machine.lost_prompt().is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let limit = Duration::from_secs(60);
    tokio::time::timeout(limit, sent).await.unwrap();
    machine.lose_prompts(false);
    let command = machine.lost_prompt().unwrap();
    // As when the wait is over.
    let reason = "the Machine did not answer".to_owned();
    let end = ActorPromptEnd::Unconfirmed { reason };
    assert!(hub.end_actor_prompt("s", Of::Command(&command), end));
    actors.stage("s", Some(Stage::Unconfirmed)).await;
    for _ in 0..2 {
        machine.refuse_late("s", &command);
        assert!(machine.settled().await.is_empty());
    }
    give(&actors.host, "s", "again", &drain()).await;
    assert!(machine.settled().await.is_empty(), "sent again");
    assert!(is(&actors.host, NoticeState::Unconfirmed));
    assert!(waits(&actors.host).is_empty());
    nothing_in_the_hub(&actors).await;
    actors.end(End::Release).await;
}

/// A start that moves the notices into the ledger holds those of actors too.
#[tokio::test]
async fn a_notice_waits_while_the_notices_move() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let hub = HubController::start(directory.path(), &machine).await;
    let host = home(directory.path()).await;
    hub.add_session_of(PROVIDER, "s").await;
    begin(&host, "s").await;
    let request = told(&host, "s", NOTICE).await;
    let hold = hub.store().hold_notices_late();
    let prompts = handler(&hub, &host);
    let reply = ask(&prompts, copy(&request)).await;
    assert_eq!(reply.outcome, EffectOutcome::NotApplied, "{reply:?}");
    assert_eq!(reply.result[PASSES], json!(true));
    assert!(machine.settled().await.is_empty());
    drop(hold);
    give(&host, "s", "held", &returned(&host)).await;
    give(&host, "s", "again", &drain()).await;
    let request = leaving(&host, "s", Origin::controller("managed_call"));
    let reply = ask(&prompts, request).await;
    assert_eq!(reply.outcome, EffectOutcome::Applied, "{reply:?}");
    assert_eq!(machine.settled().await.len(), 1);
}

/// The prompt that leaves came back, for a reason that passes.
pub(super) fn returned(host: &Host) -> Command {
    let epoch = state(host, "s").sent.unwrap().epoch;
    let rule = Rule::Returned {
        epoch,
        keeps_request: true,
        passes: true,
        reason: None,
    };
    decide(rule, None)
}

/// After an outage the notices of actors and the prompts of the Hub, all of one
/// Claude account, start in one common turn. A hold on the account stops them.
#[tokio::test]
async fn notices_keep_the_pace_and_the_holds_of_their_account() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let hub = HubController::start(directory.path(), &machine).await;
    let host = home(directory.path()).await;
    let mut requests = Vec::new();
    for session in ["one", "two", "held"] {
        hub.add_session(session).await;
        begin(&host, session).await;
        requests.push(told(&host, session, NOTICE).await);
    }
    let held = requests.pop().unwrap();
    hub.add_session("hub").await;
    let gap = Duration::from_secs(4);
    hub.pace_starts(gap);
    let prompts = handler(&hub, &host);
    hub.submit("hub", "x", "x").await;
    let mut waited = 0;
    while let Some(request) = requests.last() {
        let reply = ask(&prompts, copy(request)).await;
        if reply.outcome == EffectOutcome::Applied {
            requests.pop();
            continue;
        }
        assert_eq!(reply.outcome, EffectOutcome::NotApplied);
        waited += 1;
        assert!(waited < 600, "never sent");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(waited > 0, "nobody waited for a turn");
    assert!(machine.wait_for(3).await, "{}", hub.explain().await);
    let asked = machine.asked_to_start();
    assert_eq!(asked.len(), 3);
    for pair in asked.windows(2) {
        let apart = pair[1].1 - pair[0].1;
        // Measured where they arrive, and a busy host delays one more than another.
        assert!(apart >= gap - Duration::from_secs(1), "{asked:?}");
    }
    hold_account(hub.state(), "held").await;
    let reply = ask(&prompts, held).await;
    assert_eq!(reply.outcome, EffectOutcome::NotApplied);
    assert_eq!(reply.result[ACCOUNT_REFUSED], Value::Bool(true));
    assert_eq!(machine.settled().await.len(), 3);
}
