//! The queue of one account, through the lane itself. No prompt of Claude leaves
//! through the lane, so the account is one of a Provider without a row in the table
//! of protected accounts, which gets the same protection.
use super::*;
use crate::account_protection::TURNS_SIDE_BY_SIDE;

const UNKNOWN: &str = "invented";

/// Turns of the Hub fill the account. Prompts of actors then leave one by one, in
/// their order, as turns end.
#[tokio::test]
async fn prompts_of_actors_wait_for_room_and_keep_their_order() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = Actors::start(directory.path(), &machine).await;
    actors.hub.pace_starts(Duration::from_millis(100));
    let of_hub: Vec<_> = (0..TURNS_SIDE_BY_SIDE)
        .map(|n| format!("hub-{n}"))
        .collect();
    for id in &of_hub {
        actors.hub.add_session_of(UNKNOWN, id).await;
        actors.hub.submit(id, id, "x").await;
    }
    let full = TURNS_SIDE_BY_SIDE;
    assert!(
        machine.wait_for(full).await,
        "{}",
        actors.hub.explain().await
    );
    let ours = ["a", "b", "c"];
    for id in ours {
        actors.hub.add_session_of(UNKNOWN, id).await;
        begin(&actors.host, id).await;
        // Its worker runs already.
        machine.run_idle(id, Vec::new());
    }
    for id in ours {
        give(&actors.host, id, "client", &submit(id)).await;
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(machine.delivered().len(), full, "beside a full account");
    for (n, id) in ours.into_iter().enumerate() {
        machine.finish(&of_hub[n]);
        assert!(
            machine.wait_for(full + n + 1).await,
            "{}",
            actors.hub.explain().await
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
        let sent = machine.delivered();
        assert_eq!(sent.len(), full + n + 1, "one for each that ended");
        assert_eq!(sent[full + n].id, id);
        assert_eq!(machine.running(), full);
    }
    actors.end(End::Release).await;
}
