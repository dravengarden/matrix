use super::*;

const PRODUCER: &str = "claude-deepseek";
const EPOCH: &str = "epoch-1";
/// Some public key; nothing is encrypted here.
const RECIPIENT: &str = "CQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

fn event(sequence: u64, agent: &str) -> ProviderUsageEvent {
    serde_json::from_value(serde_json::json!({
        "schema_version": 1, "producer_id": PRODUCER, "sequence": sequence,
        "occurred_at_ms": 1_786_000_000_000_u64 + sequence,
        "account_fingerprint": "0123456789abcdef", "provider": "deepseek", "agent": agent,
        "model": "deepseek-flash", "status": 200,
        "input_tokens": 10, "output_tokens": 4,
    }))
    .unwrap()
}

fn broken(sequence: u64) -> ProviderUsageEvent {
    let mut event = event(sequence, "claude");
    event.status = 0;
    event
}

fn sorted(events: Vec<ProviderUsageEvent>, allowed: &[&str]) -> UsageBatch {
    let ends = (events[0].sequence, events.last().unwrap().sequence);
    sort(PRODUCER, ends, events, |event| {
        allowed.contains(&event.agent.as_str())
    })
    .unwrap()
}

struct Fixture {
    store: Store,
    _root: tempfile::TempDir,
}

impl Fixture {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}", root.path().join("store.sqlite3").display());
        let store = Store::connect(&url, root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let key = crate::machine_auth::MachineIdentity::load_or_create(root.path()).unwrap();
        let token = store
            .create_machine_enrollment("hawk", "Fake", 60)
            .await
            .unwrap();
        store
            .consume_machine_enrollment(&token, key.public_key(), RECIPIENT)
            .await
            .unwrap();
        store
            .machine_connected(
                "hawk",
                key.public_key(),
                EPOCH,
                "linux",
                "x86_64",
                "outbound_wss",
                &serde_json::json!({}),
            )
            .await
            .unwrap();
        Self { store, _root: root }
    }

    async fn settle(&self, batch: &UsageBatch) -> Settled {
        settle(&self.store, "hawk", EPOCH, PRODUCER, batch)
            .await
            .unwrap()
    }

    /// Requests counted for `agent`.
    async fn counted(&self, agent: &str) -> i64 {
        let (from, to) = (1_786_000_000_000, 1_786_000_060_000);
        let agent = [agent.to_owned()];
        let usage = self
            .store
            .provider_usage_activity("deepseek", from, to, &agent, &[]);
        let usage = usage.await.unwrap();
        usage["summary"]["requests"].as_i64().unwrap()
    }
}

/// The batch that stayed on Hawk: usage of an agent the Controller did not
/// expect behind the shared gateway, with usage it can count around it.
#[tokio::test]
async fn unknown_usage_waits_without_blocking_or_losing_other_usage() {
    let fixture = Fixture::new().await;
    let events = vec![
        event(1, "claude"),
        event(2, "new-agent"),
        event(3, "claude"),
    ];
    let batch = sorted(events.clone(), &["claude"]);
    assert_eq!(batch.held.as_ref().unwrap().0, 2);
    assert_eq!(fixture.settle(&batch).await, Settled::Stored(Some(1)));
    assert_eq!(fixture.counted("claude").await, 2);
    assert_eq!(fixture.counted("new-agent").await, 0);
    assert!(fixture.store.runtime_incidents(9).await.unwrap().is_empty());

    // The Machine repeats what it still has. Once the agent is known the rest
    // is counted, and nothing twice.
    let batch = sorted(events[1..].to_vec(), &["claude"]);
    assert_eq!(fixture.settle(&batch).await, Settled::Stored(None));
    let batch = sorted(events[1..].to_vec(), &["claude", "new-agent"]);
    assert!(batch.held.is_none());
    assert_eq!(fixture.settle(&batch).await, Settled::Stored(Some(3)));
    assert_eq!(fixture.counted("claude").await, 2);
    assert_eq!(fixture.counted("new-agent").await, 1);
}

#[tokio::test]
async fn broken_usage_is_kept_once_as_an_incident_and_leaves_the_queue() {
    let fixture = Fixture::new().await;
    let batch = sorted(vec![broken(1), event(2, "claude"), broken(3)], &["claude"]);
    for _ in 0..2 {
        // A lost acknowledgement repeats the batch.
        assert_eq!(fixture.settle(&batch).await, Settled::Stored(Some(3)));
    }
    assert_eq!(fixture.counted("claude").await, 1);
    let incidents = fixture.store.runtime_incidents(9).await.unwrap();
    assert_eq!(incidents.len(), 2);
    for incident in incidents {
        assert_eq!(incident.classification, "provider_usage_invalid");
        assert_eq!(incident.machine_id.as_deref(), Some("hawk"));
        // The whole event, so it can still be counted by hand.
        let kept: ProviderUsageEvent =
            serde_json::from_value(incident.detail["event"].clone()).unwrap();
        assert!(kept == broken(1) || kept == broken(3));
    }
}

/// The incident is the only copy once the Machine has its acknowledgement. So
/// this write must fail with the ledger, never be given up.
#[tokio::test]
async fn broken_usage_waits_on_the_machine_until_its_incident_is_stored() {
    let fixture = Fixture::new().await;
    let store = &fixture.store;
    let ledger =
        crate::server::persistence_tests::move_incidents(store, fixture._root.path()).await;
    let batch = sorted(vec![broken(1), event(2, "claude")], &["claude"]);

    store.locate_incidents(None).await.unwrap();
    let refused = settle(store, "hawk", EPOCH, PRODUCER, &batch).await;
    assert!(refused.is_err(), "acknowledged without a copy");
    assert_eq!(store.incident_writes_lost(), 0);

    let home = fixture._root.path().join("home");
    store.locate_incidents(Some(home)).await.unwrap();
    store.connect_incidents(&ledger).await.unwrap();
    assert_eq!(fixture.settle(&batch).await, Settled::Stored(Some(2)));
    assert_eq!(fixture.counted("claude").await, 1);
    let kept = store.runtime_incidents(9).await.unwrap();
    assert_eq!(kept.len(), 1);
    let event: ProviderUsageEvent =
        serde_json::from_value(kept[0].detail["event"].clone()).unwrap();
    assert!(event == broken(1));
}

#[test]
fn a_newer_format_waits_for_a_newer_controller() {
    let mut newer = broken(1);
    newer.schema_version = 99;
    let batch = sort(PRODUCER, (1, 1), vec![newer], |_| true).unwrap();
    assert!(batch.invalid.is_empty() && batch.accepted.is_empty());
    assert_eq!((batch.held.unwrap().0, batch.acknowledge), (1, None));
}

#[test]
fn a_batch_that_contradicts_its_envelope_is_not_judged() {
    let events = || vec![event(2, "claude"), event(3, "claude")];
    for ends in [(1, 3), (2, 4)] {
        assert!(sort(PRODUCER, ends, events(), |_| true).is_err());
    }
    let reversed = events().into_iter().rev().collect();
    assert!(sort(PRODUCER, (3, 2), reversed, |_| true).is_err());
    assert!(sort(PRODUCER, (0, 0), Vec::new(), |_| true).is_err());
}
