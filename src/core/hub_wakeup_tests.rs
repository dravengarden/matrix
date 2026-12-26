//! How overdue timers leave after a restart, and what a restart remembers.
use super::*;
use crate::prompt_origin::{DeliveryOrigin, PromptDispatchRecord};
use crate::scheduler::run_scheduler_with_gap;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// One that Matrix wakes. Claude wakes itself.
const PROVIDER: &str = "grok";
const GAP_MS: i64 = 400;
/// Long enough to tell "at once" from "a gap later" on a busy host.
const LONG_GAP: Duration = Duration::from_millis(1_500);
const SLACK: Duration = Duration::from_millis(100);

fn hub() -> (Hub, mpsc::Receiver<DispatchReq>) {
    let hub = Hub::new();
    let (tx, rx) = mpsc::channel(64);
    hub.set_dispatch_tx(tx);
    (hub, rx)
}

fn start(hub: &Hub, gap_ms: i64) {
    let (tx, rx) = mpsc::channel(64);
    hub.set_scheduler_tx(tx);
    tokio::spawn(run_scheduler_with_gap(hub.clone(), rx, gap_ms));
}

fn session(hub: &Hub, id: &str, provider: &str) {
    hub.create_local_session(
        id.into(),
        provider.into(),
        "/tmp".into(),
        id.into(),
        SessionOrigin::Web,
        false,
    );
    hub.set_status(id, Status::Running, None);
}

async fn next(rx: &mut mpsc::Receiver<DispatchReq>) -> String {
    tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("a timer fires")
        .unwrap()
        .session_id
}

fn record(session: &str, seq: i64, cmid: String, origin: &DeliveryOrigin) -> PromptDispatchRecord {
    PromptDispatchRecord {
        session_id: session.into(),
        cmid,
        origin: origin.clone(),
        trigger: origin.clone(),
        dispatched_at_ms: seq,
        undelivered_retired: false,
        dispatch_seq: seq,
    }
}

/// `count` wakeups after the owner's turn at `owner_seq`.
fn wakeups(session: &str, owner_seq: i64, count: i64) -> Vec<PromptDispatchRecord> {
    let schedule = DeliveryOrigin::cowboy("schedule");
    let mut rows = vec![record(
        session,
        owner_seq,
        "owner".into(),
        &DeliveryOrigin::Owner,
    )];
    rows.extend((1..=count).map(|n| {
        let seq = owner_seq + n;
        let cmid = format!("{}{session}-{seq}", crate::agent_model::WAKEUP_PREFIX);
        record(session, seq, cmid, &schedule)
    }));
    rows
}

#[tokio::test]
async fn overdue_timers_leave_one_at_a_time_per_account() {
    let (hub, mut rx) = hub();
    for id in ["grok-1", "grok-2", "grok-3"] {
        session(&hub, id, PROVIDER);
    }
    session(&hub, "codex-1", "codex");
    hub.add_draft(
        "grok-3",
        "draft".into(),
        vec![],
        Some("draft".into()),
        &crate::prompt_origin::RequestCaller::Person,
    );
    {
        let mut sessions = hub.inner.sessions.lock();
        let draft = &mut sessions.get_mut("grok-3").unwrap().drafts[0];
        draft.schedule = Some(DraftSchedule {
            fire_at_ms: 3,
            delivery: Delivery::Back,
            scheduled_by: None,
        });
    }
    start(&hub, GAP_MS);
    // As startup re-arms them, newest first.
    hub.rearm_wakeup("grok-2", 2, "wake".into());
    hub.rearm_wakeup("grok-1", 1, "wake".into());
    hub.rearm_wakeup("codex-1", 9, "wake".into());
    hub.rearm_scheduled_drafts();

    let started = Instant::now();
    let mut grok = Vec::new();
    let mut codex_after = None;
    for _ in 0..4 {
        let id = next(&mut rx).await;
        let after = started.elapsed();
        if id == "codex-1" {
            codex_after = Some(after);
        } else {
            grok.push((id, after));
        }
    }
    let gap = Duration::from_millis(u64::try_from(GAP_MS).unwrap());
    let slack = Duration::from_millis(100);
    assert!(
        grok.windows(2)
            .all(|pair| pair[1].1 + slack >= pair[0].1 + gap),
        "{grok:?}"
    );
    assert!(grok[2].1 + slack >= gap * 2, "{grok:?}");
    assert!(
        codex_after.unwrap() < grok[1].1,
        "another account does not wait"
    );
    let mut ids: Vec<_> = grok.into_iter().map(|(id, _)| id).collect();
    ids.sort();
    assert_eq!(ids, ["grok-1", "grok-2", "grok-3"], "none is lost");
}

