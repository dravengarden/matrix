//! An attempt of an actor's prompt that the agent shows while it is prepared.
use super::*;

const S: &str = "s";
const CMID: &str = "c";
const COMMAND: &str = "command";
const OWNER: DeliveryOrigin = DeliveryOrigin::Owner;

fn hub(of_actor: bool) -> Hub {
    let hub = Hub::new();
    let text = str::to_owned;
    let origin = SessionOrigin::Web;
    hub.create_local_session(
        text(S),
        text("codex"),
        text("/tmp"),
        text("t"),
        origin,
        false,
    );
    hub.set_status(S, Status::Running, None);
    if of_actor {
        hub.show_actor(S, Some(ActorView::default()));
    }
    hub
}

fn begin(hub: &Hub) -> ActorPromptWait {
    let prompt = ActorPrompt {
        text: "text".to_owned(),
        content: Vec::new(),
        cmid: Some(CMID.to_owned()),
        attempt: attempt_cmid(S, 1, 1),
        epoch: 1,
        supervision: None,
        requested: false,
        origin: Some(OWNER),
        trigger: OWNER,
    };
    hub.begin_actor_prompt(S, prompt).unwrap().1
}

/// The dispatcher noted that a prompt of `origin` leaves under the message ID.
fn noted(hub: &Hub, origin: &DeliveryOrigin) {
    let (trigger, now) = (origin.clone(), 1);
    hub.record_prompt_dispatch(S, CMID.to_owned(), origin.clone(), trigger, now);
}

fn echo(hub: &Hub, cmid: &str) {
    let update = serde_json::json!({
        "sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "text"},
    });
    hub.push_tagged_from_worker(S, Event::Update { update }, Some(cmid.to_owned()));
    let of = Of::Message(cmid, None);
    hub.end_actor_prompt(S, of, ActorPromptEnd::Delivered);
}

fn error(hub: &Hub, cmid: &str) -> bool {
    let end = ActorPromptEnd::Returned {
        reason: "refused".to_owned(),
        keeps_request: false,
        passes: false,
    };
    hub.end_actor_prompt(S, Of::Message(cmid, None), end)
}

/// One word decides, whichever comes first, and the slot is free again.
#[test]
fn delivery_a3_stop_ends_an_attempt_that_nothing_carries() {
    let hub = hub(true);
    let mut wait = begin(&hub);
    noted(&hub, &OWNER);
    echo(&hub, CMID);
    assert!(!hub.may_be_carried(S, CMID, COMMAND));
    assert_eq!(wait.end.try_recv(), Ok(ActorPromptEnd::Shown));
    // What the dispatcher says afterwards is no other end, and nothing for the Hub.
    assert!(error(&hub, CMID));
    assert!(hub.is_cmid_already_echoed(S, CMID));
    assert!(hub.takes_actor_prompt(S, Some("next")));

    let hub = self::hub(true);
    let mut wait = begin(&hub);
    noted(&hub, &OWNER);
    assert!(hub.may_be_carried(S, CMID, COMMAND));
    assert_eq!(wait.command().as_deref(), Some(COMMAND));
    echo(&hub, CMID);
    assert_eq!(wait.end.try_recv(), Ok(ActorPromptEnd::Delivered));
    assert!(!hub.takes_actor_prompt(S, Some("next")), "its turn runs");
}

/// The echo came before the attempt began.
#[test]
fn delivery_a3_stop_sees_an_earlier_echo() {
    let hub = hub(true);
    noted(&hub, &OWNER);
    echo(&hub, CMID);
    let mut wait = begin(&hub);
    assert!(!hub.may_be_carried(S, CMID, COMMAND));
    assert_eq!(wait.end.try_recv(), Ok(ActorPromptEnd::Shown));
}

/// Nobody knows whose echo it is. It is not sent a second time then.
#[test]
fn delivery_a3_stop_counts_an_echo_of_unknown_origin() {
    let hub = hub(true);
    let mut wait = begin(&hub);
    echo(&hub, CMID);
    assert_eq!(wait.end.try_recv(), Ok(ActorPromptEnd::Shown));
    assert!(!hub.may_be_carried(S, CMID, COMMAND));
}

/// The Hub's own prompts go on as before, whatever the transcript shows.
#[test]
fn delivery_a3_stop_leaves_the_prompts_of_the_hub_alone() {
    let hub = hub(false);
    noted(&hub, &OWNER);
    echo(&hub, CMID);
    assert!(hub.may_be_carried(S, CMID, COMMAND));
}

/// The message ID belongs to a prompt of somebody else, so its echo says nothing about
/// this one. It leaves under the ID of the attempt, and only that one counts.
#[test]
fn delivery_a3_stop_wants_the_echo_of_this_prompt() {
    let hub = hub(true);
    let other = DeliveryOrigin::controller("schedule".to_owned());
    noted(&hub, &other);
    let mut wait = begin(&hub);
    echo(&hub, CMID);
    assert!(wait.end.try_recv().is_err(), "it is another prompt");
    let own = hub.rename_dispatch(S, CMID, "new".to_owned()).unwrap();
    assert_eq!(own, attempt_cmid(S, 1, 1));
    assert!(hub.may_be_carried(S, &own, COMMAND));

    let hub = self::hub(true);
    noted(&hub, &other);
    let mut wait = begin(&hub);
    let own = hub.rename_dispatch(S, CMID, "new".to_owned()).unwrap();
    echo(&hub, &own);
    assert!(!hub.may_be_carried(S, &own, COMMAND));
    assert_eq!(wait.end.try_recv(), Ok(ActorPromptEnd::Shown));
}
