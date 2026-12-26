//! A session whose stored Provider behavior this release cannot read.
use super::hub::HubController;
use super::machine::Machine;
use super::{Controller, End};

/// What one session has stored, and what the Controller says of it. It sends
/// nothing, keeps what was stored, and there is one incident, which has nothing
/// of the value. `left_out`: the session is not restored either.
async fn is_kept_and_reported(change: &str, left_out: bool) {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = HubController::start(directory.path(), &machine).await;
    controller.start_without_gap();
    for session in ["claude", "beside"] {
        controller.add_session(session).await;
    }
    let change = format!("UPDATE sessions SET provider_behavior={change} WHERE id='claude'");
    controller.store().execute_for_test(&change).await.unwrap();
    if left_out {
        let mark = "INSERT INTO settings(key,value) VALUES('session_ledger:session:claude',
            '{\"state\":\"held\",\"reason\":\"test\"}')";
        controller.store().execute_for_test(mark).await.unwrap();
    }
    let stored = || {
        let db = directory.path().join("matrix.sqlite");
        let db = crate::actor_ledger::Connection::open(db).unwrap();
        let query = "SELECT CAST(provider_behavior AS TEXT) FROM sessions WHERE id='claude'";
        db.query_row(query, [], |row| row.get::<_, String>(0))
            .unwrap()
    };
    let written = stored();
    assert!(written.contains("secret"));
    controller.end(End::Crash).await;

    for round in 0..2 {
        let controller = HubController::start(directory.path(), &machine).await;
        controller.start_without_gap();
        let id = format!("m{round}");
        if left_out {
            assert!(controller.hub().is_left_out("claude"));
        } else {
            controller.submit("claude", &id, "do it").await;
        }
        controller.submit("beside", &id, "do it").await;
        assert!(machine.wait_for(round + 1).await, "the other one works");
        machine.finish_all();
        let sent = machine.settled().await;
        let beside = sent.iter().all(|sent| sent.session == "beside");
        assert!(beside, "{}", controller.explain().await);
        let incidents = controller.store().runtime_incidents(50).await.unwrap();
        let mut found = incidents
            .iter()
            .filter(|incident| incident.classification == "provider_behavior_unreadable");
        let incident = found.next().expect("an incident");
        assert!(found.next().is_none());
        assert_eq!(incident.session_id.as_deref(), Some("claude"));
        let text = serde_json::to_string(incident).unwrap();
        assert!(
            !text.contains("secret") && !text.contains("newer"),
            "{text}"
        );
        assert_eq!(stored(), written);
        controller.end(End::Crash).await;
    }
}

const NEWER: &str = "json_set(provider_behavior,'$.newer','secret')";

#[tokio::test]
async fn a_behavior_of_a_later_release_is_kept_and_reported() {
    is_kept_and_reported(NEWER, false).await;
}

/// The other sessions start all the same.
#[tokio::test]
async fn a_behavior_that_is_no_json_is_kept_and_reported() {
    is_kept_and_reported("'{\"secret\":'", false).await;
}

#[tokio::test]
async fn a_session_that_is_left_out_is_reported_too() {
    is_kept_and_reported(NEWER, true).await;
}
