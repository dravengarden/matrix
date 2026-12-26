//! Which sessions and which new work the delivery trial lets in. Everything else is
//! refused before anything is taken.
use super::*;
use crate::server::delivery_trial::{Approved, NotInTrial, Route, Trial};

const NEXT: &str = "sess-2";
const THIRD: &str = "sess-3";
const TEXT: &str = "the command is over";

fn refused<T>(result: Result<T>) -> &'static str {
    match result {
        Ok(_) => panic!("it was let in"),
        Err(error) => error.downcast_ref::<NotInTrial>().expect("a reason").0,
    }
}

const fn prompt<'a>(cmid: &'a str, text: &'a str, content: &'a [Value]) -> Route<'a> {
    Route::OwnerPrompt {
        cmid,
        text,
        content,
    }
}

impl Desk {
    /// Idle sessions, as a person would name them.
    async fn idle() -> Self {
        let desk = Self::new(Seed::default()).await;
        for id in [NEXT, THIRD] {
            desk.create(id, "codex").await;
            desk.setting_of(id, "transcript_ledger:session:", &json!("moved"))
                .await;
            desk.hub.keep_output_in_ledger(id);
            desk.hub.learn_durable_output(id, []);
        }
        let workers = [S, NEXT, THIRD].map(|id| worker(id, "running"));
        let runtime = RemoteRuntime::for_test(desk.hub.clone(), workers.to_vec());
        desk.router.install("local".into(), runtime);
        desk
    }

    async fn plan(&self, sessions: &[&str]) -> Vec<Approved> {
        let mut plan = Vec::new();
        for id in sessions {
            let stored = self.main_of(id).await;
            plan.push(Approved {
                session: (*id).to_owned(),
                born_at_ms: stored.columns["created_at_ms"].as_i64().unwrap(),
            });
        }
        plan
    }

    async fn approve(&self, plan: Vec<Approved>) -> Result<Trial> {
        let trial = Trial::closed();
        let sides = (self.host.ledger(), &self.hub, &self.store);
        trial.approve(sides, plan).await?;
        Ok(trial)
    }

    async fn approved(&self, sessions: &[&str]) -> Trial {
        self.approve(self.plan(sessions).await).await.unwrap()
    }

    fn at_actors(&self) -> Vec<String> {
        let owned = self.host.ledger().read(rows::owned).unwrap();
        owned.into_iter().map(|(id, _)| id).collect()
    }

    /// The owner typed it, and the way of the clients looked at it.
    async fn typed(&self, trial: &Trial, id: &str, cmid: &str) -> Result<()> {
        let route = prompt(cmid, "hello", &[]);
        let sides = (&self.hub, &self.store);
        let _allowed = trial.allow_prompt(sides, id, route).await?;
        trial.may_enter(id, route).map_err(anyhow::Error::new)
    }
}

#[tokio::test]
async fn delivery_a4_guard_is_closed_until_somebody_approves_a_plan() {
    let desk = Desk::idle().await;
    let trial = Trial::closed();
    let error = desk.moves().to_actor_in_trial(S, &trial).await.unwrap_err();
    assert_eq!(reasons(&error), ["no session is approved"]);
    for route in [
        prompt("a", "hello", &[]),
        Route::CommandLease { command: "c" },
        Route::Other("wakeup"),
    ] {
        assert!(trial.may_enter(S, route).is_err());
    }
    assert!(trial.allow_notice(&desk.store, S, "c").await.is_err());
    assert!(desk.at_actors().is_empty());
    // The Hub goes on as before.
    assert!(desk.submit("a").admitted());
    desk.end().await;
}

