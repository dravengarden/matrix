//! The wakeup that the agent asked for, while its session changes hands.
use std::time::Duration;

use super::*;
use crate::{core::SessionMark, scheduler::ScheduleCmd};

const TEXT: &str = "look again";

type Timers = mpsc::Receiver<ScheduleCmd>;

/// A session with this wakeup, as after a start, and the Hub's timers.
async fn desk(at_ms: Option<i64>) -> (Desk, Timers) {
    let desk = Desk::new(full()).await;
    let (tx, mut timers) = mpsc::channel(64);
    desk.hub.set_scheduler_tx(tx);
    if let Some(at_ms) = at_ms {
        desk.sql(&format!(
            "INSERT INTO scheduled_wakeups VALUES('{S}',{at_ms},'{TEXT}')"
        ))
        .await;
        desk.hub.rearm_wakeup(S, at_ms, TEXT.into());
        assert_eq!(armed(&mut timers), [(at_ms, TEXT.to_owned())]);
    }
    (desk, timers)
}

/// The wakeups that the Hub armed since the last look.
fn armed(timers: &mut Timers) -> Vec<(i64, String)> {
    let heard = std::iter::from_fn(|| timers.try_recv().ok());
    heard
        .filter_map(|heard| match heard {
            ScheduleCmd::Arm {
                fire_at_ms, prompt, ..
            } => Some((fire_at_ms, prompt)),
            _ => None,
        })
        .collect()
}

impl Desk {
    /// The wakes that the ledger has for the wakeup of this session.
    fn wakes(&self) -> Vec<(i64, bool)> {
        let wakes = self.host.ledger().read(|db| {
            let mut query = db.prepare("SELECT at_ms, payload FROM wakes ORDER BY at_ms")?;
            let wakes = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(wakes.collect::<Result<Vec<(i64, Vec<u8>)>, _>>()?)
        });
        let wakes = wakes.unwrap().into_iter().filter_map(|(at_ms, due)| {
            let due: Value = serde_json::from_slice(&due).unwrap();
            let late = due["late"].as_bool().unwrap();
            due.get("wakeup").map(|_| (at_ms, late))
        });
        wakes.collect()
    }

