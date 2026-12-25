//! A session with an actor calls another agent, and goes home and back. The moves and
//! the starts are the real ones; the Machine that runs a child is not there.
use super::commands::{WAITS, queue_is, stays};
use super::sessions::{items, nothing_leaves, prepared, runs, seeded, shifts};
use super::*;
use crate::{
    server::{
        managed_calls::{
            leased::{follow_all, tests as made_up},
            made_up_launches::{DELETION_TITLE, approved_in, asks_in, launches, withdrawn_in},
        },
        session_trash,
    },
    store::completion_id_for_call,
};

/// Neither side lets the session go while a call runs, an approval waits or an end is
/// not settled, and nothing of it comes again on the other side.
#[test]
fn a_session_goes_home_and_back_between_two_calls() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, true));
    process(async {
        let controller = runs(dir, &machine).await;
        let state = controller.state();
        // In the Hub, as today.
        let asked = asks_in(state, MOVED, "in-the-hub").await;
        let why = stays(&controller, dir, "home").await;
        assert!(
            why.iter().any(|one| one.contains("pending_approval")),
            "{why:?}"
        );
        approved_in(state, MOVED, &asked).await;
        let call = launches(state).await.remove(0);
        made_up::starts_in(state, MOVED, &call).await;
        assert!(!stays(&controller, dir, "home").await.is_empty());
        made_up::ends_in(state, MOVED, &call).await;
        let told = completion_id_for_call(&call);
        queue_is(&controller, &[WAITS, &told]).await;
        controller.hub().remove_queued_by_cmid(MOVED, &told);
        let store = controller.store();
        let read = store.mark_call_notice_consumed_for_result_read(MOVED, &call, &told, 1);
        read.await.unwrap();

        shifts(&controller, dir, "home").await;
        let asked = asks_in(state, MOVED, "at-home").await;
        assert_eq!(stays(&controller, dir, "main").await, ["pending_approval"]);
        approved_in(state, MOVED, &asked).await;
        assert_eq!(stays(&controller, dir, "main").await, ["pending_approval"]);
        nothing_leaves(&machine, 0).await;
        controller.end(End::Crash).await;
    });
    gone(dir);
    let call = "call-at-home";
    let told = completion_id_for_call(call);
    process(async {
        let controller = runs(dir, &machine).await;
        let state = controller.state();
        // The approval survived, and its call starts once.
        assert_eq!(launches(state).await, [call]);
        assert!(launches(state).await.is_empty());
        made_up::starts_in(state, MOVED, call).await;
        assert_eq!(stays(&controller, dir, "main").await, ["work"]);
        made_up::ends_in(state, MOVED, call).await;
        queue_is(&controller, &[WAITS, &told]).await;
        assert_eq!(stays(&controller, dir, "main").await, ["notice"]);
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        let state = controller.state();
        follow_all(state).await;
        queue_is(&controller, &[WAITS, &told]).await;
        made_up::reads(state, MOVED, call).await;
        queue_is(&controller, &[WAITS]).await;
        shifts(&controller, dir, "main").await;
        assert_eq!(items(&controller)[0], [WAITS]);
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        let state = controller.state();
        nothing_leaves(&machine, 0).await;
        assert_eq!(items(&controller)[0], [WAITS], "it was read already");
        // It goes again, and works there again.
        shifts(&controller, dir, "home").await;
        made_up::run_in(state, MOVED, "second").await;
        made_up::ends_in(state, MOVED, "second").await;
        queue_is(&controller, &[WAITS, &completion_id_for_call("second")]).await;
        nothing_leaves(&machine, 0).await;
        controller.end(End::Release).await;
    });
    gone(dir);
}

/// As in the Hub: a session with an approval that is open does not go to the Trash, and
/// is deleted for good all the same when somebody asks for that. The approvals are taken
/// back first, and the process may end right after that.
#[test]
fn a_deletion_for_good_takes_the_approvals_of_the_session_with_it() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, true));
    process(async {
        let controller = runs(dir, &machine).await;
        let (state, store) = (controller.state(), controller.store());
        for home in [false, true] {
            if home {
                shifts(&controller, dir, "home").await;
            }
            let asked = asks_in(state, MOVED, &format!("open-{home}")).await;
            let refused = session_trash::retire_handed_off(state, MOVED).await;
            let why = refused.unwrap_err();
            assert!(why.contains("1 call waiting for approval"), "{why}");
            assert!(store.has_open_approval(MOVED).await.unwrap());
            assert!(!state.hub.session_is_trashed(MOVED));
            if !home {
                let row = store.managed_call_approval(MOVED, &asked).await.unwrap();
                withdrawn_in(state, MOVED).await;
                assert_eq!(row.unwrap().state, crate::store::ApprovalState::Waiting);
            }
        }
        let allowed = asks_in(state, MOVED, "allowed").await;
        approved_in(state, MOVED, &allowed).await;
        // A move takes nothing back.
        assert_eq!(stays(&controller, dir, "main").await, ["pending_approval"]);
        assert!(store.has_open_approval(MOVED).await.unwrap());
        withdrawn_in(state, MOVED).await;
        // Nothing is open any more, so there is nothing new to say.
        withdrawn_in(state, MOVED).await;
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        let (state, store) = (controller.state(), controller.store());
        assert!(controller.hub().is_actor_session(MOVED));
        // A person sees both deletions that did not finish. The agent hears nothing.
        let (stored, hub) = shown(&controller).await;
        for rows in [stored, hub] {
            assert_eq!(deletions_begun(&rows), 2);
        }
        assert_eq!(items(&controller)[0], [WAITS]);
        assert!(launches(state).await.is_empty());
        // Somebody asks for the deletion again, and there is a new approval.
        let again = asks_in(state, MOVED, "again").await;
        approved_in(state, MOVED, &again).await;
        session_trash::delete_now(state, MOVED).unwrap();
        until("it is deleted", async || {
            state.hub.session_info(MOVED).is_none()
        })
        .await;
        assert!(launches(state).await.is_empty());
        assert!(!store.has_open_approval(MOVED).await.unwrap());
        assert!(store.managed_calls(MOVED, None).await.unwrap().is_empty());
        nothing_leaves(&machine, 0).await;
        controller.end(End::Release).await;
    });
    gone(dir);
}

fn deletions_begun(rows: &[Envelope]) -> usize {
    let begun = |row: &&Envelope| match &row.event {
        Event::Update { update } => {
            update["sessionUpdate"] == "notice" && update["title"] == DELETION_TITLE
        }
        _ => false,
    };
    rows.iter().filter(begun).count()
}
