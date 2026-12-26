//! A session whose automatic prompts are held, from the client to the effect.
use super::*;
use crate::actor_ledger::{HoldReason, PromptPayer, WriteClass, holds};
use crate::matrix_session_rules::queue::Drain;
use crate::matrix_session_rules::session::{Kind, New, Origin, Text as Given};
use crate::prompt_origin::RequestCaller;
use crate::server::{
    AuthenticatedProductRequest, send_delivery,
    session_actor::{Text, queue::Queues},
    session_maintenance::actor_queues::{ActorDrain, ActorQueues as _},
};
use axum::{
    Extension, Json,
    extract::{Path, State},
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

/// The last prompt left half a minute ago.
async fn later(desk: &Desk) {
    let ledger = desk.host.ledger();
    let sql = "UPDATE guard_balances SET at_ms=at_ms-30000 WHERE source IN ('prompts','left')";
    let passed =
        ledger.core::<SessionTables, _>(WriteClass::Control, move |tx| Ok(tx.execute(sql, [])?));
    passed.await.unwrap();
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
    desk.shows("mine").await;
    desk.worker(Rule::Over { epoch: Some(epoch) }).await;
    assert_eq!((desk.scalar(EFFECTS), desk.state().sent), (1, None));

    let held = desk.host.held().unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].0.reason, HoldReason::Prompts);
    // The operator only sees it.
    let id = held[0].0.id;
    let refused = desk.host.release_hold(id).unwrap_err();
    assert!(refused.is::<crate::actor_ledger::OwnerReleases>());
    let payer = PromptPayer::new(
        format!("session:{ACTOR}"),
        desk.hub().session_account(ACTOR),
    );
    desk.host.release_prompts(payer, vec![id]).unwrap();
    assert!(desk.host.ledger().read(holds).unwrap().is_empty());
    assert!(!head(queues.heads().await.unwrap()).0, "not at once");
    later(&desk).await;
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

/// Maintenance hears of the prompt that really leaves, which is not the first one, and
/// whether anything left.
#[tokio::test]
async fn a_person_behind_a_held_prompt_is_offered_and_the_order_stays() {
    let mut desk = Desk::new("codex").await;
    assert!(desk.ask(ACTOR, &submit("runs")).await);
    desk.tell(&automatic("a")).await;
    assert!(desk.ask(ACTOR, &submit("mine")).await);
    use_up(&desk).await;
    let epoch = desk.state().sent.unwrap().epoch;
    let from_seq = None;
    desk.worker(Rule::Delivered { epoch, from_seq }).await;
    desk.shows("runs").await;
    // Nothing can leave at the end of the turn.
    let mut over = from_the_worker(Rule::Over { epoch: Some(epoch) });
    if let Command::Decide { open, .. } = &mut over {
        *open = false;
    }
    desk.tell(&over).await;
    let waits = desk.state();
    let cmids: Vec<_> = (waits.queue.iter())
        .map(|item| item.cmid.as_deref().unwrap())
        .collect();
    assert_eq!((cmids, waits.sent), (vec!["a", "mine"], None));

    let queues = Queues::new(Arc::clone(&desk.host), SCOPE.to_owned(), desk.hub().clone());
    let mut heads = queues.heads().await.unwrap();
    let head = heads.remove(ACTOR).unwrap().unwrap();
    assert!(head.by_itself && head.prompts_held_mark.is_some());
    // Another hold beside it, or in its place, is news for every client.
    let mark = head.prompts_held_mark;
    let hold = |sql: &'static str| {
        let hold = move |home: &mut crate::actor_ledger::HomeWriter| {
            home.core::<SessionTables, _>(|tx| Ok(tx.execute(sql, [])?))
        };
        desk.host.ledger().write(WriteClass::Control, hold).unwrap();
    };
    let mut marks = vec![mark];
    for sql in [
        "INSERT INTO guard_holds(actor,source,reason,points,held_at_ms,until_ms,enforced)
         SELECT account,'prompts','prompts',0,9000000000000,NULL,1 FROM guard_prompts LIMIT 1",
        "DELETE FROM guard_holds WHERE actor LIKE 'session:%'",
    ] {
        hold(sql);
        let head = queues.heads().await.unwrap().remove(ACTOR).unwrap();
        marks.push(head.unwrap().prompts_held_mark);
    }
    assert!(marks.iter().all(Option::is_some), "{marks:?}");
    assert!(marks[0] != marks[1] && marks[1] != marks[2] && marks[0] != marks[2]);

    let offer = |row: &str| ActorDrain {
        session: ACTOR.to_owned(),
        row: row.to_owned(),
        by: Drain::Automatic,
        revive: false,
    };
    let (held, mine) = (&waits.queue[0].id, &waits.queue[1].id);
    assert_eq!(&head.row, mine);
    assert!(!queues.go_on(offer(held)).await.unwrap());
    assert!(queues.go_on(offer(mine)).await.unwrap());
    assert_eq!(
        desk.state().sent.unwrap().item.cmid.as_deref(),
        Some("mine")
    );
    assert_eq!(&desk.state().queue[0].id, held);
    desk.host.shutdown().await.unwrap();
}

