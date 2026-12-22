use super::*;
use crate::prompt_origin::RequestCaller;

const S: &str = "s";
const PERSON: &RequestCaller = &RequestCaller::Person;

type Sent = mpsc::Receiver<DispatchReq>;

fn session(provider: &str) -> (Hub, Sent) {
    let hub = Hub::new();
    let (tx, rx) = mpsc::channel(64);
    hub.set_dispatch_tx(tx);
    hub.create_local_session(
        S.to_owned(),
        provider.to_owned(),
        "/tmp".to_owned(),
        "t".to_owned(),
        SessionOrigin::Web,
        false,
    );
    hub.set_status(S, Status::Crashed, Some("exit 1".into()));
    (hub, rx)
}

/// The session's agent asks for a wakeup that is due at `at`.
fn wake(hub: &Hub, at: i64) -> bool {
    hub.rearm_wakeup(S, at, format!("wake {at}"));
    let generation = hub.wakeup_generation(S).unwrap();
    hub.fire_wakeup(S, generation, format!("wake {at}"))
}

fn schedule(hub: &Hub, text: &str) -> String {
    let past = now_ms() - 5_000;
    let id = Some(text.to_owned());
    hub.schedule_draft(
        S,
        None,
        id,
        text.into(),
        vec![],
        past,
        Delivery::Back,
        PERSON,
    );
    let drafts = hub.queue_and_drafts(S, |_| true).unwrap().1;
    drafts.into_iter().find(|row| row.text == text).unwrap().id
}

fn notice(hub: &Hub, name: &str) {
    hub.submit_call_notice(S, name, name.to_owned());
}

fn send(hub: &Hub, text: &str) {
    hub.submit(S, text.into(), vec![], Some(text.into()), PERSON);
}

/// What was dispatched since; each worker took its prompt.
fn sent(rx: &mut Sent) -> Vec<String> {
    let mut texts = Vec::new();
    while let Ok(req) = rx.try_recv() {
        texts.push(req.text);
    }
    texts
}

fn crash(hub: &Hub) {
    hub.set_status(S, Status::Starting, None);
    hub.set_status(S, Status::Busy, None);
    hub.set_status(S, Status::Crashed, Some("exit 1".into()));
}

fn finish_turn(hub: &Hub) {
    hub.set_status(S, Status::Busy, None);
    hub.set_status(S, Status::Running, None);
}

fn queued(hub: &Hub) -> Vec<String> {
    let queue = hub.queue_and_drafts(S, |_| true).unwrap().0;
    queue.into_iter().map(|row| row.text).collect()
}

fn told(hub: &Hub) -> usize {
    let sessions = hub.inner.sessions.lock();
    let told = |entry: &&Envelope| matches!(&entry.event, Event::Lifecycle { detail: Some(detail), .. } if detail == HELD_DETAIL);
    sessions.get(S).unwrap().log.iter().filter(told).count()
}

/// A failed session whose one automatic start failed as well.
fn spent() -> (Hub, Sent) {
    let (hub, mut rx) = session("claude-code");
    assert!(wake(&hub, 1));
    assert_eq!(sent(&mut rx), ["wake 1"]);
    crash(&hub);
    (hub, rx)
}

#[test]
fn a_failed_claude_session_restarts_once_for_everything_nobody_asked_for() {
    type Try = fn(&Hub, i64);
    let tries: [Try; 3] = [
        |hub, n| {
            wake(hub, n);
        },
        |hub, n| {
            let draft = schedule(hub, &format!("later {n}"));
            hub.fire_scheduled_draft(S, &draft);
        },
        |hub, n| notice(hub, &format!("call {n}")),
    ];
    for first in tries {
        for second in tries {
            let (hub, mut rx) = session("claude-code");
            first(&hub, 1);
            assert_eq!(sent(&mut rx).len(), 1);
            crash(&hub);
            for n in 2..5 {
                second(&hub, n);
                crash_report_again(&hub);
            }
            assert!(sent(&mut rx).is_empty());
            assert_eq!(told(&hub), 1, "one message, not one per prompt");
            assert_eq!(hub.latest_crash_detail(S).as_deref(), Some("exit 1"));
        }
    }
}

/// A repeated snapshot of the same failure starts nothing.
fn crash_report_again(hub: &Hub) {
    hub.project_runtime_status(S, Status::Crashed, Some("exit 1".into()));
    hub.retry_resource_wait(S);
}

#[test]
fn what_waits_stays_stored() {
    let (hub, mut rx) = spent();
    assert!(!wake(&hub, 2));
    let draft = schedule(&hub, "later");
    hub.fire_scheduled_draft(S, &draft);
    notice(&hub, "one");
    notice(&hub, "two");
    assert!(sent(&mut rx).is_empty());
    assert_eq!(queued(&hub), ["one", "two"]);
    let sessions = hub.inner.sessions.lock();
    let s = sessions.get(S).unwrap();
    assert_eq!(s.committed_wakeup.as_ref().unwrap().1, 2);
    assert_eq!(s.drafts.len(), 1);
    assert!(
        !s.dispatched_cmids
            .iter()
            .any(|seen| seen.cmid.contains("notice"))
    );
}

