//! H20: a prompt of the superagent that the last check refuses is gone. It
//! starts no worker, waits in no queue and does not come back.
use super::*;
use crate::superagent::{DispatchContext, PROMPT_PREFIX};

#[tokio::test]
async fn a_supervised_prompt_that_is_refused_on_its_way_is_gone() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = Actors::start(directory.path(), &machine).await;
    let hub = actors.hub.hub();
    // The superagent is not set up here, so its own admission refuses; the Hub
    // refuses the other one, whose session does not run there.
    for (session, runs) in [("s", true), ("asleep", false)] {
        actors.hub.add_session_of(PROVIDER, session).await;
        let begin = Command::Begin {
            identity: Identity::default(),
            status: Status::Running,
        };
        give(&actors.host, session, "begin", &begin).await;
        if runs {
            hub.set_status(session, crate::core::Status::Running, None);
        }
        let supervise = Command::Supervise {
            cmid: format!("{PROMPT_PREFIX}{session}"),
            text: Text {
                text: "look".into(),
                content: Vec::new(),
            },
            open: true,
            unread: false,
            context: Context::Open,
            pair: true,
            supervision: DispatchContext {
                owner: "owner".into(),
                coordinator: session.into(),
                worker: "worker".into(),
                revision: 1,
                evidence: "e".into(),
                follow_up: false,
            },
        };
        give(&actors.host, session, "supervise", &supervise).await;
        actors.stage(session, None).await;
        let after = state(&actors.host, session);
        assert!(after.queue.is_empty() && after.drafts.is_empty());
        assert!(after.flight.free() && !hub.session_has_in_flight_prompt(session));
        give(&actors.host, session, "drain", &drain()).await;
        assert_eq!(state(&actors.host, session).sent, None);
    }
    assert!(machine.settled().await.is_empty());
    assert!(machine.asked_to_start().is_empty());
    actors.end(End::Release).await;
}