/// Maintenance decided about a notice before the Machine refused it. The actor judges the
/// late command by what is there now.
#[tokio::test]
async fn a_late_command_of_maintenance_sends_no_refused_notice() {
    let mut desk = Desk::new("codex").await;
    let mut notice = automatic("call-notice:n");
    if let Command::Decide {
        rule: Rule::Submit { new, .. },
        ..
    } = &mut notice
    {
        new.kind = Kind::Notice;
    }
    desk.tell(&from_the_worker(Rule::Pause { on: true })).await;
    desk.tell(&notice).await;
    let mut resume = from_the_worker(Rule::Pause { on: false });
    if let Command::Decide { open, .. } = &mut resume {
        *open = false;
    }
    desk.tell(&resume).await;
    let queues = Queues::new(Arc::clone(&desk.host), SCOPE.to_owned(), desk.hub().clone());
    let head = queues.heads().await.unwrap().remove(ACTOR).unwrap();
    let head = head.unwrap();
    assert!(head.by_itself && !head.refused);
    let late = head.drain(ACTOR, false);
    let also_late = head.drain(ACTOR, true);

    assert!(queues.go_on(late.clone()).await.unwrap());
    let returned = Rule::Returned {
        epoch: desk.state().sent.unwrap().epoch,
        keeps_request: false,
        passes: false,
        reason: None,
    };
    desk.worker(returned).await;
    assert_eq!(desk.state().queue[0].id, late.row);
    for late in [late, also_late] {
        assert!(!queues.go_on(late).await.unwrap());
    }
    assert_eq!(desk.scalar(EFFECTS), 1);
    // Maintenance sees the same rule, and only the slow retry offers it.
    let head = queues.heads().await.unwrap().remove(ACTOR).unwrap();
    let head = head.unwrap();
    assert!(head.refused && head.by_wake && !head.by_itself && !head.after_wait);
    assert!(queues.go_on(head.drain(ACTOR, false)).await.unwrap());
    assert_eq!(desk.scalar(EFFECTS), 2);
    desk.host.shutdown().await.unwrap();
}

/// Who asks, with what they show.
fn asks(caller: RequestCaller, user: &str, login: Option<&str>) -> AuthenticatedProductRequest {
    AuthenticatedProductRequest {
        principal: ProductPrincipal {
            user_id: user.into(),
            username: "someone".into(),
            role: crate::admin::AdminRole::Owner,
        },
        caller,
        cookie_session: login.map(|class| crate::store::ProductUserSession {
            token_hash: "hash".into(),
            session_id: "login".into(),
            user_id: user.into(),
            client_kind: "browser".into(),
            principal_class: class.into(),
            created_at_ms: 1,
            expires_at_ms: i64::MAX,
            last_seen_at_ms: 1,
            user_agent: None,
            passkey_verified_at_ms: None,
            primary_authenticated_at_ms: 1,
            primary_auth_method: None,
            revoked_at_ms: None,
            revoke_reason: None,
            auth_provider_id: None,
            auth_issuer: None,
            auth_subject: None,
            auth_sid: None,
            id_token_ciphertext: None,
        }),
        device_identity: None,
        permissions: None,
    }
}

async fn press(desk: &Desk, who: &AuthenticatedProductRequest, holds: &[i64]) -> u16 {
    let body = json!({"automatic_prompts": holds});
    let answer = send_delivery::release(
        State(Arc::clone(&desk.fixture.state)),
        Extension(who.clone()),
        Path(ACTOR.into()),
        Json(serde_json::from_value(body).unwrap()),
    );
    answer.await.status().as_u16()
}

