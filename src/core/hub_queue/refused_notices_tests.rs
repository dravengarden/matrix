//! The brake in virtual time, over the Hub's own queue and a dispatcher that refuses.

use tokio::sync::mpsc;

use super::*;
use crate::prompt_origin::RequestCaller;

const S: &str = "s";
const N: &str = "call-notice:n";
const HOUR: Duration = Duration::from_hours(1);

fn wired() -> (Hub, mpsc::Receiver<DispatchReq>) {
    let hub = Hub::new();
    let (tx, rx) = mpsc::channel(64);
    hub.set_dispatch_tx(tx);
    let (id, agent) = (S.to_owned(), "claude-code".to_owned());
    let (cwd, title) = ("/tmp".to_owned(), "t".to_owned());
    hub.create_local_session(id, agent, cwd, title, SessionOrigin::Web, false);
    hub.set_status(S, Status::Running, None);
    (hub, rx)
}

fn person(hub: &Hub, text: &str) {
    let (text, id) = (text.to_owned(), Some(text.to_owned()));
    hub.submit(S, text, vec![], id, &RequestCaller::Person);
}

/// As the runtime does it: the refusal first, then the way back into the queue.
fn refuse(hub: &Hub, req: DispatchReq) {
    let id = req.cmid.clone().unwrap();
    assert_eq!(id, N, "only the notice is refused");
    hub.note_notice_refused(S, &id);
    let (text, content) = (req.text.clone(), req.content.clone());
    let (origin, by) = (req.origin.clone(), req.initiator.clone());
    hub.requeue_dispatch(S, text, content, Some(id), origin, by, false);
}

/// The notice was offered and refused for the first time.
fn refused() -> (Hub, mpsc::Receiver<DispatchReq>) {
    let (hub, mut rx) = wired();
    hub.submit_automatic(S, "done".into(), N.into(), "managed_call");
    refuse(&hub, rx.try_recv().expect("the notice leaves"));
    assert!(rx.try_recv().is_err(), "it goes again at once");
    (hub, rx)
}

/// The next prompt, if one leaves within `wait`.
async fn within(rx: &mut mpsc::Receiver<DispatchReq>, wait: Duration) -> Option<DispatchReq> {
    tokio::time::timeout(wait, rx.recv()).await.ok().flatten()
}

fn finish(hub: &Hub, req: DispatchReq) {
    drop(req);
    hub.set_status(S, Status::Busy, None);
    hub.set_status(S, Status::Running, None);
}

/// How often the notice is offered in this time to a worker that refuses for ever.
/// Each offer takes `slow`.
async fn offers(
    hub: &Hub,
    rx: &mut mpsc::Receiver<DispatchReq>,
    time: Duration,
    slow: Duration,
    after: impl Fn(&Hub),
) -> usize {
    let end = Instant::now() + time;
    let mut offers = 0;
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        let Some(req) = within(rx, left).await else {
            break;
        };
        offers += 1;
        assert!(offers < 500, "it never stops");
        tokio::time::sleep(slow).await;
        refuse(hub, req);
        after(hub);
    }
    offers
}

/// The refused offer started a worker, and that worker ended.
fn worker_comes_and_goes(hub: &Hub) {
    for status in [Status::Exited, Status::Starting, Status::Running] {
        hub.set_status(S, status, None);
    }
}

#[test]
fn the_waits_grow_to_a_minute_and_end() {
    let waits: Vec<_> = (1..=TRIES + 1).map(wait_after).collect();
    let seconds = [2, 4, 8, 16, 32, 60, 60, 60, 60].map(|s| Some(Duration::from_secs(s)));
    assert_eq!(waits[..9], seconds);
    assert_eq!(waits[9..], [None, None]);
}

#[tokio::test(start_paused = true)]
async fn slow_refusals_count_as_well() {
    let (hub, mut rx) = refused();
    let slow = Duration::from_secs(150);
    let more = offers(&hub, &mut rx, HOUR * 24, slow, |_| ()).await;
    assert_eq!(more + 1, 10);
}

#[tokio::test(start_paused = true)]
async fn a_worker_that_refuses_for_ever_gets_ten_offers_a_day() {
    let (hub, mut rx) = refused();
    let day = HOUR * 24;
    let more = offers(&hub, &mut rx, day, Duration::ZERO, worker_comes_and_goes).await;
    assert_eq!(more + 1, 10, "its own offers started it again");
}

/// Something else changes the session every ten minutes, all day.
#[tokio::test(start_paused = true)]
async fn a_restless_session_gets_one_more_offer_an_hour() {
    let (hub, mut rx) = refused();
    let mut all = 1;
    for _ in 0..24 * 6 {
        let time = Duration::from_mins(10);
        all += offers(&hub, &mut rx, time, Duration::ZERO, worker_comes_and_goes).await;
        worker_comes_and_goes(&hub);
    }
    assert!((11..=10 + 24).contains(&all), "{all} offers");
}