/// The named ones, in their order, one at a time, and each only once.
#[tokio::test]
async fn delivery_a4_guard_moves_two_named_sessions_one_after_the_other() {
    let mut desk = Desk::idle().await;
    let trial = desk.approved(&[S, NEXT]).await;
    for (id, reason) in [
        (NEXT, "this is not the next session"),
        (THIRD, "this is not the next session"),
        ("sess-unknown", "this is not the next session"),
    ] {
        let error = desk.moves().to_actor_in_trial(id, &trial).await;
        assert_eq!(reasons(&error.unwrap_err()), [reason]);
    }
    let moves = desk.moves();
    let (first, twice) = tokio::join!(
        moves.to_actor_in_trial(S, &trial),
        moves.to_actor_in_trial(S, &trial)
    );
    first.unwrap();
    assert_eq!(reasons(&twice.unwrap_err()), ["one session at a time"]);
    for id in [S, NEXT, THIRD] {
        let error = desk.moves().to_actor_in_trial(id, &trial).await;
        assert_eq!(reasons(&error.unwrap_err()), ["one session at a time"]);
    }
    assert_eq!(desk.at_actors(), [S]);
    desk.typed(&trial, S, "a").await.unwrap();
    assert!(desk.typed(&trial, NEXT, "a").await.is_err());

    desk.moves().to_hub_in_trial(S, &trial).await.unwrap();
    assert!(desk.typed(&trial, S, "b").await.is_err());
    let again = desk.moves().to_actor_in_trial(S, &trial).await;
    assert_eq!(
        reasons(&again.unwrap_err()),
        ["this is not the next session"]
    );
    desk.moves().to_actor_in_trial(NEXT, &trial).await.unwrap();
    assert_eq!(desk.at_actors(), [NEXT]);
    desk.moves().to_hub_in_trial(NEXT, &trial).await.unwrap();
    for id in [S, NEXT, THIRD] {
        assert!(desk.moves().to_actor_in_trial(id, &trial).await.is_err());
    }
    assert!(desk.at_actors().is_empty());
    desk.nothing_left();
    desk.end().await;
}

#[tokio::test]
async fn delivery_a4_guard_takes_no_other_plan() {
    let desk = Desk::idle().await;
    desk.create("claude", "claude-code").await;
    desk.create("variant", "codex-deepseek").await;
    let plan = desk.plan(&[S, NEXT, THIRD]).await;
    let one = "a plan names one or two different sessions";
    assert_eq!(refused(desk.approve(Vec::new()).await), one);
    assert_eq!(refused(desk.approve(plan.clone()).await), one);
    let twice = vec![plan[0].clone(), plan[0].clone()];
    assert_eq!(refused(desk.approve(twice).await), one);
    let other = Approved {
        born_at_ms: plan[0].born_at_ms + 1,
        ..plan[0].clone()
    };
    let error = desk.approve(vec![other]).await;
    assert_eq!(refused(error), "another session under the same ID");
    for id in ["claude", "variant"] {
        let error = desk.approve(desk.plan(&[id]).await).await;
        assert_eq!(refused(error), "only Codex, now and ever");
    }
    let named = "only the default account, now and ever";
    let old = "INSERT INTO session_agents(session_id,agent_no,state,provider,
             provider_account_id,provider_version,provider_generation_digest,
             config_preferences,created_at_ms)
         VALUES('sess-2',7,'retired','codex','1b4e28ba-2fa1-11d2-883f-0016d3cca427','','','{}',1)";
    desk.sql(old).await;
    let error = desk.approve(desk.plan(&[NEXT]).await).await;
    assert_eq!(refused(error), named);
    desk.sql("DELETE FROM session_agents WHERE session_id='sess-3'")
        .await;
    let error = desk.approve(desk.plan(&[THIRD]).await).await;
    assert_eq!(refused(error), named, "nobody knows its accounts");
    // A second plan does not replace the first.
    let trial = desk.approved(&[S]).await;
    let sides = (desk.host.ledger(), &desk.hub, &desk.store);
    let again = trial.approve(sides, desk.plan(&[S]).await).await;
    assert_eq!(refused(again), "there was a plan before");
    desk.end().await;
}

