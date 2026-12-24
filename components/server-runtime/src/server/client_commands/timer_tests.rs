//! Scheduled drafts of actors' sessions, from the client to the queue.
use super::*;
use crate::actor_ledger::{LedgerReads as _, WriteClass};

const OTHERS: [&str; 2] = ["second-actor", "third-actor"];
const GAP_MS: i64 = crate::matrix_session_rules::schedule::OVERDUE_GAP_MS;

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn at(fire_at_ms: i64, cmid: &str) -> Value {
    json!({"type": "schedule_draft", "text": format!("text of {cmid}"), "content": [],
        "cmid": cmid, "fire_at_ms": fire_at_ms, "delivery": "back"})
}

/// Everything that is due, and all wakes come due at once if `hurry`.
async fn deliver(host: &Host, hurry: bool) {
    if hurry {
        let due = "UPDATE deliveries SET due_at_ms=0";
        let write = host.ledger().write(WriteClass::Control, |home| {
            home.db().execute(due, [])?;
            Ok(())
        });
        write.unwrap();
    }
    while host.deliver_due().await.unwrap() > 0 {}
}

/// Queued and scheduled prompts of the actors' sessions.
fn counts(host: &Host) -> [(usize, usize); 3] {
    [ACTOR, OTHERS[0], OTHERS[1]].map(|session| {
        let state = state_of(host, session);
        (state.queue.len(), state.drafts.len())
    })
}

async fn three(provider: &str) -> Desk {
    let desk = Desk::new(provider).await;
    for id in OTHERS {
        add(
            &desk.fixture,
            id,
            provider,
            "00000000-0000-4000-8000-000000000001",
        )
        .await;
        let begin = begin(desk.hub(), id, provider);
        tell_to(&desk.host, id, "begin", &begin).await;
    }
    desk
}

/// After an outage many timers are overdue at once. Those of one account
/// leave one at a time, whatever process finds them.
#[tokio::test]
async fn late_timers_of_one_account_take_turns() {
    for provider in ["codex", "claude-code"] {
        let mut desk = three(provider).await;
        let on_time = now() + 1_500;
        for id in [ACTOR, OTHERS[0], OTHERS[1]] {
            assert!(desk.ask(id, &at(on_time, id)).await);
        }
        let path = desk._ledger.path().to_owned();
        desk.host.shutdown().await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(1_600)).await;

        // The next process starts after their time.
        let copied = tempfile::tempdir().unwrap();
        copy(&path, copied.path());
        let hub = desk.hub().clone();
        let host = ledger(copied.path(), &hub).await;
        let account = hub.session_account(ACTOR).unwrap();
        let fired = || counts(&host).iter().filter(|count| count.1 == 0).count();
        deliver(&host, false).await;
        for turn in 1..=3 {
            assert_eq!(fired(), turn, "{provider}");
            deliver(&host, true).await;
            assert_eq!(fired(), turn, "too early is asked again: {provider}");
            hub.timer_fired(account.clone(), now() - GAP_MS);
            deliver(&host, true).await;
        }
        assert_eq!(counts(&host), [(1, 0); 3], "each of them once");
        host.shutdown().await.unwrap();
    }
}

/// What the timer of one session does under a pause and without it.
#[tokio::test]
async fn a_timer_that_is_on_time_waits_for_nobody_but_for_the_pause() {
    let mut desk = three("codex").await;
    let account = desk.hub().session_account(ACTOR).unwrap();
    let pause = json!({"type": "set_paused", "paused": true});
    assert!(desk.ask(ACTOR, &pause).await);
    let on_time = now() + 300;
    for id in [ACTOR, OTHERS[0]] {
        assert!(desk.ask(id, &at(on_time, id)).await);
    }
    // Taken back in time, and scheduled anew.
    assert!(desk.ask(OTHERS[1], &at(on_time, "x")).await);
    let id = desk.ids(OTHERS[1], "drafts").remove(0);
    let back = json!({"type": "unschedule_draft", "id": id});
    assert!(desk.ask(OTHERS[1], &back).await);
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    desk.hub().timer_fired(account, now());
    deliver(&desk.host, false).await;
    assert_eq!(counts(&desk.host), [(1, 0), (1, 0), (0, 1)]);
    assert_eq!(desk.scalar("SELECT count(*) FROM effects"), 0);
    desk.drain().await;
    assert_eq!(desk.scalar("SELECT count(*) FROM effects"), 0, "paused");
    let resume = json!({"type": "set_paused", "paused": false});
    assert!(desk.ask(ACTOR, &resume).await);
    desk.drain().await;
    assert_eq!(desk.scalar("SELECT count(*) FROM effects"), 1);
    // A wake that comes twice sends nothing again.
    deliver(&desk.host, true).await;
    desk.drain().await;
    assert_eq!(desk.scalar("SELECT count(*) FROM effects"), 1);
    desk.host.shutdown().await.unwrap();
}
