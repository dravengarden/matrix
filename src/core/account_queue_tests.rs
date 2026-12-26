//! Who waits for whom in the queue of a protected account.
use std::time::Duration;

use futures::FutureExt as _;
use tokio::time::{sleep, timeout};

use super::*;
use crate::core::{ActorView, SessionOrigin};

fn hub(sessions: &[(&str, &str)]) -> Hub {
    let hub = Hub::new();
    for (id, provider) in sessions {
        let (id, provider) = ((*id).to_owned(), (*provider).to_owned());
        let origin = SessionOrigin::Web;
        hub.create_local_session(id.clone(), provider, "/tmp".into(), id, origin, false);
    }
    hub
}

fn from_hub<'a>(hub: &'a Hub, id: &'a str) -> impl Future<Output = Option<(SentByHub, ())>> + 'a {
    hub.send_by_hub(id, (), |()| {})
}

fn runs(hub: &Hub, id: &str, runs: bool) {
    let status = if runs { Status::Busy } else { Status::Running };
    hub.set_status(id, status, None);
}

#[tokio::test]
async fn prompts_of_the_hub_leave_side_by_side_without_an_actor() {
    let ids: Vec<_> = (0..20).map(|n| format!("s{n}")).collect();
    let sessions: Vec<_> = ids.iter().map(|id| (id.as_str(), "claude-code")).collect();
    let hub = hub(&sessions);
    let mut sending = Vec::new();
    for id in &ids {
        let sent = from_hub(&hub, id).now_or_never();
        sending.push(sent.expect("it waits for nobody").expect("it leaves"));
        runs(&hub, id, true);
    }
}

#[tokio::test]
async fn the_prompt_of_an_actor_leaves_alone_and_in_order() {
    let hub = hub(&[
        ("a", "claude-code"),
        ("b", "claude-code"),
        ("h", "claude-code"),
        ("i", "claude-code"),
        ("pi", "matrix-pi-anthropic"),
        ("codex", "codex"),
    ]);
    let first = from_hub(&hub, "h").await;
    let order = Arc::new(Mutex::new(Vec::new()));
    let mut tasks = tokio::task::JoinSet::new();
    for id in ["a", "i", "b"] {
        let (hub, order) = (hub.clone(), Arc::clone(&order));
        tasks.spawn(async move {
            if id == "i" {
                let _sent = from_hub(&hub, id).await;
                order.lock().push(id);
                sleep(Duration::from_millis(50)).await;
                order.lock().push(id);
            } else {
                let _sent = hub.send_alone(id).await.unwrap();
                order.lock().push(id);
                sleep(Duration::from_millis(50)).await;
                order.lock().push(id);
            }
        });
        sleep(Duration::from_millis(50)).await;
    }
    assert!(order.lock().is_empty(), "beside a prompt of the Hub");
    for other in ["pi", "codex"] {
        assert!(hub.send_alone(other).now_or_never().is_some(), "{other}");
    }
    drop(first);
    let all = async { while tasks.join_next().await.is_some() {} };
    timeout(Duration::from_secs(10), all).await.unwrap();
    assert_eq!(*order.lock(), ["a", "a", "i", "i", "b", "b"]);
}

#[tokio::test]
async fn with_actors_no_more_turns_run_than_before() {
    let ids: Vec<_> = (0..14).map(|n| format!("s{n}")).collect();
    let sessions: Vec<_> = ids.iter().map(|id| (id.as_str(), "claude-code")).collect();
    let hub = hub(&sessions);
    let fills = ids.iter().take(TURNS_SIDE_BY_SIDE);
    fills.for_each(|id| runs(&hub, id, true));
    let (actor, next) = (ids[12].as_str(), ids[13].as_str());
    assert!(hub.send_alone(actor).await.is_none());
    assert!(from_hub(&hub, next).await.is_some(), "as without actors");

    // One of the turns is of an actor.
    hub.show_actor(&ids[0], Some(ActorView::default()));
    let back = std::cell::Cell::new(0);
    let refused = hub.send_by_hub(next, (), |()| back.set(back.get() + 1));
    assert!(refused.await.is_none());
    assert_eq!(back.get(), 1);
    runs(&hub, &ids[1], false);
    assert!(from_hub(&hub, next).await.is_some());
    assert!(hub.send_alone(actor).await.is_some());
}