#[tokio::test(start_paused = true)]
async fn a_session_that_sleeps_is_woken_once_after_the_wait() {
    let (hub, mut rx) = refused();
    let more = offers(&hub, &mut rx, HOUR, Duration::ZERO, |_| ()).await;
    assert_eq!(more + 1, 10);
    hub.set_status(S, Status::Exited, None);
    assert!(within(&mut rx, HOUR / 2).await.is_none(), "given up");
    // As a new connection of its Machine does it.
    hub.machine_returned_for_notices(S);
    assert!(!hub.wake_queued_call_notice(S, N), "before its wait");
    let begun = Instant::now();
    let woken = within(&mut rx, HOUR).await.expect("the notice is stranded");
    assert_eq!(woken.cmid.as_deref(), Some(N));
    assert_eq!(begun.elapsed().as_secs(), 2);
    assert!(within(&mut rx, HOUR).await.is_none(), "once");
}

#[tokio::test(start_paused = true)]
async fn a_paused_session_is_not_woken() {
    let (hub, mut rx) = refused();
    hub.set_status(S, Status::Exited, None);
    hub.set_paused(S, true);
    assert!(within(&mut rx, HOUR).await.is_none());
}

/// Its prompts may already have been sent, so the brake never sends one past that.
#[tokio::test(start_paused = true)]
async fn a_refused_notice_does_not_pass_the_pause_of_a_settled_session() {
    let (hub, mut rx) = refused();
    hub.set_paused(S, true);
    let settled = |s: &mut Session| s.pause_needs_person = true;
    settled(hub.inner.sessions.lock().get_mut(S).unwrap());
    let session_id = "peer".to_owned();
    let agent = RequestCaller::Agent { session_id };
    for status in [Status::Running, Status::Exited] {
        hub.set_status(S, status, None);
        assert!(within(&mut rx, HOUR).await.is_none(), "after its wait");
        hub.machine_returned_for_notices(S);
        assert!(within(&mut rx, HOUR).await.is_none(), "its Machine is back");
        hub.drain_now(S, &agent);
        assert!(within(&mut rx, HOUR).await.is_none(), "an agent asks");
        hub.notify_human_turn(S);
        assert!(
            within(&mut rx, HOUR).await.is_none(),
            "a person did it elsewhere"
        );
    }
    let queue = hub.queue_and_drafts(S, |_| true).unwrap().0;
    assert_eq!(queue.len(), 1, "it is kept");
    hub.set_status(S, Status::Running, None);
    hub.resume_for_person(S);
    let last = within(&mut rx, HOUR).await.expect("the notice leaves");
    assert_eq!(last.cmid.as_deref(), Some(N));
    assert!(within(&mut rx, HOUR).await.is_none(), "once");
}

#[tokio::test(start_paused = true)]
async fn all_queued_prompts_of_a_person_go_before_a_refused_notice() {
    let (hub, mut rx) = wired();
    hub.submit_automatic(S, "done".into(), N.into(), "managed_call");
    let notice = rx.try_recv().unwrap();
    for text in ["a", "b", "c"] {
        person(&hub, text);
    }
    refuse(&hub, notice);
    for text in ["a", "b", "c"] {
        let req = within(&mut rx, HOUR).await.expect("a prompt leaves");
        assert_eq!(req.text, text);
        // Long after the wait of the notice.
        tokio::time::sleep(HOUR).await;
        assert!(rx.try_recv().is_err());
        finish(&hub, req);
    }
    let last = within(&mut rx, HOUR).await.expect("the notice leaves");
    assert_eq!(last.cmid.as_deref(), Some(N));
}

#[tokio::test(start_paused = true)]
async fn a_row_that_may_not_leave_after_all_keeps_its_place() {
    let (hub, mut rx) = wired();
    hub.submit_automatic(S, "done".into(), N.into(), "managed_call");
    let notice = rx.try_recv().unwrap();
    hub.set_paused(S, true);
    hub.submit_automatic(S, "later".into(), "later".into(), "managed_call");
    refuse(&hub, notice);
    hub.try_drain(S);
    let queue = hub.queue_and_drafts(S, |_| true).unwrap().0;
    let ids: Vec<_> = queue.iter().map(|row| row.cmid.as_deref()).collect();
    assert_eq!(ids, [Some(N), Some("later")]);
}

#[tokio::test(start_paused = true)]
async fn a_request_that_a_gate_refuses_does_not_end_the_wait() {
    let (hub, mut rx) = refused();
    hub.set_status(S, Status::Busy, None);
    hub.drain_now(S, &RequestCaller::Person);
    assert!(rx.try_recv().is_err(), "a turn runs");
    hub.set_status(S, Status::Running, None);
    assert!(rx.try_recv().is_err(), "the wait is over");
    // The same request, when it can leave.
    hub.drain_now(S, &RequestCaller::Person);
    assert_eq!(rx.try_recv().unwrap().cmid.as_deref(), Some(N));
}

#[tokio::test(start_paused = true)]
async fn only_the_counts_of_notices_that_are_gone_are_forgotten() {
    let (hub, mut rx) = refused();
    let known = |hub: &Hub| hub.inner.notice_claims.lock().refused.len();
    assert!(hub.withdraw_queued_by_cmid(S, N));
    tokio::time::sleep(HOUR).await;
    assert_eq!(known(&hub), 1);
    hub.submit_automatic(S, "done".into(), "call-notice:m".into(), "managed_call");
    drop(rx.try_recv().unwrap());
    // Its own slot is still in flight, so the first one stays until that is over.
    finish_flight(&hub);
    hub.forget_refusals_of_gone_notices();
    assert_eq!(known(&hub), 0);
}

fn finish_flight(hub: &Hub) {
    hub.set_status(S, Status::Busy, None);
    hub.set_status(S, Status::Running, None);
}
