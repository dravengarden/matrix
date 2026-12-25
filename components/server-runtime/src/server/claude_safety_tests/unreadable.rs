//! A session whose stored Provider behavior is from a later release.
use super::hub::HubController;
use super::machine::Machine;
use super::{Controller, End};

/// It sends nothing, keeps what was stored, and there is one incident, which
/// has nothing of the value.
#[tokio::test]
async fn a_behavior_of_a_later_release_is_kept_and_reported() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = HubController::start(directory.path(), &machine).await;
    controller.start_without_gap();
    controller.add_session("claude").await;
    let change = "UPDATE sessions SET provider_behavior=
        json_set(provider_behavior,'$.newer','secret') WHERE id='claude'";
    controller.store().execute_for_test(change).await.unwrap();
    let stored = || {
        let db = directory.path().join("matrix.sqlite");
        let db = crate::actor_ledger::Connection::open(db).unwrap();
        let query = "SELECT provider_behavior FROM sessions WHERE id='claude'";
        db.query_row(query, [], |row| row.get::<_, String>(0))
            .unwrap()
    };
    let written = stored();
    assert!(written.contains("secret"));
    controller.end(End::Crash).await;

    for round in 0..2 {
        let controller = HubController::start(directory.path(), &machine).await;
        controller.start_without_gap();
        controller
            .submit("claude", &format!("m{round}"), "do it")
            .await;
        let sent = machine.settled().await;
        assert!(sent.is_empty(), "{}", controller.explain().await);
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
