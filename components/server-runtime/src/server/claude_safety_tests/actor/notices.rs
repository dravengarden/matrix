//! H34: a notice that the actor of a session was told leaves once, under its own
//! ID, by the way and at the pace of every other prompt of its account.
use super::*;
use crate::{
    matrix_session_rules::work::{Command as ToSession, NoticeSource, NoticeState},
    session_rows as rows,
};

const NOTICE: &str = "call-notice:n";

fn work(command: ToSession) -> Command {
    Command::Work {
        command,
        open: true,
        unread: false,
        context: Context::Open,
    }
}

fn tell(notice: &str) -> Command {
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
async fn told(host: &Host, session: &str, notice: &str) -> EffectRequest {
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
    // The lane may ask for the old one once more.
    let reply = ask(&prompts, request).await;
    assert_eq!(reply.outcome, EffectOutcome::NotApplied);
    // A name alone is no notice: this one was never told.
    let mut foreign = decided(&host, "s", "typed").await;
    foreign.payload["cmid"] = json!("call-notice:foreign");
    let reply = ask(&prompts, foreign).await;
    assert_eq!(reply.outcome, EffectOutcome::NotApplied);
    assert!(machine.settled().await.is_empty());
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
    let hold = hub.store().hold_notices().unwrap();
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
fn returned(host: &Host) -> Command {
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
    let gap = Duration::from_millis(1_500);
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
        assert!(apart >= gap - Duration::from_millis(200), "{asked:?}");
    }
    hold_account(hub.state(), "held").await;
    let reply = ask(&prompts, held).await;
    assert_eq!(reply.outcome, EffectOutcome::NotApplied);
    assert_eq!(reply.result[ACCOUNT_REFUSED], Value::Bool(true));
    assert_eq!(machine.settled().await.len(), 3);
}
