//! A session in the Trash, while it changes hands. What comes due there is kept, and
//! only a person sends it again.
use std::time::Duration;

use super::*;
use crate::session_folders::FolderActor;

const WAKEUP: &str = "look again";

impl Desk {
    fn goes_to_trash(&self) {
        let gone = [S.to_owned()];
        (self.hub)
            .trash_items(&FolderActor::local(), &[], &gone, 7)
            .unwrap();
        assert!(self.hub.session_is_trashed(S));
    }

    fn restored(&self) {
        let back = [S.to_owned()];
        (self.hub)
            .restore_items(&FolderActor::local(), &[], &back)
            .unwrap();
        assert!(!self.hub.session_is_trashed(S));
    }

    /// Whether the drafts d1, which is ahead, and d2, which is overdue, are armed.
    fn armed(&self) -> [bool; 2] {
        let state = self.state();
        ["d1", "d2"].map(|id| {
            let mut drafts = state.drafts.iter();
            drafts.any(|draft| draft.id == id && draft.schedule.is_some())
        })
    }

    async fn until_state(&self, what: impl Fn(&State) -> bool) {
        let done = async {
            while !what(&self.state()) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let done = tokio::time::timeout(Duration::from_secs(20), done).await;
        assert!(done.is_ok(), "it never came");
    }

    async fn all_due(&self) {
        while self.host.deliver_due().await.unwrap() > 0 {}
    }
}

/// Not paused, with an overdue draft and an overdue wakeup.
async fn due() -> Desk {
    let mut seed = full();
    (seed.settings).retain(|(key, _)| *key != keys::SESSION_QUEUE_PAUSED_PREFIX);
    seed.queue.clear();
    let waits = |key: &str| key == keys::SESSION_RESOURCE_WAIT_PREFIX;
    seed.settings.retain(|(key, _)| !waits(key));
    let desk = Desk::new(seed).await;
    desk.sql(&format!(
        "INSERT INTO scheduled_wakeups VALUES('{S}',5,'{WAKEUP}')"
    ))
    .await;
    desk.hub.rearm_wakeup(S, 5, WAKEUP.into());
    desk
}

#[tokio::test]
async fn a_session_in_the_trash_goes_both_ways_without_a_change() {
    let mut desk = Desk::new(full()).await;
    desk.goes_to_trash();
    let before = desk.main().await;
    assert_eq!(before.columns["trashed_at_ms"], 7);
    for _ in 0..2 {
        desk.moves().to_actor(S).await.unwrap();
        assert!(desk.hub.session_is_trashed(S));
        assert_eq!(desk.main().await, before);
        desk.moves().to_hub(S).await.unwrap();
        assert!(desk.hub.session_is_trashed(S));
        assert_eq!(desk.main().await, before);
    }
    desk.nothing_left();
    desk.end().await;
}

/// Restored in the actor or after its return, and with the timers heard before the
/// restore or not at all.
#[tokio::test]
async fn what_came_due_in_the_trash_is_kept_for_a_person() {
    for (heard, returns) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut desk = due().await;
        let reports = Reports::new(Arc::clone(&desk.host), SCOPE.to_owned(), desk.hub.clone());
        tokio::spawn(reports.run(desk.stop.subscribe()));
        desk.goes_to_trash();
        desk.moves().to_actor(S).await.unwrap();
        assert_eq!(desk.armed(), [true, true]);
        if heard {
            desk.all_due().await;
            assert_eq!(desk.armed(), [true, false]);
        }
        if returns {
            desk.moves().to_hub(S).await.unwrap();
            desk.restored();
        } else {
            desk.restored();
            // The actor hears of it by a report.
            desk.until_state(|state| state.trash.trashed.is_none())
                .await;
            assert_eq!(desk.armed(), [true, false]);
            desk.all_due().await;
            assert_eq!(desk.state().wakeup, None);
            assert!(desk.state().queue.is_empty());
            desk.nothing_left();
            desk.moves().to_hub(S).await.unwrap();
        }
        let stored = desk.main().await;
        assert!(stored.queue().unwrap().is_empty());
        assert_eq!(stored.wakeup, None);
        let drafts = stored.drafts().unwrap();
        let of = |id: &str| drafts.iter().find(|row| row.id == id).unwrap();
        assert!(of("d1").schedule.is_some() && of("d2").schedule.is_none());
        let kept = drafts.iter().filter(|row| row.text == WAKEUP);
        assert_eq!(kept.count(), 1, "heard {heard}, returns {returns}");
        desk.nothing_left();
        desk.end().await;
    }
}