async fn seen(desk: &Desk) -> Value {
    let state = State(Arc::clone(&desk.fixture.state));
    let answer = send_delivery::options(state, Path(ACTOR.into())).await;
    let body = axum::body::to_bytes(answer.into_body(), usize::MAX).await;
    let options: Value = serde_json::from_slice(&body.unwrap()).unwrap();
    options["automatic_prompts"].clone()
}

#[tokio::test]
async fn only_the_signed_in_owner_lets_the_prompts_go_on() {
    let desk = Desk::new("codex").await;
    assert_eq!(seen(&desk).await, Value::Null);
    use_up(&desk).await;
    let hold = desk.host.held().unwrap().pop().unwrap().0;
    let shown = json!({
        "holds": [{"id": hold.id, "since_ms": hold.held_at_ms, "account": false}],
        "claude": false,
    });
    assert_eq!(seen(&desk).await, shown);

    let owner = desk.principal.user_id.clone();
    let person = || RequestCaller::Person;
    let mut program = asks(person(), &owner, Some("human"));
    program.device_identity = Some(crate::client_auth::DeviceAccessIdentity {
        device_id: "device".into(),
        user_id: owner.clone(),
        principal_class: "automation".into(),
        client_kind: "cli".into(),
        scopes: vec![],
    });
    let nobody = [
        ("an agent", asks(RequestCaller::agent(HUB), &owner, None)),
        (
            "itself",
            asks(RequestCaller::agent(ACTOR), &owner, Some("human")),
        ),
        (
            "an automation",
            asks(RequestCaller::Automation, &owner, Some("human")),
        ),
        (
            "Matrix",
            asks(RequestCaller::cowboy("schedule"), &owner, Some("human")),
        ),
        ("a token of a person", asks(person(), &owner, None)),
        (
            "a login of a program",
            asks(person(), &owner, Some("automation")),
        ),
        ("a device of a program", program),
        ("another person", asks(person(), "another", Some("human"))),
    ];
    for (who, asks) in &nobody {
        assert_eq!(press(&desk, asks, &[hold.id]).await, 403, "{who}");
        assert_eq!(seen(&desk).await, shown, "{who}");
    }

    let owner = asks(person(), &owner, Some("human"));
    for _ in 0..2 {
        assert_eq!(press(&desk, &owner, &[hold.id]).await, 204);
        assert_eq!(seen(&desk).await, Value::Null);
    }
    // A late second press ends no hold that came after it.
    use_up_again(&desk).await;
    let next = seen(&desk).await;
    assert_ne!(next["holds"][0]["id"], hold.id);
    assert_eq!(press(&desk, &owner, &[hold.id]).await, 204);
    assert_eq!(seen(&desk).await, next);
    desk.host.shutdown().await.unwrap();
}

async fn use_up_again(desk: &Desk) {
    let ledger = desk.host.ledger();
    let forget = ledger.core::<SessionTables, _>(WriteClass::Control, |tx| {
        tx.execute("DELETE FROM guard_balances", [])?;
        tx.execute("DELETE FROM guard_prompts", [])?;
        Ok(())
    });
    forget.await.unwrap();
    use_up(desk).await;
}

/// Nobody knows whether it arrived, so it is not sent again.
#[tokio::test]
async fn a_release_sends_no_uncertain_prompt_again() {
    let mut desk = Desk::new("codex").await;
    use_up(&desk).await;
    desk.tell(&automatic("a")).await;
    assert!(desk.ask(ACTOR, &submit("mine")).await);
    let epoch = desk.state().sent.unwrap().epoch;
    desk.worker(Rule::Unconfirmed { epoch }).await;
    let hold = desk.host.held().unwrap().pop().unwrap().0;
    let owner = asks(
        RequestCaller::Person,
        &desk.principal.user_id,
        Some("human"),
    );
    assert_eq!(press(&desk, &owner, &[hold.id]).await, 204);
    for _ in 0..3 {
        later(&desk).await;
        desk.drain().await;
    }
    let again = "SELECT count(*) FROM effects WHERE CAST(payload AS TEXT) LIKE '%\"mine\"%'";
    assert_eq!(desk.scalar(again), 1);
    desk.host.shutdown().await.unwrap();
}