/// The next process begins closed. Only the same sessions can be approved again.
#[tokio::test]
async fn delivery_a4_guard_begins_closed_after_a_restart() {
    let desk = Desk::idle().await;
    let trial = desk.approved(&[S, NEXT]).await;
    desk.moves().to_actor_in_trial(S, &trial).await.unwrap();
    drop(trial);

    let next = Trial::closed();
    assert!(desk.typed(&next, S, "a").await.is_err());
    let another = desk.approve(desk.plan(&[NEXT, THIRD]).await).await;
    assert_eq!(refused(another), "another session had an actor");
    let same = desk.approved(&[S, NEXT]).await;
    desk.typed(&same, S, "a").await.unwrap();
    // The way back needs no plan.
    desk.moves().to_hub_in_trial(S, &next).await.unwrap();
    let later = desk.approved(&[S, NEXT]).await;
    assert!(desk.moves().to_actor_in_trial(S, &later).await.is_err());
    desk.moves().to_actor_in_trial(NEXT, &later).await.unwrap();
    // After its end nothing enters, and the session can still go back.
    later.end("a person ended it");
    assert!(desk.typed(&later, NEXT, "a").await.is_err());
    desk.moves().to_hub_in_trial(NEXT, &later).await.unwrap();
    assert!(desk.at_actors().is_empty());
    desk.end().await;
}

/// Something in the session, or somebody else with a part in it.
#[tokio::test]
async fn delivery_a4_guard_moves_only_an_idle_session() {
    let queue = Seed {
        queue: vec![row("q", Some("q"))],
        ..Seed::default()
    };
    let drafts = Seed {
        drafts: vec![draft("d", None)],
        ..Seed::default()
    };
    let paused = Seed {
        settings: vec![(keys::SESSION_QUEUE_PAUSED_PREFIX, json!(true))],
        ..Seed::default()
    };
    for seed in [queue, drafts, paused] {
        let desk = Desk::new(seed).await;
        let trial = desk.approved(&[S]).await;
        assert!(desk.moves().to_actor_in_trial(S, &trial).await.is_err());
        assert_eq!(desk.owned(), None);
        desk.end().await;
    }
    for change in [
        "UPDATE sessions SET status='crashed'",
        "UPDATE sessions SET trashed_at_ms=5",
        "UPDATE sessions SET execution_binding='{}'",
        "UPDATE sessions SET provider_account_id='1b4e28ba-2fa1-11d2-883f-0016d3cca427'",
        "INSERT INTO scheduled_wakeups VALUES('sess-1',4000000000000,'later')",
        "INSERT INTO settings(key,value) VALUES('session_unheard_of:sess-1','1')",
    ] {
        let desk = Desk::idle().await;
        let trial = desk.approved(&[S]).await;
        desk.sql(change).await;
        let error = desk.moves().to_actor_in_trial(S, &trial).await;
        assert!(!reasons(&error.unwrap_err()).is_empty(), "{change}");
        assert_eq!(desk.owned(), None, "{change}");
        assert!(desk.hub.session_leaving(S).unwrap().reasons.is_empty());
        desk.end().await;
    }
}

/// The session changes after the plan of its move and before the commit.
#[tokio::test]
async fn delivery_a4_guard_looks_again_before_the_commit() {
    for (change, back) in [
        (
            "UPDATE session_agents SET provider_account_id='1b4e28ba-2fa1-11d2-883f-0016d3cca427'",
            "UPDATE session_agents SET provider_account_id='default'",
        ),
        (
            "INSERT INTO settings(key,value) VALUES('session_unheard_of:sess-1','1')",
            "DELETE FROM settings WHERE key='session_unheard_of:sess-1'",
        ),
    ] {
        let desk = Desk::idle().await;
        let trial = desk.approved(&[S]).await;
        {
            let moving = trial.begin(S).unwrap();
            let fenced = desk.moves().fence(S).await.unwrap();
            desk.sql(change).await;
            let commit = desk.moves().commit_for(S, &fenced, 1, Some(&moving)).await;
            assert!(!reasons(&commit.unwrap_err()).is_empty(), "{change}");
            assert!(!desk.moves().settle(S).unwrap());
        }
        assert_eq!(desk.owned(), None);
        // The attempt did not use up its place.
        desk.sql(back).await;
        let moving = trial.begin(S).unwrap();
        let fenced = desk.moves().fence(S).await.unwrap();
        // The trial ends between the two.
        trial.end("a person ended it");
        let commit = desk.moves().commit_for(S, &fenced, 1, Some(&moving)).await;
        assert_eq!(reasons(&commit.unwrap_err()), ["the trial has ended"]);
        assert!(!desk.moves().settle(S).unwrap());
        drop(moving);
        desk.end().await;
    }
}