    async fn until(&self, what: impl Fn(&Self) -> bool) {
        let done = async {
            while !what(self) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let done = tokio::time::timeout(Duration::from_secs(20), done).await;
        assert!(done.is_ok(), "it never came");
    }

    fn hear_reports(&self) {
        let reports = Reports::new(Arc::clone(&self.host), SCOPE.to_owned(), self.hub.clone());
        tokio::spawn(reports.run(self.stop.subscribe()));
    }
}

#[tokio::test]
async fn a_wakeup_goes_both_ways_and_is_armed_once() {
    for at_ms in [5, DUE] {
        let (mut desk, mut timers) = desk(Some(at_ms)).await;
        let before = desk.main().await;
        assert_eq!(before.wakeup, Some((at_ms, TEXT.to_owned())));
        for round in 1..=2 {
            desk.moves().to_actor(S).await.unwrap();
            assert_eq!(desk.state().wakeup.unwrap().at_ms, at_ms);
            // An overdue one waits its turn among those of its account.
            assert_eq!(desk.wakes().len(), round);
            assert!(desk.wakes().iter().all(|due| *due == (at_ms, at_ms == 5)));
            assert!(desk.hub.has_wakeup(S));
            // Nothing in the Hub fires it now, whatever is still armed there.
            for generation in 0..4 {
                assert!(!desk.hub.fire_wakeup(S, generation, TEXT.into()));
            }
            desk.hub.rearm_wakeup(S, at_ms, TEXT.into());
            assert_eq!(armed(&mut timers), []);

            desk.moves().to_hub(S).await.unwrap();
            assert_eq!(desk.main().await, before);
            assert!(desk.hub.has_wakeup(S));
            assert_eq!(armed(&mut timers), [(at_ms, TEXT.to_owned())]);
        }
        desk.nothing_left();
        desk.end().await;
    }
}

#[tokio::test]
async fn a_wakeup_asked_for_in_the_actor_replaces_the_older_one_also_in_the_hub() {
    let (mut desk, mut timers) = desk(Some(DUE)).await;
    desk.hear_reports();
    desk.moves().to_actor(S).await.unwrap();
    desk.hub.schedule_wakeup_at(S, DUE + 1, "another".into());
    let newer = |desk: &Desk| desk.state().wakeup.unwrap().at_ms == DUE + 1;
    desk.until(newer).await;
    // The main Store has the old one until the session comes back.
    assert_eq!(desk.main().await.wakeup.unwrap().0, DUE);
    desk.moves().to_hub(S).await.unwrap();
    let another = (DUE + 1, "another".to_owned());
    assert_eq!(desk.main().await.wakeup, Some(another.clone()));
    assert_eq!(armed(&mut timers), [another]);
    desk.nothing_left();
    desk.end().await;
}

#[tokio::test]
async fn a_wakeup_that_fired_in_the_actor_comes_back_as_its_prompt_only() {
    let (mut desk, mut timers) = desk(Some(5)).await;
    desk.moves().to_actor(S).await.unwrap();
    let held = desk.state().wakeup.unwrap();
    let cmid = format!("__wake__{S}-5");
    let due = Rule::WakeupDue {
        id: held.id,
        at_ms: 5,
        cmid: cmid.clone(),
    };
    // It comes twice, and the session is paused.
    for _ in 0..2 {
        desk.give(due.clone(), None).await.unwrap();
        let state = desk.state();
        assert_eq!((state.wakeup, state.unattended), (None, 1));
        assert_eq!(state.queue.len(), 4);
    }
    // Clients get its text.
    let shown = json!(desk.hub.queue_resync(S).unwrap());
    assert_eq!(shown["value"]["queue"][3]["text"], TEXT);
    assert!(desk.repeats(&cmid).await);

    desk.moves().to_hub(S).await.unwrap();
    let stored = desk.main().await;
    assert_eq!(stored.wakeup, None);
    let row = stored.queue().unwrap().pop().unwrap();
    assert_eq!((row.cmid, row.text), (Some(cmid), TEXT.to_owned()));
    assert!(!desk.hub.has_wakeup(S));
    assert_eq!(armed(&mut timers), []);
    desk.nothing_left();
    desk.end().await;
}

/// The agent asks while nobody has the session for certain.
#[tokio::test]
async fn a_wakeup_asked_for_during_a_move_goes_to_whoever_has_the_session_then() {
    for moves in [false, true] {
        let (mut desk, mut timers) = desk(None).await;
        desk.hear_reports();
        let fenced = desk.moves().fence(S).await.unwrap();
        desk.hub.schedule_wakeup_at(S, DUE, TEXT.into());
        tokio::time::sleep(Duration::from_millis(100)).await;
        if moves {
            desk.moves().commit(S, &fenced, 1).await.unwrap();
            desk.hub.mark_session(S, SessionMark::Moved);
        }
        assert_eq!(desk.moves().settle(S).unwrap(), moves);
        desk.until(|desk| desk.hub.has_wakeup(S)).await;
        assert_eq!(desk.hub.is_actor_session(S), moves);
        let in_the_hub = armed(&mut timers).len();
        assert_eq!(in_the_hub, usize::from(!moves));
        desk.nothing_left();
        desk.end().await;
    }
}

/// A timer that goes off during a move that fails is not lost.
#[tokio::test]
async fn a_failed_move_arms_what_went_off_meanwhile_again() {
    let (mut desk, mut timers) = desk(Some(5)).await;
    let before = desk.main().await;
    desk.moves().fence(S).await.unwrap();
    assert!(!desk.hub.fire_wakeup(S, 0, TEXT.into()));
    desk.hub.fire_scheduled_draft(S, "d2");
    assert!(!desk.moves().settle(S).unwrap());
    let heard: Vec<_> = std::iter::from_fn(|| timers.try_recv().ok()).collect();
    let wakeups = heard
        .iter()
        .filter(|timer| matches!(timer, ScheduleCmd::Arm { fire_at_ms: 5, .. }));
    assert_eq!(wakeups.count(), 1);
    let overdue = heard.iter().filter(
        |timer| matches!(timer, ScheduleCmd::ArmDraft { draft_id, .. } if draft_id == "d2"),
    );
    assert_eq!(overdue.count(), 1);
    assert_eq!(desk.main().await, before);
    desk.nothing_left();
    desk.end().await;
}