#[tokio::test]
async fn timers_due_while_running_do_not_wait_for_each_other() {
    let (hub, mut rx) = hub();
    start(&hub, 60_000);
    let at = chrono::Utc::now().timestamp_millis() + 300;
    for id in ["grok-1", "grok-2", "grok-3"] {
        session(&hub, id, PROVIDER);
        hub.rearm_wakeup(id, at, "wake".into());
    }
    for _ in 0..3 {
        next(&mut rx).await;
    }
}

/// Prompts queued for sessions that still wait for their Machine would all
/// leave together when it reconnects.
#[tokio::test]
async fn an_overdue_wakeup_waits_for_its_machine() {
    let (hub, mut rx) = hub();
    hub.restore_reconciling_runtime(vec![runtime_reconciliation_tests::restored_busy("away")]);
    start(&hub, GAP_MS);
    hub.rearm_wakeup("away", 1, "wake".into());
    tokio::time::sleep(Duration::from_millis(300)).await;
    let queued = || hub.queue_and_drafts("away", |_| true).unwrap().0.len();
    assert_eq!(queued(), 0);
    assert!(rx.try_recv().is_err());
    hub.finalize_runtime_reconciliation();
    for _ in 0..100 {
        if queued() == 1 || rx.try_recv().is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the wakeup is lost");
}

#[tokio::test]
async fn a_restart_keeps_the_consecutive_wakeup_count() {
    let (hub, mut rx) = hub();
    for id in ["capped", "answered", "reset"] {
        session(&hub, id, PROVIDER);
    }
    hub.hydrate_prompt_dispatches(wakeups("capped", 1, 100));
    // The owner wrote after 60 of these 100.
    let mut rows = wakeups("answered", 1, 60);
    rows.extend(wakeups("answered", 62, 40).into_iter().map(|mut row| {
        row.cmid.push_str("-later");
        row
    }));
    hub.hydrate_prompt_dispatches(rows);
    assert_eq!(hub.unattended_wakeups("capped"), 100);
    assert_eq!(hub.unattended_wakeups("answered"), 40);
    assert_eq!(hub.unattended_wakeups("reset"), 0);

    hub.hydrate_prompt_dispatches(wakeups("reset", 1, 100));
    start(&hub, 0);
    hub.notify_human_turn("reset");
    for (at, id) in [(1, "capped"), (2, "answered"), (3, "reset")] {
        hub.rearm_wakeup(id, at, "wake".into());
    }
    let mut fired = [next(&mut rx).await, next(&mut rx).await];
    fired.sort();
    assert_eq!(fired, ["answered", "reset"]);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(rx.try_recv().is_err(), "the capped session stays silent");
}

/// Also a timer that fired on time takes the turn of its account.
#[tokio::test]
async fn an_overdue_timer_waits_for_one_that_fired_on_time() {
    let (hub, mut rx) = hub();
    for (id, provider) in [("a", PROVIDER), ("b", PROVIDER), ("c", "codex")] {
        session(&hub, id, provider);
    }
    start(&hub, 1_500);
    let soon = chrono::Utc::now().timestamp_millis() + 200;
    hub.rearm_wakeup("a", soon, "wake".into());
    assert_eq!(next(&mut rx).await, "a");
    let fired = Instant::now();
    hub.rearm_wakeup("b", 1, "wake".into());
    hub.rearm_wakeup("c", 1, "wake".into());
    assert_eq!(next(&mut rx).await, "c", "another account does not wait");
    assert!(fired.elapsed() < LONG_GAP / 2);
    assert_eq!(next(&mut rx).await, "b");
    assert!(fired.elapsed() + SLACK >= LONG_GAP);
}

/// The time of the last timer lives as long as the process. After a restart the
/// first overdue timer of an account leaves at once, and each other one a gap
/// after the one before it.
#[tokio::test]
async fn a_restart_begins_the_pace_of_an_account_anew() {
    let (earlier, mut rx) = hub();
    session(&earlier, "a", PROVIDER);
    start(&earlier, 1_500);
    earlier.rearm_wakeup("a", 1, "wake".into());
    assert_eq!(next(&mut rx).await, "a");

    let (hub, mut rx) = hub();
    let restarted = Instant::now();
    for id in ["b", "c", "d"] {
        session(&hub, id, PROVIDER);
    }
    start(&hub, 1_500);
    for id in ["b", "c", "d"] {
        hub.rearm_wakeup(id, 1, "wake".into());
    }
    let mut left = Vec::new();
    for _ in 0..3 {
        left.push((next(&mut rx).await, restarted.elapsed()));
    }
    assert!(left[0].1 < LONG_GAP / 2, "{left:?}");
    for pair in left.windows(2) {
        assert!(pair[1].1 + SLACK >= pair[0].1 + LONG_GAP, "{left:?}");
    }
    left.sort();
    let ids = left.iter().map(|(id, _)| id.as_str());
    assert!(ids.eq(["b", "c", "d"]), "none is lost");
}

/// The timers of the actors and of the Hub take turns.
#[tokio::test]
async fn an_overdue_timer_waits_for_one_that_an_actor_fired() {
    let (hub, mut rx) = hub();
    session(&hub, "hubs", PROVIDER);
    session(&hub, "actors", PROVIDER);
    start(&hub, GAP_MS);
    let now = || chrono::Utc::now().timestamp_millis();
    let fires = |overdue| hub.actor_timer("actors", now(), overdue, now());
    use crate::matrix_session_rules::schedule::Due;
    assert_eq!(fires(true), Due::Fire);
    assert!(matches!(fires(true), Due::Wait { .. }));
    assert_eq!(
        fires(false),
        Due::Fire,
        "one that is on time waits for nobody"
    );
    let begun = Instant::now();
    hub.schedule_draft(
        "hubs",
        None,
        Some("d".into()),
        "late".into(),
        vec![],
        now() - 1_000,
        Delivery::Back,
        &crate::prompt_origin::RequestCaller::Person,
    );
    assert_eq!(next(&mut rx).await, "hubs");
    let waited = begun.elapsed().as_millis();
    assert!(waited + 20 >= GAP_MS as u128, "after {waited} ms");
    assert!(matches!(fires(true), Due::Wait { .. }), "and the other way");
}

/// Its Machine is not back yet, so its prompts would all leave together. Each
/// question is a commit, so they become rare.
#[test]
fn a_late_timer_of_an_actor_waits_for_the_machine() {
    use crate::matrix_session_rules::schedule::Due;
    let hub = Hub::new();
    session(&hub, "a", "codex");
    (hub.inner.runtime_reconciliation.waiting.lock()).insert("a".to_owned(), None);
    let ask = |at_ms| hub.actor_timer("a", at_ms, true, 10_000_000);
    let wait = |until_ms| Due::Wait { until_ms };
    assert_eq!(ask(9_999_000), wait(10_001_000));
    assert_eq!(ask(9_900_000), wait(10_010_000));
    assert_eq!(ask(0), wait(10_060_000));
    hub.inner.runtime_reconciliation.waiting.lock().clear();
    assert_eq!(ask(0), Due::Fire);
    assert_eq!(ask(0), wait(10_015_000));
}

/// The Hub and an actor ask at the same moment, also while the session of the Hub's
/// timer goes to an actor. One of them fires, and the other waits.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_timer_of_the_hub_and_one_of_an_actor_never_fire_together() {
    use crate::matrix_session_rules::schedule::Due;
    for round in 0..60 {
        let (hub, mut rx) = hub();
        for id in ["hubs", "actors"] {
            session(&hub, id, PROVIDER);
        }
        start(&hub, 60_000);
        hub.rearm_wakeup("hubs", 1, "wake".into());
        let leaves = round % 2 == 1;
        let asking = tokio::task::spawn_blocking({
            let hub = hub.clone();
            move || {
                // At a different moment in each round.
                std::thread::sleep(Duration::from_micros(round * 20));
                if leaves {
                    hub.left_for_actor("hubs");
                }
                let id = if leaves { "hubs" } else { "actors" };
                let now = || chrono::Utc::now().timestamp_millis();
                let mut fired = [0, 0];
                let (began, mut settled) = (Instant::now(), None::<Instant>);
                // For a while after one of them, whether the other follows.
                while settled.is_none_or(|at| at.elapsed() < Duration::from_millis(20)) {
                    let asked = hub.actor_timer(id, now() - 1_000, true, now());
                    fired[0] += usize::from(asked == Due::Fire);
                    fired[1] += usize::from(rx.try_recv().is_ok());
                    if fired != [0, 0] {
                        settled.get_or_insert_with(Instant::now);
                    }
                    assert!(began.elapsed() < Duration::from_secs(10), "nobody fires");
                    std::thread::sleep(Duration::from_micros(100));
                }
                fired
            }
        });
        let [actor, of_hub] = asking.await.unwrap();
        assert_eq!(actor + of_hub, 1, "round {round}: {actor}, {of_hub}");
    }
}