/// Only an empty session goes back. The one that was refused goes later.
#[tokio::test]
async fn delivery_a4_guard_brings_back_only_an_empty_session() {
    let mut desk = Desk::idle().await;
    let trial = desk.approved(&[S, NEXT]).await;
    desk.moves().to_actor_in_trial(S, &trial).await.unwrap();
    desk.give(Rule::Pause { on: true }, None).await.unwrap();
    let new = New {
        id: "a".into(),
        cmid: Some("a".into()),
        kind: Kind::Prompt,
        text: Given::Given,
    };
    let submit = Rule::Submit {
        new,
        origin: Some(Origin::Owner),
        by: Origin::Owner,
        front: false,
        managed: false,
    };
    desk.give(submit, Some("a text")).await.unwrap();
    let error = desk.moves().to_hub_in_trial(S, &trial).await.unwrap_err();
    assert_eq!(reasons(&error), ["queue"]);
    assert_eq!(desk.at_actors(), [S]);
    assert_eq!(desk.state().queue.len(), 1, "its text is where it was");
    // Meanwhile the next one has to wait.
    assert!(desk.moves().to_actor_in_trial(NEXT, &trial).await.is_err());
    desk.give(Rule::ClearQueue, None).await.unwrap();
    desk.moves().to_hub_in_trial(S, &trial).await.unwrap();
    assert!(desk.at_actors().is_empty());
    desk.nothing_left();
    desk.end().await;
}

/// Only a prompt that nobody has seen after its turn goes along, as a draft. For that the
/// trial may be closed or over.
#[tokio::test]
async fn delivery_a4_guard_brings_back_an_unshown_prompt_as_a_draft() {
    for ended in [false, true] {
        let mut desk = Desk::idle().await;
        let mut trial = desk.approved(&[S]).await;
        desk.moves().to_actor_in_trial(S, &trial).await.unwrap();
        assert!(!desk.repeats("p").await);
        if ended {
            trial.end("a person ended it");
        } else {
            trial = Trial::closed();
        }
        let error = desk.moves().to_hub_in_trial(S, &trial).await.unwrap_err();
        assert_eq!(reasons(&error), ["prompt_in_flight"]);
        desk.is_over().await;
        assert!(!desk.repeats("behind").await);
        let error = desk.moves().to_hub_in_trial(S, &trial).await.unwrap_err();
        assert_eq!(reasons(&error), ["queue"]);
        desk.give(Rule::ClearQueue, None).await.unwrap();
        desk.moves().to_hub_in_trial(S, &trial).await.unwrap();
        let drafts = desk.main().await.drafts().unwrap();
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].text, "again");
        assert_eq!(desk.sent(), 1);
        desk.end().await;
    }
}

#[tokio::test]
async fn delivery_a4_guard_lets_in_only_plain_words_of_the_owner() {
    let desk = Desk::idle().await;
    let trial = desk.approved(&[S]).await;
    desk.moves().to_actor_in_trial(S, &trial).await.unwrap();
    let block = [json!({"type": "text", "text": "hello"})];
    desk.typed(&trial, S, "a").await.unwrap();
    let sides = (&desk.hub, &desk.store);
    let whole = prompt("a", "hello", &block);
    let allowed = trial.allow_prompt(sides, S, whole).await.unwrap();
    for (what, session, route) in [
        ("message", S, prompt("b", "hello", &[])),
        ("text", S, prompt("a", "hello!", &[])),
        ("session", NEXT, whole),
    ] {
        assert!(trial.may_enter(session, route).is_err(), "{what}");
    }
    trial.may_enter(S, whole).unwrap();
    assert!(trial.may_enter(S, whole).is_err(), "once");
    // Two that ask for the same: the end of one takes nothing from the other.
    let again = trial.allow_prompt(sides, S, whole).await.unwrap();
    drop(allowed);
    trial.may_enter(S, whole).unwrap();
    drop(again);
    // The actor answered without it, or never.
    drop(trial.allow_prompt(sides, S, whole).await.unwrap());
    assert!(trial.may_enter(S, whole).is_err(), "left over");
    let other = [json!({"type": "text", "text": "something else"})];
    let image = [json!({"type": "image", "data": "x", "mimeType": "image/png"})];
    let extra = [json!({"type": "text", "text": "hello", "annotations": {}})];
    let two = [block[0].clone(), block[0].clone()];
    for route in [
        prompt("", "hello", &[]),
        prompt("bg-command-notice:c", "hello", &[]),
        prompt("call-notice:c", "hello", &[]),
        prompt("__wake__1", "hello", &[]),
        prompt("__sched__1", "hello", &[]),
        prompt("a", " \n", &[]),
        prompt("a", "hello", &other),
        prompt("a", "hello", &image),
        prompt("a", "hello", &extra),
        prompt("a", "hello", &two),
        Route::CommandLease { command: "" },
        Route::Other("widget"),
        Route::Other("wakeup"),
    ] {
        assert!(trial.allow_prompt(sides, S, route).await.is_err());
        assert!(trial.may_enter(S, route).is_err());
    }
    let _held = trial.allow_prompt(sides, S, whole).await.unwrap();
    trial.cleared(S);
    assert!(trial.may_enter(S, whole).is_err(), "cleared");
    let _held = trial.allow_prompt(sides, S, whole).await.unwrap();
    trial.end("a person ended it");
    assert!(trial.may_enter(S, whole).is_err(), "ended");
    let text = format!("{:?}", prompt("a", "a secret", &block));
    assert_eq!(text, "OwnerPrompt", "no words in a log");
    desk.end().await;
}