/// The Controller ends before the actor hears of the restore, or the return is
/// faster. The late timers come after that.
#[tokio::test]
async fn a_restore_that_nobody_told_the_actor_of_sends_nothing() {
    for returns in [false, true] {
        let mut desk = due().await;
        desk.goes_to_trash();
        desk.moves().to_actor(S).await.unwrap();
        desk.restored();
        assert_eq!(desk.armed(), [true, true]);
        // Another command first, which must not hide it.
        desk.give(Rule::Pause { on: false }, None).await.unwrap();
        if !returns {
            desk.all_due().await;
            assert_eq!(desk.armed(), [true, false]);
            let state = desk.state();
            assert!(state.queue.is_empty() && state.sent.is_none());
            assert!(state.wakeup.is_none() && !state.restored);
        }
        desk.nothing_left();
        desk.moves().to_hub(S).await.unwrap();
        let stored = desk.main().await;
        assert!(stored.queue().unwrap().is_empty() && stored.wakeup.is_none());
        let drafts = stored.drafts().unwrap();
        let scheduled = drafts.iter().filter(|row| row.schedule.is_some());
        assert_eq!(scheduled.count(), 1);
        assert!(drafts.iter().any(|row| row.text == WAKEUP));
        desk.nothing_left();
        desk.end().await;
    }
}

/// The move into the Trash is only reserved, or a deletion begins and may fail. A
/// timer waits for the end of it.
#[tokio::test]
async fn a_timer_waits_while_the_move_into_the_trash_is_open() {
    for (reserves, goes) in [(true, true), (true, false), (false, false)] {
        let mut desk = due().await;
        desk.moves().to_actor(S).await.unwrap();
        let (who, gone) = (FolderActor::local(), [S.to_owned()]);
        let reserve = || desk.hub.reserve_trash_items(&who, &[], &gone, 7).unwrap();
        let pending = reserves.then(reserve);
        desk.hub.set_closing(S, !reserves);
        desk.host.deliver_due().await.unwrap();
        assert_eq!(desk.armed(), [true, true]);
        assert!(desk.state().wakeup.is_some());
        desk.nothing_left();
        desk.hub.set_closing(S, false);
        if let Some(pending) = pending.filter(|_| goes) {
            desk.hub.commit_reserved_trash(pending, false);
        }
        // Both come again.
        let again = async {
            while desk.armed()[1] || desk.state().wakeup.is_some() {
                desk.host.deliver_due().await.unwrap();
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        let again = tokio::time::timeout(Duration::from_secs(20), again).await;
        assert!(again.is_ok(), "a timer was lost, {goes}");
        if goes {
            desk.nothing_left();
        } else {
            // As ever they wait in the queue now, and the Controller lets it go on.
            assert_eq!(desk.state().queue.len(), 2);
        }
        desk.end().await;
    }
}

/// What a person may not do there in the Hub, the actor does not do either.
#[tokio::test]
async fn an_actor_refuses_what_the_hub_refuses_in_the_trash() {
    for place in ["reserved", "trashed", "closing"] {
        for moved in [false, true] {
            let mut desk = Desk::new(full()).await;
            if moved {
                desk.moves().to_actor(S).await.unwrap();
            }
            let mut pending = None;
            let (who, gone) = (FolderActor::local(), [S.to_owned()]);
            match place {
                "reserved" => {
                    pending = Some(desk.hub.reserve_trash_items(&who, &[], &gone, 7).unwrap());
                }
                "trashed" => desk.goes_to_trash(),
                _ => desk.hub.set_closing(S, true),
            }
            if moved {
                let new = New {
                    id: "x".into(),
                    cmid: Some("fresh".into()),
                    kind: Kind::Prompt,
                    text: Given::Given,
                };
                let submit = Rule::Submit {
                    new,
                    origin: Some(Origin::Owner),
                    by: Origin::Owner,
                    front: false,
                    managed: false,
                };
                let said = desk.give(submit, Some("x")).await.unwrap_err();
                assert!(said.to_string().contains("Trashed"), "{place}: {said:#}");
                assert_eq!(desk.state().queue.len(), 3);
                // The pause has to work everywhere.
                let on = false;
                let said = desk.give(Rule::Pause { on }, None).await.unwrap();
                assert!(
                    matches!(said, Some(Reply::Done { .. })),
                    "{place}: {said:?}"
                );
            } else {
                assert!(!desk.submit("fresh").admitted(), "{place}");
                desk.hub.set_paused(S, false);
                let (queue, _) = desk.hub.queue_and_drafts(S, |_| true).unwrap();
                assert_eq!(queue.len(), 3, "{place}");
            }
            desk.nothing_left();
            drop(pending);
            desk.end().await;
        }
    }
}
