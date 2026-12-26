//! The agent of a session changes while its automatic prompts wait for the owner. The new
//! session has balances of its own, and must not send them all the same.
use super::beginnings::{can_create, switch};
use super::changes::{chosen, first, sends};
use super::*;
use crate::actor_ledger::{PromptPayer, WriteClass, prompt_holds};
use crate::session_rows::SessionTables;

#[test]
fn held_prompts_wait_for_the_owner_in_the_new_session_as_well() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, false));
    process(async {
        let controller = runs(dir, &machine).await;
        shifts(&controller, dir, "home").await;
        can_create(&controller, true).await;
        switch(&controller, dir, true).await;
        chosen(&controller, 1).await;
        let host = controller.served.as_ref().unwrap().home.runtime().unwrap();
        let payer = |id: &str| {
            let account = controller.hub().session_account(id);
            PromptPayer::new(format!("session:{id}"), account)
        };
        let ledger = host.ledger();
        let old = payer(MOVED);
        ledger
            .write(WriteClass::Control, |home| home.enforce_guard())
            .unwrap();
        let used_up = ledger.core::<SessionTables, _>(WriteClass::Control, move |tx| {
            (0..40).try_for_each(|n| tx.pay_prompt(&format!("before{n}"), &old))
        });
        used_up.await.unwrap();
        let text = ("automatic".to_owned(), Vec::new());
        let given = submit(
            controller.state(),
            &RequestCaller::Automation,
            MOVED,
            text,
            Some("automatic".to_owned()),
            Place::Back,
        );
        assert_eq!(given.await, Admission::Accepted);

        let receipt = sends(&controller, "op", json!({})).await;
        assert_eq!(receipt["state"], "accepted", "{receipt}");
        let id = receipt["session_id"].as_str().unwrap();
        assert!(controller.hub().is_actor_session(id));
        until("the message arrives", async || first(&machine) == 1).await;
        let new = payer(id);
        let holds = || ledger.read(|db| prompt_holds(db, &new)).unwrap();
        let own = |id: &str| holds().iter().any(|it| it.actor == format!("session:{id}"));
        assert!(own(id), "{:?}", holds());
        machine.finish(id);
        taken(&machine, id).await;
        nothing_leaves(&machine, 1).await;
        assert_eq!(items_of(&controller, id)[0], ["automatic"]);

        let ids = holds().iter().map(|hold| hold.id).collect();
        host.release_prompts(payer(id), ids).unwrap();
        let sql = "UPDATE guard_balances SET at_ms=at_ms-30000 WHERE source IN ('prompts','left')";
        let later = ledger
            .core::<SessionTables, _>(WriteClass::Control, move |tx| Ok(tx.execute(sql, [])?));
        later.await.unwrap();
        assert!(machine.wait_for(2).await, "{}", controller.explain().await);
        nothing_leaves(&machine, 2).await;
        controller.end(End::Release).await;
    });
    gone(dir);
}
