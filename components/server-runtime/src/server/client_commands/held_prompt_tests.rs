//! A session whose automatic prompts are held, from the client to the effect.
use super::*;
use crate::actor_ledger::{HoldReason, PromptPayer, WriteClass, holds};
use crate::matrix_session_rules::session::{Kind, New, Origin, Text as Given};
use crate::server::{
    session_actor::{Text, queue::Queues},
    session_maintenance::actor_queues::ActorQueues as _,
};

/// Use up what the session may send by itself.
async fn use_up(desk: &Desk) {
    let ledger = desk.host.ledger();
    let enforced = ledger.write(WriteClass::Control, |home| home.enforce_guard());
    enforced.unwrap();
    let account = desk.hub().session_account(ACTOR);
    let payer = PromptPayer::new(format!("session:{ACTOR}"), account);
    let paid = ledger.core::<SessionTables, _>(WriteClass::Control, move |tx| {
        (0..40).try_for_each(|n| tx.pay_prompt(&format!("before{n}"), &payer))
    });
    paid.await.unwrap();
}

fn automatic(id: &str) -> Command {
    let rule = Rule::Submit {
        new: New {
            id: id.to_owned(),
            cmid: Some(id.to_owned()),
            kind: Kind::Prompt,
            text: Given::Given,
        },
        origin: Some(Origin::Automation),
        by: Origin::Automation,
        front: false,
        managed: false,
    };
    let Command::Decide {
        open,
        unread,
        context,
        request,
        again,
        ..
    } = from_the_worker(Rule::HumanTurn)
    else {
        unreachable!()
    };
    let text = Some(Text {
        text: format!("text of {id}"),
        content: Vec::new(),
    });
    Command::Decide {
        rule,
        open,
        unread,
        context,
        text,
        request,
        again,
    }
}

const EFFECTS: &str = "SELECT count(*) FROM effects";

#[tokio::test]
async fn only_a_person_gets_through_until_the_owner_releases() {
    let mut desk = Desk::new("codex").await;
    use_up(&desk).await;
    desk.tell(&automatic("a")).await;
    desk.drain().await;
    assert_eq!(desk.scalar(EFFECTS), 0);
    let queues = Queues::new(Arc::clone(&desk.host), SCOPE.to_owned(), desk.hub().clone());
    let head = |heads: crate::server::session_maintenance::actor_queues::Heads| {
        let head = heads.get(ACTOR).unwrap().as_ref().unwrap();
        (head.by_itself, head.after_wait)
    };
    assert_eq!(head(queues.heads().await.unwrap()), (false, false));

    // The client's command has the lane of a person, which nothing else can use up.
    let lane = "SELECT count(*) FROM guard_balances WHERE source='person'";
    assert_eq!(desk.scalar(lane), 0);
    assert!(desk.ask(ACTOR, &submit("mine")).await);
    assert_eq!(desk.scalar(EFFECTS), 1);
    assert_eq!(desk.scalar(lane), 1);
    let sent = desk.state().sent.unwrap();
    assert_eq!(sent.item.cmid.as_deref(), Some("mine"));
    let paid = "SELECT count(*) FROM guard_prompts WHERE effect NOT LIKE 'before%'";
    assert_eq!(desk.scalar(paid), 0, "a person pays nothing");
    // Its end frees the place, and the other still waits.
    let epoch = sent.epoch;
    let from_seq = None;
    desk.worker(Rule::Delivered { epoch, from_seq }).await;
    desk.worker(Rule::Over { epoch: Some(epoch) }).await;
    assert_eq!((desk.scalar(EFFECTS), desk.state().sent), (1, None));

    let held = desk.host.held().unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].0.reason, HoldReason::Prompts);
    assert!(desk.host.release_hold(held[0].0.id).unwrap());
    assert!(desk.host.ledger().read(holds).unwrap().is_empty());
    assert!(
        head(queues.heads().await.unwrap()).0,
        "it goes on by itself"
    );
    desk.drain().await;
    assert_eq!(desk.scalar(EFFECTS), 2);
    assert_eq!(desk.scalar(paid), 1);

    // Only the sender knows whether a worker was asked for, so this stays paid.
    let used = "SELECT count(*) FROM guard_balances
        WHERE source='prompts' AND actor LIKE 'session:%' AND used>0";
    assert_eq!(desk.scalar(used), 1);
    let returned = Rule::Returned {
        epoch: desk.state().sent.unwrap().epoch,
        keeps_request: false,
        passes: false,
        reason: None,
    };
    desk.worker(returned).await;
    assert_eq!((desk.scalar(paid), desk.scalar(used)), (0, 1));
    desk.host.shutdown().await.unwrap();
}