/// Another controller owns these conversations too, and its agents wake
/// themselves all the same: nothing leaves, so the account waits for nothing.
#[tokio::test]
async fn a_retired_wakeup_of_an_owned_session_takes_no_turn() {
    let digest = format!("sha256:{}", "a".repeat(64));
    let child = serde_json::json!({
        "schema": 1, "phase": "managed_child", "session_id": "s",
        "parent_session_id": "root", "machine_id": "m1",
        "workspace_id": "repo", "cwd": "/tmp", "profile": "read_only_v1",
    });
    let run = serde_json::json!({
        "schema": 1, "phase": "automation_run", "automation_id": "auto-1",
        "run_id": "run-1", "revision_id": "rev-1", "session_id": "s",
        "execution_machine_id": "m1", "runtime_machine_id": "m1",
        "workspace_incarnation_id": "ws-1", "cwd": "/tmp",
        "profile": "read_only_v1", "provider_generation_digest": digest,
        "target_executor_digest": digest,
    });
    for json in [child, run] {
        for (provider, turn, notes) in [("claude-code", false, 1), (PROVIDER, true, 0)] {
            let (hub, mut rx) = hub();
            session(&hub, "s", provider);
            hub.set_status("s", Status::Exited, None);
            {
                let binding = crate::execution_environment::ExecutionBinding::from_record;
                let binding = binding(json.clone());
                let mut sessions = hub.inner.sessions.lock();
                sessions.get_mut("s").unwrap().meta.execution_binding = Some(binding);
            }
            assert!(hub.is_managed_child("s") || hub.is_automation_run("s"));
            start(&hub, 60_000);
            hub.schedule_wakeup_at("s", 1, "wake".into());
            for _ in 0..100 {
                if !hub.has_wakeup("s") {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            // The scheduler has counted it by then.
            tokio::time::sleep(SLACK).await;
            assert!(!hub.has_wakeup("s") && rx.try_recv().is_err());
            let account = hub.session_account("s").unwrap();
            assert_eq!(hub.timer_fired_at(&account).is_some(), turn, "{provider}");
            let (log, _) = hub.snapshot("s").unwrap();
            let told = log.iter().filter(|entry| {
                matches!(&entry.event, Event::Update { update }
                    if update["title"] == "Scheduled wakeup not sent")
            });
            assert_eq!(told.count(), notes, "{provider}");
        }
    }
}
