//! A Machine disconnects before it got a prompt, while others look at the same
//! session: a retry that began earlier, or the end of the send itself.

use super::*;
use crate::core::{BEFORE_THE_WAIT, RESTART_DETAIL, WITH_THE_WAIT};
use crate::prompt_origin::RequestCaller;

const NEXT: &str = "second";

/// Whether a person stopped the session, for both providers.
fn cases() -> impl Iterator<Item = (&'static str, bool, String)> {
    PROVIDERS.into_iter().flat_map(|provider| {
        [true, false].map(|stopped| (provider, stopped, format!("{provider}, stopped {stopped}")))
    })
}

/// The next prompt is with the runtime, but not written to the Machine, when
/// the session is interrupted.
async fn handed_over(provider: &str, stopped: bool) -> (World, DispatchReq) {
    let mut world = restarted(provider);
    world.idle_worker().await;
    world.replay("end_turn").await;
    let sent = world.dispatches.try_recv().expect("the turn is over");
    assert_eq!(sent.cmid.as_deref(), Some(NEXT), "{provider}");
    let command =
        (world.runtime).try_prompt_traced(ID, sent.content.clone(), sent.cmid.clone(), None);
    assert!(command.is_ok(), "{provider}: {command:?}");
    world.hub.set_status(ID, Status::Busy, None);
    if stopped {
        world.hub.note_stop_asked(ID);
    }
    let detail = RESTART_DETAIL.to_owned();
    world.hub.set_status(ID, Status::Interrupted, Some(detail));
    (world, sent)
}

/// Every way in which a waiting queue goes on by itself.
fn retry(hub: &Hub) {
    let (queue, _) = hub.queue_and_drafts(ID, |_| true).unwrap();
    let row = queue.first().map(|head| head.id.as_str());
    hub.retry_connected_head(ID, row);
    hub.retry_connected_wait(ID);
    hub.retry_resource_wait(ID);
}

impl World {
    fn left(&mut self) -> Vec<(Option<String>, bool)> {
        std::iter::from_fn(|| self.dispatches.try_recv().ok())
            .map(|sent| (sent.cmid.clone(), sent.explicit))
            .collect()
    }

    /// Nothing sends the prompt but a person, and that once.
    fn only_a_person_sends_it(&mut self, of: &str) {
        assert_eq!(self.left(), [], "{of}: it left");
        assert!(self.hub.returned_row_at_head(ID).is_some(), "{of}");
        retry(&self.hub);
        assert_eq!(self.left(), [], "{of}: a retry sent it");
        let (queue, _) = self.hub.queue_and_drafts(ID, |_| true).unwrap();
        (self.hub).request_send_queued(ID, &queue[0].id, &RequestCaller::Person);
        assert_eq!(self.left(), [(Some(NEXT.to_owned()), true)], "{of}");
    }
}

#[tokio::test]
async fn a_retry_that_meets_a_returning_prompt_knows_that_it_came_back() {
    for (provider, stopped, of) in cases() {
        let (mut world, sent) = handed_over(provider, stopped).await;
        world.hub.finish_sent_dispatch(sent.ownership);
        let hub = world.hub.clone();
        BEFORE_THE_WAIT.set(Some(Box::new(move || retry(&hub))));
        world.runtime.disconnect();
        assert!(BEFORE_THE_WAIT.take().is_none(), "{of}: no return");
        if stopped {
            world.only_a_person_sends_it(&of);
            continue;
        }
        // It left with that retry, so it no longer waits.
        assert_eq!(world.left(), [(Some(NEXT.to_owned()), false)], "{of}");
        let wait = world.hub.session_info(ID).unwrap().meta.resource_wait;
        assert_eq!(wait, None, "{of}");
        retry(&world.hub);
        assert_eq!(world.left(), [], "{of}: only once");
    }
}

#[tokio::test]
async fn the_late_end_of_a_send_keeps_the_wait_of_its_returned_prompt() {
    for (provider, stopped, of) in cases() {
        let (mut world, sent) = handed_over(provider, stopped).await;
        world.runtime.disconnect();
        assert!(!world.hub.finish_sent_dispatch(sent.ownership), "{of}");
        if stopped {
            world.only_a_person_sends_it(&of);
            continue;
        }
        // Maintenance still finds the prompt, and sends it once.
        let row = world.hub.returned_dispatch_head(ID);
        assert!(row.is_some(), "{of}: no retry is left");
        world.hub.retry_connected_head(ID, row.as_deref());
        let again = world.dispatches.try_recv().expect("the retry sends it");
        assert_eq!((again.cmid.as_deref(), again.explicit), (Some(NEXT), false));
        // The end of the newer send ends the wait.
        assert!(world.hub.finish_sent_dispatch(again.ownership), "{of}");
        assert!(world.hub.returned_dispatch_head(ID).is_none(), "{of}");
        retry(&world.hub);
        assert_eq!(world.left(), [], "{of}: only once");
    }
}

#[tokio::test]
async fn a_retry_beside_the_wait_of_its_prompt_ends_that_wait() {
    for provider in PROVIDERS {
        let (mut world, sent) = handed_over(provider, false).await;
        world.hub.finish_sent_dispatch(sent.ownership);
        let hub = world.hub.clone();
        WITH_THE_WAIT.set(Some(Box::new(move || retry(&hub))));
        world.runtime.disconnect();
        assert!(WITH_THE_WAIT.take().is_none(), "{provider}: no return");
        let again = world.dispatches.try_recv().expect("the retry sends it");
        assert!(world.hub.finish_sent_dispatch(again.ownership));
        let wait = world.hub.session_info(ID).unwrap().meta.resource_wait;
        assert_eq!(wait, None, "{provider}");
        retry(&world.hub);
        assert_eq!(world.left(), [], "{provider}: only once");
    }
}

#[tokio::test]
async fn a_returned_prompt_that_was_removed_leaves_no_wait() {
    for (provider, stopped, of) in cases() {
        let (world, sent) = handed_over(provider, stopped).await;
        world.hub.finish_sent_dispatch(sent.ownership);
        let hub = world.hub.clone();
        BEFORE_THE_WAIT.set(Some(Box::new(move || {
            assert!(hub.remove_queued_by_cmid(ID, NEXT));
        })));
        world.runtime.disconnect();
        assert!(BEFORE_THE_WAIT.take().is_none(), "{of}: no return");
        let wait = world.hub.session_info(ID).unwrap().meta.resource_wait;
        assert_eq!(wait, None, "{of}");
    }
}
