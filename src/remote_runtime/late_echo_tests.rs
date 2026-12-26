//! The echo of a prompt that nobody expected any more, and the draft of its text.
use serde_json::json;

use super::{RemoteRuntime, RuntimeEvent, notice_recovery::project_worker_outcome};
use crate::core::{Hub, LostHandoff, SessionOrigin};
use crate::{prompt_origin::DeliveryOrigin, store::InFlightPromptOp};

const S: &str = "s";
const TEXT: &str = "do it";

fn hub() -> Hub {
    let hub = Hub::new();
    let (provider, cwd) = ("claude-code".into(), "/tmp".into());
    hub.create_local_session(
        S.into(),
        provider,
        cwd,
        "t".into(),
        SessionOrigin::Api,
        false,
    );
    hub
}

/// A prompt that an earlier process handed over.
fn hand_over(hub: &Hub, cmid: &str) {
    let op = InFlightPromptOp::Upsert {
        command_id: format!("command-{cmid}"),
        prompt: json!({
            "turn_id": format!("turn-{cmid}"),
            "cmid": cmid,
            "content": [{"type": "text", "text": TEXT}],
            "dispatch_boot_id": "earlier",
        }),
        update_pending_queue: false,
    };
    hub.mirror_in_flight_op_memory_only(S, &op);
    let owner = DeliveryOrigin::Owner;
    hub.record_prompt_dispatch(S, cmid.into(), owner.clone(), owner, 1);
}

fn lost(hub: &Hub, cmid: &str) -> LostHandoff {
    let mut all = hub.lost_handoffs().into_iter();
    all.find(|lost| lost.cmid() == cmid).unwrap()
}

fn echo(runtime: &RemoteRuntime, cmid: &str) {
    let content = json!({"type": "text", "text": TEXT});
    let event = RuntimeEvent::Update {
        update: json!({"sessionUpdate": "user_message_chunk", "content": content}),
        cmid: Some(cmid.into()),
    };
    let key = (S.to_owned(), "worker".to_owned());
    let left = project_worker_outcome(&runtime.shared, &key, S, 1, event, None, None);
    assert!(left.is_none());
}

fn drafts(hub: &Hub) -> Vec<String> {
    let (_, drafts) = hub.queue_and_drafts(S, |_| true).unwrap();
    drafts.into_iter().map(|draft| draft.id).collect()
}

/// Two prompts say the same, and the first one is found again after the second
/// has its draft.
#[tokio::test]
async fn an_echo_takes_back_the_draft_of_its_own_prompt_only() {
    let hub = hub();
    let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
    hand_over(&hub, "a");
    hand_over(&hub, "b");
    let (a, again, b) = (lost(&hub, "a"), lost(&hub, "a"), lost(&hub, "b"));
    hub.park_lost_handoff(a);
    let of_a = drafts(&hub);
    hub.park_lost_handoff(b);
    hub.park_lost_handoff(again);
    let both = drafts(&hub);
    assert_eq!((of_a.len(), both.len()), (1, 2));
    echo(&runtime, "a");
    assert_eq!(drafts(&hub), both[1..]);
    echo(&runtime, "b");
    assert_eq!(drafts(&hub), [""; 0]);
}

/// Whichever is first, the prompt is not in the transcript and a draft at once.
#[tokio::test]
async fn a_draft_that_is_made_during_the_echo_does_not_stay() {
    for round in 0..3_000 {
        let hub = hub();
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
        hand_over(&hub, "a");
        let lost = lost(&hub, "a");
        let start = std::sync::Barrier::new(2);
        let tokio = tokio::runtime::Handle::current();
        std::thread::scope(|threads| {
            threads.spawn(|| {
                let _tokio = tokio.enter();
                start.wait();
                hub.park_lost_handoff(lost);
            });
            start.wait();
            for _ in 0..round % 50 {
                std::hint::spin_loop();
            }
            echo(&runtime, "a");
        });
        assert_eq!(drafts(&hub), [""; 0], "round {round}");
    }
}
