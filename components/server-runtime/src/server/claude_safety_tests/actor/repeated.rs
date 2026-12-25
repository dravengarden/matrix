//! Claude, by the handler itself: a second offer of one prompt. The lane never makes one,
//! and the handler does not rely on that.
use super::{notices::told, *};
use crate::{actor_ledger::WriteClass, core::ATTEMPT_TAKEN};

const NOTICE: &str = "call-notice:n";

async fn first(host: &Host, id: &str) -> EffectRequest {
    if id == NOTICE {
        told(host, "s", NOTICE).await
    } else {
        decided(host, "s", id).await
    }
}

fn assert_taken(asked: anyhow::Result<EffectReply>, case: &str) {
    let error = asked.expect_err(case).to_string();
    assert!(error.contains(ATTEMPT_TAKEN), "{case}: {error}");
}

/// The agent may have it, and nobody has told the actor. Whoever offers it again, in this
/// process or in the next one, sends nothing.
#[tokio::test]
async fn a_prompt_that_may_have_left_is_not_written_for_a_second_offer() {
    for id in ["a", NOTICE] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let hub = HubController::start(directory.path(), &machine).await;
        let host = home(directory.path()).await;
        hub.add_session("s").await;
        begin(&host, "s").await;
        let request = first(&host, id).await;
        machine.refuse_prompts(Some("delivery_ambiguous: the worker changed"));
        let prompts = handler(&hub, &host);
        assert!(try_ask(&prompts, copy(&request)).await.is_err());
        machine.refuse_prompts(None);
        assert_taken(try_ask(&prompts, copy(&request)).await, "the same process");
        assert_eq!(machine.settled().await.len(), 1, "{id}");
        drop(prompts);
        hub.end(End::Crash).await;

        let next = HubController::start(directory.path(), &machine).await;
        let prompts = handler(&next, &host);
        assert_taken(try_ask(&prompts, request).await, "the next process");
        assert_eq!(machine.settled().await.len(), 1, "{id}");
        drop(prompts);
        next.end(End::Release).await;
    }
}

/// The Machine proves that no agent has it. The actor decides anew, and that attempt
/// leaves under the same message ID, once.
#[tokio::test]
async fn a_new_attempt_after_a_proven_refusal_leaves() {
    for id in ["a", NOTICE] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let hub = HubController::start(directory.path(), &machine).await;
        let host = home(directory.path()).await;
        hub.add_session("s").await;
        begin(&host, "s").await;
        let request = first(&host, id).await;
        let by = serde_json::from_value(request.payload["by"].clone()).unwrap();
        machine.refuse_prompts(Some("the worker takes no prompt"));
        let prompts = handler(&hub, &host);
        let reply = ask(&prompts, request).await;
        assert_eq!(reply.outcome, EffectOutcome::NotApplied, "{reply:?}");
        assert!(machine.settled().await.is_empty());
        machine.refuse_prompts(None);
        let request = again(&host, "s", by).await;
        let reply = ask(&prompts, copy(&request)).await;
        assert_eq!(reply.outcome, EffectOutcome::Applied, "{reply:?}");
        assert_taken(try_ask(&prompts, request).await, "it left");
        let sent = machine.settled().await;
        assert_eq!(sent.len(), 1, "{id}");
        assert_eq!(sent[0].id, id);
        drop(prompts);
        hub.end(End::Release).await;
    }
}

/// Only the ledger knows of another attempt under the same message ID, and that nobody
/// knows its end. The rules decide no such prompt; if one came all the same, it stays.
#[tokio::test]
async fn another_attempt_that_may_have_left_holds_the_same_message_id() {
    for (stage, leaves) in [("unconfirmed", false), ("returned", true)] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let hub = HubController::start(directory.path(), &machine).await;
        let host = home(directory.path()).await;
        hub.add_session("s").await;
        begin(&host, "s").await;
        let request = first(&host, "a").await;
        let write = host
            .ledger()
            .core::<SessionTables, _>(WriteClass::Control, move |tx| {
                tx.execute(
                    "INSERT INTO core_session_prompts
                 SELECT session_id,generation,epoch+100,item_id,cmid,origin,sender,'other',
                        ?,turn,left_at_ms-1,changed_at_ms
                 FROM core_session_prompts",
                    [stage],
                )?;
                Ok(())
            });
        write.await.unwrap();
        let asked = try_ask(&handler(&hub, &host), request).await;
        if leaves {
            assert_eq!(asked.unwrap().outcome, EffectOutcome::Applied);
        } else {
            assert_taken(asked, stage);
        }
        assert_eq!(
            machine.settled().await.len(),
            usize::from(leaves),
            "{stage}"
        );
        hub.end(End::Release).await;
    }
}
