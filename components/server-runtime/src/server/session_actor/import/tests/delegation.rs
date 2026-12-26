//! A session whose native context still has the retired guidance.
use super::*;
use crate::core::{Event, Retry};

const GUIDANCE: &str = "<system-reminder>\nold guidance\n</system-reminder>";

fn guided() -> Seed {
    let mut seed = full();
    seed.sent.insert(0, ("lost", false));
    let marker = json!({"schema": 1, "revision": 1, "enabled": true});
    let claim = json!({"cmid": "lost", "target": true, "text": GUIDANCE});
    let delivery = json!({"delivered": null, "epoch": 3, "claimed": claim});
    seed.settings
        .push((keys::SESSION_SOL_DELEGATION_PREFIX, marker));
    seed.settings
        .push((keys::SESSION_SOL_DELEGATION_DELIVERY_PREFIX, delivery));
    seed
}

impl Desk {
    pub(super) fn echo(&self, cmid: Option<&str>, text: &str) {
        let content = json!({"type": "text", "text": text});
        let update = json!({"sessionUpdate": "user_message_chunk", "content": content});
        let cmid = cmid.map(str::to_owned);
        self.hub
            .push_tagged_from_worker(S, Event::Update { update }, cmid);
    }
}

#[tokio::test]
async fn the_hub_goes_on_settling_the_old_guidance() {
    let mut desk = Desk::new(guided()).await;
    let before = desk.main().await;
    for _ in 0..2 {
        desk.moves().to_actor(S).await.unwrap();
        desk.moves().to_hub(S).await.unwrap();
        assert_eq!(desk.main().await, before);
    }
    desk.moves().to_actor(S).await.unwrap();

    // Another try of the prompt that brought it leaves it out.
    desk.hub.set_pending_echo_blocks(S, "lost", 2);
    desk.echo(Some("lost"), "the question");
    desk.echo(None, GUIDANCE);
    match desk.hub.plan_retry(S, &RequestCaller::Person, None) {
        Retry::Again { text, content, .. } => {
            assert_eq!(text, "the question");
            assert!(!json!(content).to_string().contains("guidance"));
        }
        _ => panic!("nothing to try again"),
    }

    // Clear ends it, and the session comes back without it.
    desk.hub.retire_sol_delegation_context(S);
    desk.moves().to_hub(S).await.unwrap();
    let stored = desk.main().await;
    let of = |prefix: &str| stored.settings[prefix].clone();
    let marker = of(keys::SESSION_SOL_DELEGATION_PREFIX);
    assert_eq!(marker["enabled"], json!(false));
    let delivery = of(keys::SESSION_SOL_DELEGATION_DELIVERY_PREFIX);
    let retired = json!({"delivered": null, "epoch": 4, "claimed": null});
    assert_eq!(delivery, retired);
    desk.nothing_left();
    desk.end().await;
}
