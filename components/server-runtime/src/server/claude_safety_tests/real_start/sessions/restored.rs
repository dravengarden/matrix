//! A session with an actor that comes back from the Trash. Its agent is signed in and
//! only sleeps, so whatever stays in the queue can leave.
use super::prompts::{asleep, resume, signed_in};
use super::*;

/// A wakeup and a prompt of another session wait behind the prompt of a person. After
/// the Trash, a kill and the resume of a person, only the last one is sent.
#[test]
fn a_restored_actor_sends_only_what_a_person_sent() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    signed_in(dir, &machine, true);
    asleep(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        let hub = controller.hub();
        shifts(&controller, dir, "home").await;
        assert!(hub.is_actor_session(MOVED));
        let peer = RequestCaller::Agent {
            session_id: OTHER.into(),
        };
        let (text, id) = (("peer".to_owned(), Vec::new()), Some("peer".to_owned()));
        let sent = submit(controller.state(), &peer, MOVED, text, id, Place::Back).await;
        assert_eq!(sent, Admission::Accepted);
        hub.schedule_wakeup_at(MOVED, crate::server::automations::now_ms(), "wake".into());
        // All of it waits before the session goes, however long that takes.
        until("the wakeup has fired", async || {
            let [queue, _] = items(&controller);
            queue.len() == 3 && queue.iter().any(|id| id.starts_with("__wake__"))
        })
        .await;
        let moved = [MOVED.to_owned()];
        let state = controller.state();
        let gone = session_trash::trash(state, &owner(), &[], &moved).await;
        gone.unwrap();
        assert!(hub.session_is_trashed(MOVED));
        assert_eq!(items(&controller)[0].len(), 3);
        session_trash::restore(state, &owner(), &[], &moved).unwrap();
        assert!(!hub.session_is_trashed(MOVED));
        assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
        nothing_leaves(&machine, 0).await;
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        assert!(controller.hub().is_actor_session(MOVED));
        nothing_leaves(&machine, 0).await;
        resume(&controller).await;
        assert!(machine.wait_for(1).await, "{}", controller.explain().await);
        machine.echo(MOVED, "waits", "waits");
        machine.finish(MOVED);
        // The agent is free now, so the next one would leave.
        tokio::time::sleep(Duration::from_secs(5)).await;
        let sent = machine.settled().await;
        let sent: Vec<_> = sent.iter().map(|prompt| prompt.text.as_str()).collect();
        assert_eq!(sent, ["waits"], "{}", controller.explain().await);
        assert!(controller.hub().handover_refusal(MOVED).is_none());
        let (queue, drafts) = controller.hub().queue_and_drafts(MOVED, |_| true).unwrap();
        let mut kept: Vec<_> = drafts.into_iter().map(|draft| draft.text).collect();
        kept.sort_unstable();
        assert!(queue.is_empty());
        assert_eq!(kept, ["a draft", "peer", "wake"]);
        controller.end(End::Release).await;
    });
    gone(dir);
}
