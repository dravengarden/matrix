//! The Hub knows no hold of the storm guard, so nothing that waits for one goes there.
use super::*;
use crate::{
    actor_ledger::Receipt,
    actor_runtime::Decision,
    server::session_actor::{Reply, inbox, transfers},
};

/// The hand-over as the actor decides it when it has seen no hold.
fn decided(desk: &Desk) -> Decision<Value, Reply> {
    let actor = SessionActor::new(desk.host.cas().clone()).shown_in(desk.hub.clone());
    let known = Known {
        generation: Some(1),
        messages: Vec::new(),
        widget_at: None,
        request: None,
        texts: shown::Texts::new(),
        prompts_held: false,
        brings_hold: false,
        ended: false,
        shown: false,
        left: None,
        work: inbox::Rows::default(),
        transfer: transfers::Known::default(),
    };
    let state = desk
        .host
        .actor_state(&format!("session:{S}"), SCOPE)
        .unwrap();
    let step = Move::Hub {
        state: Box::new(desk.state()),
    };
    actor.moves(S, 1, state, step, &known).unwrap()
}

fn commit(desk: &Desk, decision: Decision<Value, Reply>) -> Result<()> {
    let rows = decision.rows.unwrap();
    let receipt = Receipt {
        id: 1,
        revision: 1,
        replay: false,
    };
    let write = move |home: &mut _| rows(home, &receipt);
    desk.host.ledger().write(WriteClass::Control, write)
}

/// Another session uses up the account after the actor has looked and before its commit.
#[tokio::test]
async fn a_hold_that_comes_before_the_commit_keeps_the_session_with_its_actor() {
    for held in [false, true] {
        let desk = Desk::new(Seed::default()).await;
        desk.moves().to_actor(S).await.unwrap();
        let ledger = desk.host.ledger();
        ledger
            .write(WriteClass::Control, |home| home.enforce_guard())
            .unwrap();
        let decision = decided(&desk);
        if held {
            let actor = SessionActor::new(desk.host.cas().clone()).shown_in(desk.hub.clone());
            let payer = actor.payer(S);
            let used_up = ledger.core::<SessionTables, _>(WriteClass::Control, move |tx| {
                (0..40).try_for_each(|n| tx.pay_prompt(&format!("before{n}"), &payer))
            });
            used_up.await.unwrap();
        }
        let done = commit(&desk, decision);
        let owner = ledger.read(|db| rows::generation(db, S)).unwrap();
        if held {
            assert_eq!(reasons(&done.unwrap_err()), ["automatic_prompts_held"]);
            assert_eq!(owner, Some(1));
            let error = desk.moves().to_hub(S).await.unwrap_err();
            assert_eq!(reasons(&error), ["automatic_prompts_held"]);
        } else {
            done.unwrap();
            assert_eq!(owner, None);
        }
        desk.end().await;
    }
}