/// A click goes the same way as typed words, and only its record tells them apart.
#[tokio::test]
async fn delivery_a4_guard_knows_a_click_from_typed_words() {
    use crate::store::session_widgets::{WriteExtras, interactions::StoredInteraction};
    let desk = Desk::idle().await;
    let trial = desk.approved(&[S]).await;
    desk.moves().to_actor_in_trial(S, &trial).await.unwrap();
    let sides = (&desk.hub, &desk.store);
    let allow = async |route| trial.allow_prompt(sides, S, route).await;
    let document = json!({"title": "choose", "root": {"type": "divider"}});
    let write = desk.store.widget_write_now(S).await.unwrap();
    let extras = WriteExtras::default();
    let saved = (desk.store).publish_session_widget(&write, "w", &document, 1, extras);
    saved.await.unwrap();
    let click = StoredInteraction {
        cmid: "click".into(),
        revision: 1,
        node_id: "n".into(),
        group_key: "node:n".into(),
        signature: "seen".into(),
        labels: vec!["Yes".into()],
        message: "Yes".into(),
        created_at_ms: 5,
    };
    let kept = (desk.store).record_widget_interaction(&write, "w", &click);
    assert!(kept.await.unwrap().is_some());
    drop(write);
    let clicked = allow(prompt("click", "Yes", &[])).await;
    assert_eq!(refused(clicked), "a click in a widget");
    // Also when it does not come by the way of the clients at all.
    let unseen = trial.may_enter(S, prompt("click", "Yes", &[]));
    assert!(unseen.is_err());
    drop(allow(prompt("typed", "Yes", &[])).await.unwrap());
    assert_eq!(refused(allow(Route::Other("next")).await), "next");
    desk.end().await;
}

/// How tests of other things move a session: with the limits of the trial, or without.
#[tokio::test]
async fn delivery_a4_guard_has_two_ways_for_other_tests() {
    for (trial, limited) in [
        (Trial::guarded_for_test(), true),
        (Trial::unlimited_for_test(), false),
    ] {
        let mut desk = Desk::new(full()).await;
        desk.moves().to_actor_in_trial(S, &trial).await.unwrap();
        let unseen = trial.may_enter(S, prompt("a", "hello", &[]));
        assert_eq!(unseen.is_err(), limited);
        desk.typed(&trial, S, "a").await.unwrap();
        let widget = trial.may_enter(S, Route::Other("widget"));
        let forged = Route::CommandNotice {
            notice: "bg-command-notice:c",
            text: TEXT,
            clear_generation: Some(0),
            ends: None,
        };
        let forged = trial.may_enter(S, forged);
        assert_eq!((widget.is_err(), forged.is_err()), (limited, limited));
        desk.moves().to_hub_in_trial(S, &trial).await.unwrap();
        desk.nothing_left();
        desk.end().await;
    }
}

