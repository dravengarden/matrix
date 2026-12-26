//! Time deletes only what a person has put in the Trash, also with an actor.
use super::*;

/// Whether the retention may delete it when its time is over.
pub(super) fn deliberate(controller: &HubController) -> bool {
    let hub = controller.hub();
    let at = hub.session_info(MOVED).unwrap().meta.trashed_at_ms;
    session_trash::origin::session(MOVED).deliberate(&hub, at.unwrap())
}

/// Its time is over long ago, and it stays.
async fn is_kept(controller: &HubController, home: bool) {
    let (state, hub) = (controller.state(), controller.hub());
    assert!(!deliberate(controller));
    for _ in 0..2 {
        session_trash::retention_pass(state, i64::MAX).await;
        assert!(deleting::waiting(state).is_empty());
        assert!(hub.session_is_trashed(MOVED));
        assert_eq!(hub.is_actor_session(MOVED), home);
    }
    assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
}

/// A mark that got lost and one of nobody keep it on either side and after a crash.
/// The mark of a person lets it go, through the way back.
#[test]
fn only_the_mark_of_a_person_lets_time_delete_a_session_with_an_actor() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    let own = [MOVED.to_owned()];
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, false));
    process(async {
        let controller = runs(dir, &machine).await;
        let trashed = session_trash::trash(controller.state(), &owner(), &[], &own).await;
        trashed.unwrap();
        shifts(&controller, dir, "home").await;
        assert!(deliberate(&controller));
        assert!((controller.hub().store_barrier().unwrap().await.unwrap()).unwrap());
        controller.end(End::Crash).await;
    });
    gone(dir);
    let db = Connection::open(dir.join("matrix.sqlite")).unwrap();
    let lost = "DELETE FROM settings WHERE key='person_trash:session:moved'";
    assert_eq!(db.execute(lost, []).unwrap(), 1);
    drop(db);
    process(async {
        let controller = runs(dir, &machine).await;
        let state = controller.state();
        is_kept(&controller, true).await;
        shifts(&controller, dir, "main").await;
        is_kept(&controller, false).await;
        // The mark of an earlier stay says nothing about one that nobody asked for.
        session_trash::restore(state, &owner(), &[], &own).unwrap();
        let trashed = session_trash::trash(state, &owner(), &[], &own).await;
        trashed.unwrap();
        assert!(deliberate(&controller));
        session_trash::restore(state, &owner(), &[], &own).unwrap();
        let retired = session_trash::retire(state, &owner(), MOVED).await;
        retired.unwrap();
        is_kept(&controller, false).await;
        shifts(&controller, dir, "home").await;
        is_kept(&controller, true).await;
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        let (state, hub) = (controller.state(), controller.hub());
        is_kept(&controller, true).await;
        session_trash::restore(state, &owner(), &[], &own).unwrap();
        let trashed = session_trash::trash(state, &owner(), &[], &own).await;
        trashed.unwrap();
        assert!(deliberate(&controller) && hub.is_actor_session(MOVED));
        until("time deletes it", async || {
            session_trash::retention_pass(state, i64::MAX).await;
            hub.session_info(MOVED).is_none()
        })
        .await;
        assert!(hub.session_info(OTHER).is_some());
        nothing_leaves(&machine, 0).await;
        controller.end(End::Release).await;
    });
    gone(dir);
}
