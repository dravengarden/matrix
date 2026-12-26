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

/// A timer of the session goes off. Whether its prompt left the timers. Claude
/// wakes itself, so there it is a scheduled message, and else a wakeup.
fn wake(hub: &Hub, at: i64) -> bool {
    if hub.wakes_itself(S) {
        let text = format!("wake {at}");
        let held = || {
            let drafts = hub.queue_and_drafts(S, |_| true).unwrap().1;
            let row = drafts.into_iter().find(|row| row.text == text);
            row.map(|row| row.id)
        };
        let draft = held().unwrap_or_else(|| schedule(hub, &text));
        hub.fire_scheduled_draft(S, &draft);
        return held().is_none();
    }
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
    let kept: Vec<_> = s.drafts.iter().map(|row| row.text.as_str()).collect();
    assert_eq!(kept, ["wake 2", "later"]);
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
    let kept = hub.queue_and_drafts(S, |_| true).unwrap().1;
    let kept: Vec<_> = kept.into_iter().map(|row| row.id).collect();
    assert!(kept.len() == 2 && kept.contains(&draft));
    armed.sort();
    assert_eq!(armed, {
        let mut kept = kept;
        kept.sort();
        kept
    });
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

/// A scheduled draft that came due and went back to the drafts.
fn returned(hub: &Hub, text: &str) -> String {
    hub.set_paused(S, true);
    let draft = schedule(hub, text);
    hub.fire_scheduled_draft(S, &draft);
    let queue = hub.queue_and_drafts(S, |_| true).unwrap().0;
    let row = queue.iter().find(|row| row.text == text).unwrap();
    hub.queued_to_draft(S, &row.id, PERSON);
    hub.set_paused(S, false);
    let drafts = hub.queue_and_drafts(S, |_| true).unwrap().1;
    drafts.into_iter().find(|row| row.text == text).unwrap().id
}

fn drafts(hub: &Hub) -> Vec<String> {
    let drafts = hub.queue_and_drafts(S, |_| true).unwrap().1;
    drafts.into_iter().map(|row| row.text).collect()
}

/// The ways a program can send the draft: under its ID, as a new message, in
/// front, and with all others.
fn program_sends(hub: &Hub, draft: &str, way: usize) {
    let program = &RequestCaller::Automation;
    match way {
        0 => hub.activate_draft(S, draft, None, program),
        1 => hub.activate_draft(S, draft, Some(format!("new {draft}")), program),
        2 => hub.activate_draft_with_front(S, draft, None, true, program),
        _ => hub.activate_all_drafts(S, program),
    }
}

#[test]
fn a_program_starts_a_failed_session_once_with_a_returned_timer() {
    for way in 0..4 {
        let (hub, mut rx) = session("claude-code");
        // One that comes due after the failure waits in the drafts already.
        let (first, second) = (returned(&hub, "first"), returned(&hub, "second"));
        program_sends(&hub, &first, way);
        assert_eq!(sent(&mut rx), ["first"], "way {way}");
        crash(&hub);
        for way in 0..4 {
            program_sends(&hub, &second, way);
            crash_report_again(&hub);
        }
        assert!(sent(&mut rx).is_empty(), "way {way}");
        assert_eq!(
            (drafts(&hub), queued(&hub)),
            (vec!["second".into()], vec![])
        );
        // It counts for whatever comes due as well.
        assert!(!wake(&hub, 9));
        // The owner sends it, and that ends the hold.
        hub.activate_draft(S, &second, None, PERSON);
        assert_eq!(sent(&mut rx), ["second"], "way {way}");
        assert!(hub.automatic_restart(S).is_none());
        assert_eq!(drafts(&hub), ["wake 9"]);
    }
}

/// In the queue a new message ID would hide what the prompt is.
#[test]
fn after_a_failure_the_draft_of_a_program_leaves_now_or_stays() {
    let (hub, mut rx) = session("claude-code");
    let draft = returned(&hub, "later");
    hub.set_paused(S, true);
    for way in 0..4 {
        program_sends(&hub, &draft, way);
    }
    hub.set_paused(S, false);
    crash_report_again(&hub);
    assert!(sent(&mut rx).is_empty());
    assert_eq!((drafts(&hub).len(), queued(&hub).len()), (1, 0));
    assert!(hub.automatic_restart(S).is_none(), "nothing has started");
}

/// Its delivery is uncertain, so after a failure it is for a person.
#[test]
fn a_program_does_not_start_a_failed_session_with_a_parked_timer() {
    let (hub, mut rx) = session("claude-code");
    let timer = returned(&hub, "later");
    let parked = "recovery-q9".to_owned();
    {
        let mut sessions = hub.inner.sessions.lock();
        let drafts = &mut sessions.get_mut(S).unwrap().drafts;
        let row = drafts.iter_mut().find(|row| row.id == timer);
        row.unwrap().id.clone_from(&parked);
    }
    let send = |id: &str, caller| hub.activate_draft(S, &parked, Some(id.into()), caller);
    send("p", &RequestCaller::Automation);
    assert!(sent(&mut rx).is_empty());
    assert_eq!(drafts(&hub), ["later"]);
    send("o", PERSON);
    assert!(drafts(&hub).is_empty());
}

/// What the owner wrote and a program sends is a message like any other, and
/// other Providers and working sessions are as before.
#[test]
fn only_a_returned_timer_of_a_failed_claude_session_is_limited() {
    let (hub, mut rx) = spent();
    hub.add_draft(S, "note".into(), vec![], Some("n".into()), PERSON);
    let note = hub.queue_and_drafts(S, |_| true).unwrap().1[0].id.clone();
    program_sends(&hub, &note, 0);
    assert_eq!(sent(&mut rx), ["note"]);
    for (provider, fails) in [("codex", true), ("claude-code", false)] {
        let (hub, mut rx) = session(provider);
        for text in ["one", "two"] {
            if !fails {
                hub.set_status(S, Status::Starting, None);
                finish_turn(&hub);
            }
            let draft = returned(&hub, text);
            program_sends(&hub, &draft, 0);
            assert_eq!(sent(&mut rx), [text], "{provider}");
            crash(&hub);
        }
    }
}

/// Three automatic prompts that wait in the queue of a paused, failed session.
fn waiting_in_queue() -> (Hub, Sent) {
    let (hub, rx) = session("claude-code");
    hub.set_paused(S, true);
    let draft = schedule(&hub, "timer");
    hub.fire_scheduled_draft(S, &draft);
    notice(&hub, "notice");
    assert!(wake(&hub, 1));
    assert_eq!(queued(&hub), ["timer", "notice", "wake 1"]);
    (hub, rx)
}

fn row(hub: &Hub, text: &str) -> String {
    let queue = hub.queue_and_drafts(S, |_| true).unwrap().0;
    queue.into_iter().find(|row| row.text == text).unwrap().id
}

/// The ways `caller` can send a queued prompt now. The last two take the head.
fn sends_now(hub: &Hub, row: &str, way: usize, caller: &RequestCaller) {
    match way {
        0 => hub.request_send_queued(S, row, caller),
        1 => {
            hub.request_send_queued_as(S, row, caller, Some("ask"));
        }
        2 => hub.drain_now(S, caller),
        _ => hub.retry_turn(S, caller, None),
    }
}

#[test]
fn a_program_starts_a_failed_session_once_with_a_queued_prompt() {
    let program = &RequestCaller::Automation;
    for way in 0..4 {
        for (first, second) in [("timer", "notice"), ("timer", "wake 1")] {
            let (hub, mut rx) = waiting_in_queue();
            sends_now(&hub, &row(&hub, first), way, program);
            assert_eq!(sent(&mut rx), [first], "way {way}");
            crash(&hub);
            let rows = queued(&hub);
            for way in 0..4 {
                sends_now(&hub, &row(&hub, second), way, program);
                crash_report_again(&hub);
            }
            assert!(sent(&mut rx).is_empty(), "way {way}");
            assert_eq!(queued(&hub), rows, "they stay as they were");
            hub.request_send_queued(S, &row(&hub, second), PERSON);
            assert_eq!(sent(&mut rx), [second], "way {way}");
            assert!(hub.automatic_restart(S).is_none());
        }
    }
}

#[test]
fn a_program_hears_why_its_send_now_is_refused() {
    let (hub, mut rx) = spent();
    notice(&hub, "one");
    let mut heard = hub.subscribe();
    let program = &RequestCaller::Automation;
    assert!(!hub.request_send_queued_as(S, &row(&hub, "one"), program, Some("ask")));
    assert!(sent(&mut rx).is_empty());
    let mut refused = 0;
    while let Ok(out) = heard.try_recv() {
        if let Outbound::CommandResult {
            cmid,
            outcome: CommandOutcome::Rejected,
            message,
            ..
        } = out.outbound()
        {
            assert_eq!((cmid.as_str(), message.as_str()), ("ask", PROMPT_KEPT));
            refused += 1;
        }
    }
    assert_eq!(refused, 1);
}

/// A wait for the Machine or the account does not hide who asked.
#[test]
fn a_send_now_of_a_program_that_waits_starts_no_failed_session() {
    let program = &RequestCaller::Automation;
    let hold = |hub: &Hub, caller| {
        let row = row(hub, "one");
        hub.hold_queued(S, &row, caller, Some("ask"), "wait")
    };
    // After the failure it cannot leave at once, whether a start is left or not.
    for (hub, mut rx) in [session("claude-code"), spent()] {
        hub.set_paused(S, true);
        notice(&hub, "one");
        assert_eq!(hold(&hub, program), HoldOutcome::Missing);
        assert!(!hub.explicit_wait(S));
        assert_eq!(hold(&hub, PERSON), HoldOutcome::Held);
        hub.retry_explicit_wait(S);
        assert_eq!(sent(&mut rx), ["one"], "the owner is never refused");
    }
    // Asked before the failure, it takes the one start or none.
    for spent in [false, true] {
        let (hub, mut rx) = session("claude-code");
        if spent {
            assert!(wake(&hub, 1));
            sent(&mut rx);
        }
        hub.set_status(S, Status::Starting, None);
        hub.set_status(S, Status::Busy, None);
        notice(&hub, "one");
        assert_eq!(hold(&hub, program), HoldOutcome::Held);
        hub.set_status(S, Status::Crashed, None);
        hub.retry_explicit_wait(S);
        assert_eq!(sent(&mut rx).len(), usize::from(!spent));
        crash(&hub);
        notice(&hub, "two");
        hub.retry_explicit_wait(S);
        assert!(sent(&mut rx).is_empty());
    }
}

/// A message is not limited, nor are other Providers and working sessions.
#[test]
fn only_a_queued_automatic_prompt_of_a_failed_claude_session_is_limited() {
    let program = &RequestCaller::Automation;
    let (hub, mut rx) = spent();
    hub.set_paused(S, true);
    send(&hub, "note");
    hub.request_send_queued(S, &row(&hub, "note"), program);
    assert_eq!(sent(&mut rx), ["note"]);
    for (provider, fails) in [("codex", true), ("claude-code", false)] {
        let (hub, mut rx) = session(provider);
        hub.set_paused(S, true);
        for text in ["one", "two"] {
            if !fails {
                hub.set_status(S, Status::Starting, None);
                finish_turn(&hub);
            }
            notice(&hub, text);
            hub.request_send_queued(S, &row(&hub, text), program);
            assert_eq!(sent(&mut rx), [text], "{provider}");
            crash(&hub);
        }
    }
}

/// The worker takes the prompt, shows it, and fails. Returns its text.
fn fails_with(hub: &Hub, rx: &mut Sent) -> Option<String> {
    let req = rx.try_recv().ok()?;
    let (text, cmid) = (req.text.clone(), req.cmid.clone());
    // The dispatcher is done with it before the turn ends.
    drop(req);
    hub.set_status(S, Status::Starting, None);
    hub.set_status(S, Status::Busy, None);
    let update = serde_json::json!({
        "sessionUpdate": "user_message_chunk",
        "content": {"type": "text", "text": text},
    });
    hub.push_tagged(S, Event::Update { update }, cmid);
    hub.set_status(S, Status::Crashed, Some("exit 1".into()));
    Some(text)
}

/// Who retried it before does not hide what the prompt is.
#[test]
fn a_program_retries_an_automatic_prompt_of_a_failed_session_once() {
    let program = &RequestCaller::Automation;
    let starts: [fn(&Hub); 3] = [
        |hub| assert!(wake(hub, 1)),
        |hub| hub.fire_scheduled_draft(S, &schedule(hub, "later")),
        |hub| notice(hub, "call"),
    ];
    for start in starts {
        let (hub, mut rx) = session("claude-code");
        hub.set_status(S, Status::Starting, None);
        hub.set_status(S, Status::Running, None);
        start(&hub);
        let text = fails_with(&hub, &mut rx);
        assert!(text.is_some() && hub.automatic_restart(S).is_none());
        for _ in 0..2 {
            assert!(hub.retry_decides_first(S, program, None));
            hub.retry_turn(S, program, None);
            assert_eq!(fails_with(&hub, &mut rx), text, "the one start");
            assert!(!wake(&hub, 9), "it counts for all others");
            for _ in 0..3 {
                hub.retry_turn(S, program, None);
                crash_report_again(&hub);
            }
            assert!(rx.try_recv().is_err());
            assert!(queued(&hub).is_empty(), "what is refused is not queued");
            assert!(!hub.retry_decides_first(S, PERSON, None));
            hub.retry_turn(S, PERSON, None);
            hub.lift_automatic_hold(S);
            assert_eq!(fails_with(&hub, &mut rx), text, "the owner's retry");
            assert!(hub.automatic_restart(S).is_none(), "is not counted");
        }
    }
}

#[test]
fn a_retry_of_a_message_or_by_another_provider_is_not_limited() {
    for (provider, automatic) in [("claude-code", false), ("codex", true)] {
        let (hub, mut rx) = session(provider);
        if automatic {
            assert!(wake(&hub, 1));
        } else {
            send(&hub, "hello");
        }
        let text = fails_with(&hub, &mut rx);
        for _ in 0..3 {
            assert!(!hub.retry_decides_first(S, &RequestCaller::Automation, None));
            hub.retry_turn(S, &RequestCaller::Automation, None);
            assert_eq!(fails_with(&hub, &mut rx), text, "{provider}");
        }
    }
}

/// The failure can be known before the dispatcher is done with the prompt.
/// Then there is nothing to retry yet, and no worker is prepared for that.
#[test]
fn a_retry_by_a_program_that_has_nothing_to_send_prepares_no_worker() {
    let program = &RequestCaller::Automation;
    let (hub, mut rx) = session("claude-code");
    // The agent has not shown any prompt, and none waits.
    assert!(hub.retry_decides_first(S, program, None));
    send(&hub, "hello");
    let on_its_way = rx.try_recv().unwrap();
    let update = serde_json::json!({
        "sessionUpdate": "user_message_chunk",
        "content": {"type": "text", "text": "hello"},
    });
    hub.push_tagged(S, Event::Update { update }, on_its_way.cmid.clone());
    hub.set_status(S, Status::Crashed, Some("exit 1".into()));
    assert!(hub.retry_decides_first(S, program, None));
    assert!(!hub.retry_decides_first(S, PERSON, None));
    hub.retry_turn(S, program, None);
    assert!(rx.try_recv().is_err());
}

/// While the first prompt that somebody asked for passes a wakeup, a newer one
/// is put in front. It stays there, whichever of the two comes first.
#[test]
fn a_prompt_that_passes_a_wakeup_does_not_pass_a_newer_first_one() {
    for round in 0..500 {
        let (hub, _rx) = session("claude-code");
        hub.set_status(S, Status::Starting, None);
        hub.set_status(S, Status::Busy, None);
        assert!(wake(&hub, 1));
        send(&hub, "older");
        assert_eq!(queued(&hub), ["wake 1", "older"]);
        let both = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                both.wait();
                hub.pass_unasked(S);
            });
            both.wait();
            let id = Some("newer".to_owned());
            hub.force_submit_admission(S, "newer".into(), vec![], id, false, PERSON);
        });
        assert_eq!(queued(&hub)[0], "newer", "{round}: {:?}", queued(&hub));
    }
}
