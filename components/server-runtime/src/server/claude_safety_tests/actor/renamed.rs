//! A prompt whose message ID belongs to something else leaves under the ID of
//! its attempt. Whoever looks for it after a crash has to find it there.
use super::*;
use crate::{
    core::{ATTEMPT_TAKEN, attempt_cmid, is_attempt_cmid},
    matrix_session_rules::session::Refusal,
    prompt_origin::{DeliveryOrigin, PromptDispatchRecord},
    server::session_actor::{Refused, sought},
};

async fn tried(prompts: &Prompts, request: &EffectRequest) -> anyhow::Result<EffectReply> {
    let place = Arc::new(Semaphore::new(1)).try_acquire_owned();
    let asked = prompts.dispatch_from(copy(request), place.unwrap());
    let asked = tokio::time::timeout(Duration::from_secs(60), asked).await;
    asked.expect("the handler answers")
}

fn assert_taken(tried: anyhow::Result<EffectReply>) {
    let error = tried.expect_err("an attempt that was made before is uncertain");
    assert!(error.to_string().contains(ATTEMPT_TAKEN), "{error}");
}

/// Claude, by the handler itself.
#[tokio::test]
async fn a_taken_message_id_gives_way_to_that_of_the_attempt() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let hub = HubController::start(directory.path(), &machine).await;
    let host = home(directory.path()).await;
    let prompts = handler(&hub, &host);
    for (n, session) in ["stored", "known", "nameless"].into_iter().enumerate() {
        hub.add_session(session).await;
        begin(&host, session).await;
        let mut request = decided(&host, session, "a").await;
        match session {
            "stored" => take(&hub, session, "a").await,
            "known" => {
                let other = DeliveryOrigin::peer("other");
                (hub.hub()).record_prompt_dispatch(session, "a".into(), other.clone(), other, 1);
            }
            _ => request.payload["cmid"] = Value::Null,
        }
        let epoch = request.payload["epoch"].as_u64().unwrap();
        let attempt = attempt_cmid(session, 1, epoch);
        assert!(is_attempt_cmid(&attempt));
        let reply = tried(&prompts, &request).await.unwrap();
        assert_eq!(reply.outcome, EffectOutcome::Applied, "{session}");
        let sent = machine.settled().await;
        assert_eq!(sent.len(), n + 1, "{session}");
        assert_eq!(sent[n].id, attempt, "{session}");
        // The same attempt never leaves again, and gets no third ID.
        assert_taken(tried(&prompts, &request).await);
        assert_eq!(machine.settled().await.len(), n + 1, "{session}");
        assert_eq!(hub.seen(session, "a").0, 0, "queued in the Hub");
    }
    hub.end(End::Release).await;
}

/// Claude: the process ends after the prompt got its new ID, once before the
/// Machine has it and once before it answers. The next process does not send.
#[tokio::test]
async fn a_renamed_claude_prompt_is_not_sent_again_after_a_crash() {
    for written in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let hub = HubController::start(directory.path(), &machine).await;
        let host = home(directory.path()).await;
        hub.add_session("s").await;
        begin(&host, "s").await;
        let request = decided(&host, "s", "a").await;
        take(&hub, "s", "a").await;
        machine.lose_launches(!written);
        machine.set_silent(written);
        let (prompts, first) = (handler(&hub, &host), copy(&request));
        let asking = tokio::spawn(async move { tried(&prompts, &first).await.map(drop) });
        if written {
            assert!(machine.wait_for(1).await, "{}", hub.explain().await);
        } else {
            let asked = async {
                while machine.asked_to_start().is_empty() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            let asked = tokio::time::timeout(Duration::from_secs(60), asked).await;
            asked.expect("the worker is asked for");
        }
        asking.abort();
        let _ = asking.await;
        hub.end(End::Crash).await;
        machine.lose_launches(false);
        machine.set_silent(false);

        let next = HubController::start(directory.path(), &machine).await;
        assert_taken(tried(&handler(&next, &host), &request).await);
        let sent = machine.settled().await;
        assert_eq!(sent.len(), usize::from(written), "sent again");
        let attempt = attempt_cmid("s", 1, 1);
        assert!(sent.iter().all(|sent| sent.id == attempt));
        next.end(End::Release).await;
    }
}

/// Through the lane: after a crash the prompt waits, and "no trace" counts only
/// for somebody who looked for both IDs.
#[tokio::test]
async fn a_search_for_a_renamed_prompt_needs_both_message_ids() {
    for (at, how, left) in [
        (At::Waiting, End::Crash, 0),
        (At::Written, End::Crash, 1),
        (At::Written, End::Release, 1),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let actors = ended_at(directory.path(), &machine, at, how, true).await;
        actors.stage("s", Some(Stage::Unconfirmed)).await;
        let sent = state(&actors.host, "s").sent.unwrap();
        let both = sought("s", 1, &sent);
        let attempt = attempt_cmid("s", 1, sent.epoch);
        assert_eq!(both, ["a", attempt.as_str()]);
        let store = actors.hub.store();
        let noted = store.prompt_dispatch("s", &attempt).await.unwrap();
        assert!(noted.is_some(), "{at:?}: the ID was taken before the send");
        let reached = machine.settled().await;
        assert_eq!(reached.len(), left, "{at:?} {how:?}");
        assert!(reached.iter().all(|sent| sent.id == attempt));

        let epoch = sent.epoch;
        for only in &both {
            let absent = vec![only.clone()];
            let rule = decide(
                Rule::NoTrace {
                    epoch,
                    left_as: absent.clone(),
                    absent,
                },
                None,
            );
            let op = format!("half/{only}");
            let refused = try_give(&actors.host, "s", &op, &rule).await.unwrap_err();
            assert_eq!(refused.downcast_ref(), Some(&Refused(Refusal::NotSought)));
        }
        give(&actors.host, "s", "client/again", &drain()).await;
        assert_eq!(machine.settled().await.len(), left, "sent again");

        let absent = decide(
            Rule::NoTrace {
                epoch,
                left_as: both.clone(),
                absent: both,
            },
            None,
        );
        give(&actors.host, "s", "search", &absent).await;
        let after = state(&actors.host, "s");
        assert_eq!((after.queue.len(), after.drafts.len()), (0, 1));
        assert_eq!(machine.settled().await.len(), left, "sent by the search");
        actors.end(End::Release).await;
    }
}

/// No client can take the ID of an attempt before it is made.
#[tokio::test]
async fn a_client_cannot_give_the_id_of_an_attempt() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = Actors::start(directory.path(), &machine).await;
    actors.add_session("s").await;
    let forged = submit(&attempt_cmid("s", 1, 1));
    let refused = try_give(&actors.host, "s", "client/a", &forged).await;
    let refused = refused.unwrap_err();
    assert_eq!(refused.downcast_ref(), Some(&Refused(Refusal::IdInUse)));
    assert!(machine.settled().await.is_empty());
    actors.end(End::Release).await;
}

/// The message ID belongs to a prompt of another origin.
pub(super) async fn take(hub: &HubController, session: &str, cmid: &str) {
    let record = PromptDispatchRecord {
        session_id: session.into(),
        cmid: cmid.into(),
        origin: DeliveryOrigin::peer("other"),
        trigger: DeliveryOrigin::peer("other"),
        dispatched_at_ms: 1,
        undelivered_retired: false,
        dispatch_seq: 0,
    };
    hub.store().record_prompt_dispatch(&record).await.unwrap();
}