/// A notice enters once, and only as it is stored.
#[tokio::test]
async fn delivery_a4_guard_lets_in_a_stored_notice_once() {
    let desk = Desk::idle().await;
    let trial = desk.approved(&[S]).await;
    desk.moves().to_actor_in_trial(S, &trial).await.unwrap();
    let store = &desk.store;
    let missing = trial.allow_notice(store, S, "c").await;
    assert_eq!(refused(missing), "no such command");
    desk.command_is_over("c", TEXT).await;
    let notice = Route::CommandNotice {
        notice: "bg-command-notice:c",
        text: TEXT,
        clear_generation: Some(0),
        ends: Some("c"),
    };
    assert!(trial.may_enter(S, notice).is_err(), "nobody looked it up");
    let _held = trial.allow_notice(store, S, "c").await.unwrap();
    let told = |notice, text, clear_generation, ends| Route::CommandNotice {
        notice,
        text,
        clear_generation,
        ends,
    };
    let id = "bg-command-notice:c";
    for (what, route) in [
        ("id", told("bg-command-notice:d", TEXT, Some(0), None)),
        ("kind", told("call-notice:c", TEXT, Some(0), None)),
        ("text", told(id, "the command is ove", Some(0), None)),
        ("generation", told(id, TEXT, Some(1), None)),
        ("no generation", told(id, TEXT, None, None)),
        ("lease", told(id, TEXT, Some(0), Some("d"))),
    ] {
        assert!(trial.may_enter(S, route).is_err(), "{what}");
    }
    assert!(trial.may_enter(NEXT, notice).is_err());
    trial.may_enter(S, notice).unwrap();
    assert!(trial.may_enter(S, notice).is_err(), "once");

    // Whoever does not know whether it got through asks again.
    drop(trial.allow_notice(store, S, "c").await.unwrap());
    assert!(trial.may_enter(S, notice).is_err(), "left over");
    let _held = trial.allow_notice(store, S, "c").await.unwrap();
    trial.cleared(S);
    assert!(trial.may_enter(S, notice).is_err());
    let _held = trial.allow_notice(store, S, "c").await.unwrap();
    trial.end("a person ended it");
    assert!(trial.may_enter(S, notice).is_err());
    assert!(trial.allow_notice(store, S, "c").await.is_err());
    desk.end().await;
}

#[tokio::test]
async fn delivery_a4_guard_compares_a_notice_with_its_command() {
    for change in [
        "UPDATE background_commands SET state='running'",
        "UPDATE background_commands SET clear_generation=4",
        "UPDATE background_command_notices SET clear_generation=4",
        "UPDATE background_command_notices SET state='consumed', reason='result_read'",
        "UPDATE background_command_notices SET notice_text=''",
        "UPDATE background_command_notices SET parent_session_id='sess-2'",
        "DELETE FROM background_command_notices",
    ] {
        let desk = Desk::idle().await;
        let trial = desk.approved(&[S]).await;
        desk.moves().to_actor_in_trial(S, &trial).await.unwrap();
        desk.command_is_over("c", TEXT).await;
        desk.sql(change).await;
        let allowed = trial.allow_notice(&desk.store, S, "c").await;
        assert!(allowed.is_err(), "{change}");
        desk.end().await;
    }
}

/// The agent or its account changes while the actor has the session.
#[tokio::test]
async fn delivery_a4_guard_ends_when_the_session_is_another_one() {
    for change in [
        "UPDATE sessions SET created_at_ms=created_at_ms+1 WHERE id='sess-1'",
        "UPDATE session_agents SET provider_account_id='1b4e28ba-2fa1-11d2-883f-0016d3cca427'",
        "UPDATE session_agents SET provider='claude-code' WHERE session_id='sess-1'",
    ] {
        let desk = Desk::idle().await;
        let trial = desk.approved(&[S]).await;
        desk.moves().to_actor_in_trial(S, &trial).await.unwrap();
        trial.still_fits(&desk.hub, &desk.store, S).await.unwrap();
        desk.sql(change).await;
        assert!(trial.still_fits(&desk.hub, &desk.store, S).await.is_err());
        let after = trial.may_enter(S, prompt("a", "hello", &[]));
        assert_eq!(after, Err(NotInTrial("the trial has ended")), "{change}");
        desk.end().await;
    }
}