/// The owner's message goes first, then the notices, one per turn.
#[tokio::test]
async fn a_message_of_the_owner_goes_first_and_the_rest_follows() {
    let (hub, mut rx) = spent();
    let (tx, mut timers) = mpsc::channel(16);
    *hub.inner.scheduler_tx.lock() = Some(tx);
    let draft = schedule(&hub, "later");
    hub.fire_scheduled_draft(S, &draft);
    assert!(!wake(&hub, 2));
    while timers.try_recv().is_ok() {}
    notice(&hub, "one");
    notice(&hub, "two");
    send(&hub, "hello");
    assert_eq!(sent(&mut rx), ["hello"]);
    let mut armed = Vec::new();
    while let Ok(timer) = timers.try_recv() {
        match timer {
            crate::scheduler::ScheduleCmd::Arm { fire_at_ms, .. } => {
                armed.push(fire_at_ms.to_string());
            }
            crate::scheduler::ScheduleCmd::ArmDraft { draft_id, .. } => armed.push(draft_id),
            _ => {}
        }
    }
    assert_eq!(armed, ["2".to_owned(), draft]);
    for text in ["one", "two"] {
        finish_turn(&hub);
        assert_eq!(sent(&mut rx), [text]);
    }
    finish_turn(&hub);
    assert!(sent(&mut rx).is_empty());
}

/// Notices that nothing had tried to send yet do not hold the owner back.
#[test]
fn a_message_passes_notices_queued_before_the_failure() {
    let (hub, mut rx) = session("claude-code");
    assert!(wake(&hub, 1));
    assert_eq!(sent(&mut rx), ["wake 1"]);
    hub.set_status(S, Status::Busy, None);
    notice(&hub, "one");
    hub.set_status(S, Status::Crashed, None);
    send(&hub, "hello");
    assert_eq!(sent(&mut rx), ["hello"]);
    assert_eq!(queued(&hub), ["one"]);
}

#[test]
fn a_reset_allows_one_more_start() {
    let (hub, mut rx) = spent();
    assert!(!wake(&hub, 2));
    hub.lift_automatic_hold(S);
    assert!(wake(&hub, 2));
    assert_eq!(sent(&mut rx), ["wake 2"]);
    crash(&hub);
    assert!(!wake(&hub, 3));
    assert!(sent(&mut rx).is_empty());
    assert_eq!(told(&hub), 2, "once per hold");
}

#[test]
fn a_notice_the_owner_sends_now_lifts_the_hold() {
    let (hub, mut rx) = spent();
    notice(&hub, "one");
    hub.drain_now(S, PERSON);
    assert_eq!(sent(&mut rx), ["one"]);
    assert!(hub.automatic_restart(S).is_none());
}

/// The dispatcher may return the counted prompt before any worker started,
/// for example while its account is held. That was no attempt.
#[test]
fn a_start_that_came_back_unsent_may_go_again() {
    let (hub, mut rx) = session("claude-code");
    notice(&hub, "one");
    let req = rx.try_recv().unwrap();
    let cmid = req.cmid.clone();
    hub.requeue_prompt(S, "one".into(), vec![], cmid, None, None);
    drop(req);
    hub.retry_resource_wait(S);
    assert_eq!(sent(&mut rx), ["one"]);
    assert_eq!(told(&hub), 0);
}

#[test]
fn the_count_survives_a_restart_and_an_older_controller_ignores_it() {
    let (hub, _rx) = spent();
    let key = format!("{}{S}", settings_keys::SESSION_AUTOMATIC_RESTART_PREFIX);
    let stored = hub.setting(&key).unwrap();
    let (next, mut rx) = session("claude-code");
    next.load_settings(vec![
        (key, stored),
        (format!("unknown_to_this_release:{S}"), true.into()),
    ]);
    assert!(!wake(&next, 2));
    notice(&next, "one");
    assert!(sent(&mut rx).is_empty());
}

#[test]
fn other_providers_and_sessions_that_did_not_fail_are_not_counted() {
    let (codex, mut rx) = session("codex");
    for at in 1..4 {
        assert!(wake(&codex, at));
        assert_eq!(sent(&mut rx).len(), 1);
        crash(&codex);
    }
    let (claude, mut rx) = session("claude-code");
    claude.set_status(S, Status::Busy, None);
    for at in 1..4 {
        claude.set_status(S, Status::Exited, None);
        assert!(wake(&claude, at));
        assert_eq!(sent(&mut rx).len(), 1);
        finish_turn(&claude);
    }
}
