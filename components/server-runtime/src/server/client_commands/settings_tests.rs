//! Title and options of a session, with both kinds of sessions.
use axum::{
    Extension,
    extract::{Path, State as Given},
    http::StatusCode,
};

use super::*;
use crate::server::config_revert;

const NOT_NOW: &str = "The settings of this session cannot be reached now";

fn rename(title: &str) -> Value {
    json!({"type": "rename_session", "title": title})
}

fn choose(id: &str, value: &Value) -> Value {
    json!({"type": "set_config_option", "config_id": id, "value": value})
}

fn synced(session: &str, id: &str, title: &str) -> Value {
    json!({"type": "sync", "state": "title", "id": id, "name": "rename",
        "args": {"session_id": session, "title": title}})
}

/// What an agent offers, with these values chosen.
fn offered(models: &[&str], model: &str, effort: &str) -> Value {
    let choices =
        |all: &[&str]| -> Vec<_> { all.iter().map(|v| json!({"value": v, "name": v})).collect() };
    json!([
        {"id": "model", "name": "Model", "type": "select", "category": "model",
            "currentValue": model, "options": choices(models)},
        {"id": "effort", "name": "Effort", "type": "select",
            "currentValue": effort, "options": choices(&["low", "high"])},
    ])
}

impl Desk {
    fn title(&self, session: &str) -> String {
        self.hub().session_info(session).unwrap().meta.title
    }

    /// Everything that clients and the next start of the worker see.
    fn settings(&self, session: &str) -> Value {
        let hub = self.hub();
        json!({
            "title": self.title(session),
            "preferences": hub.config_preferences(session),
            "options": hub.config_options(session),
            "back": config_revert::read(hub, session),
        })
    }

    /// The actor has what the Hub shows.
    fn stored(&self) -> bool {
        let settings = self.state().settings;
        settings.title == Some(self.title(ACTOR))
            && settings.preferences == self.hub().config_preferences(ACTOR)
    }

    async fn back(&self, session: &str) -> StatusCode {
        let auth = AuthenticatedProductRequest {
            principal: self.principal.clone(),
            caller: RequestCaller::Person,
            cookie_session: None,
            device_identity: None,
            permissions: None,
        };
        let state = Arc::clone(&self.fixture.state);
        let path = Path(session.to_owned());
        let answer = config_revert::restore(Given(state), Extension(auth), path);
        answer.await.status()
    }

    /// The errors that every client hears.
    fn errors(&mut self) -> Vec<String> {
        let mut all = Vec::new();
        while let Ok(frame) = self.heard.try_recv() {
            if let Outbound::Error { message, .. } = frame.outbound() {
                all.push(message.clone());
            }
        }
        all
    }
}

async fn until(what: &str, done: impl Fn() -> bool) {
    let wait = async {
        while !done() {
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
    };
    let limit = std::time::Duration::from_secs(30);
    let ended = tokio::time::timeout(limit, wait).await;
    ended.unwrap_or_else(|_| panic!("{what}"));
}

#[tokio::test]
async fn random_changes_of_the_settings_do_the_same_for_both_kinds_of_session() {
    let mut corrected = 0;
    for provider in ["codex", "claude-code"] {
        for seed in 1..=12_u64 {
            let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let mut desk = Desk::on("default", provider).await;
            let hub = desk.hub().clone();
            let reports = Reports::new(Arc::clone(&desk.host), SCOPE.into(), hub.clone());
            let (stop, stopped) = tokio::sync::watch::channel(false);
            let reports = tokio::spawn(reports.run(stopped));
            for step in 0..40 {
                let model = ["one", "two", "three"][dice.roll(3)];
                let effort = ["low", "high"][dice.roll(2)];
                let what = dice.roll(8);
                let mut both = Vec::new();
                for session in [HUB, ACTOR] {
                    let before = hub.config_preferences(session);
                    let did = match what {
                        0 => desk.ask(session, &rename(&format!(" n{step} "))).await,
                        1 => desk.ask(session, &rename("  ")).await,
                        2 => {
                            let id = format!("{session}-{step}");
                            let sync = synced(session, &id, &format!("s{step}"));
                            desk.ask(session, &sync).await
                        }
                        3 | 4 => desk.ask(session, &choose("model", &json!(model))).await,
                        5 => desk.ask(session, &choose("effort", &json!(effort))).await,
                        6 => desk.back(session).await == StatusCode::OK,
                        _ => {
                            let some = ["one", "two"];
                            let given = if model == "three" { "one" } else { model };
                            hub.set_config_options(session, offered(&some, given, effort));
                            corrected += usize::from(hub.config_preferences(session) != before);
                            true
                        }
                    };
                    both.push(did);
                }
                let step = format!("{provider}, seed {seed}, step {step}: {what}");
                assert_eq!(both[0], both[1], "{step}");
                until(&step, || desk.stored()).await;
                assert_eq!(desk.settings(HUB), desk.settings(ACTOR), "{step}");
            }
            drop(stop);
            reports.abort();
            desk.host.shutdown().await.unwrap();
        }
    }
    assert!(corrected > 20, "hardly any correction: {corrected}");
}

/// A client repeats a rename that it had no answer to, after another one.
#[tokio::test]
async fn a_repeated_rename_does_not_undo_a_later_one() {
    let mut desk = Desk::new("codex").await;
    assert!(desk.ask("", &synced(ACTOR, "m1", "first")).await);
    assert!(desk.ask("", &synced(ACTOR, "m2", "second")).await);
    let confirmed = |desk: &mut Desk| {
        let mut all = Vec::new();
        let mut title = Value::Null;
        while let Ok(frame) = desk.heard.try_recv() {
            if let Outbound::SyncPatch {
                state,
                confirmed,
                value,
                ..
            } = frame.outbound()
                && state == "title"
            {
                title = value[ACTOR].clone();
                all.extend(confirmed.iter().cloned());
            }
        }
        assert_eq!(title, "second");
        all
    };
    assert_eq!(confirmed(&mut desk), ["m1", "m2"]);
    assert!(desk.ask("", &synced(ACTOR, "m1", "first")).await);
    assert_eq!(confirmed(&mut desk), ["m1"]);
    assert_eq!(desk.title(ACTOR), "second");
    assert!(desk.stored());
    desk.host.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_change_that_is_not_stored_is_shown_nowhere() {
    let mut desk = Desk::on("default", "codex").await;
    assert!(desk.ask(ACTOR, &rename("kept")).await);
    desk.hub()
        .set_config_options(ACTOR, offered(&["one", "two"], "one", "low"));
    let before = desk.settings(ACTOR);
    let sync = synced(ACTOR, "m", "lost");
    for command in [rename("lost"), choose("model", &json!("two")), sync] {
        desk.errors();
        desk.fail(&[Fault::Before, Fault::Before]);
        assert!(!desk.ask(ACTOR, &command).await, "{command}");
        assert!(desk.errors()[0].starts_with(NOT_NOW));
        desk.fail(&[Fault::Before, Fault::Before, Fault::Gone]);
        assert!(!desk.ask(ACTOR, &command).await, "{command}");
        assert!(desk.errors()[0].contains("not known"));
        desk.commands.faults.lock().clear();
        assert_eq!(desk.settings(ACTOR), before, "{command}");
    }
    // Only the word of it was lost.
    desk.fail(&[Fault::After]);
    assert!(desk.ask(ACTOR, &rename("stored")).await);
    assert_eq!(desk.title(ACTOR), "stored");

    // Back keeps what could not be stored.
    desk.ask(ACTOR, &choose("model", &json!("two"))).await;
    desk.hub().set_status(ACTOR, Status::Exited, None);
    desk.fail(&[Fault::Before, Fault::Before]);
    let back = json!(config_revert::read(desk.hub(), ACTOR))["values"].clone();
    assert_eq!(desk.back(ACTOR).await, StatusCode::CONFLICT);
    let kept = json!(config_revert::read(desk.hub(), ACTOR))["values"].clone();
    assert_eq!(kept, back);
    desk.host.shutdown().await.unwrap();
}

/// An option for which the worker starts again.
#[tokio::test]
async fn a_managed_option_waits_for_the_turn_and_is_then_stored() {
    let mut desk = Desk::on("default", "codex-deepseek").await;
    let more = choose("deepseek_context", &json!("830k"));
    let value = |desk: &Desk| {
        let all = desk.hub().config_preferences(ACTOR).unwrap();
        all["deepseek_context"].clone()
    };
    let before = desk.settings(ACTOR);
    assert_eq!(value(&desk), json!("680k"));
    (desk.hub()).set_status(ACTOR, Status::Busy, None);
    assert!(!desk.ask(ACTOR, &more).await);
    // The Hub has not heard of the turn yet.
    (desk.hub()).set_status(ACTOR, Status::Running, None);
    let busy = Rule::StatusChanged {
        to: RuleStatus::Busy,
        reason: stop::Reason::Other,
        by_restart: false,
    };
    desk.worker(busy).await;
    assert!(!desk.ask(ACTOR, &more).await);
    // Not a value of this option.
    (desk.hub()).set_status(ACTOR, Status::Exited, None);
    let bad = choose("deepseek_context", &json!("no-such-profile"));
    assert!(!desk.ask(ACTOR, &bad).await);
    assert_eq!(desk.settings(ACTOR), before);
    assert!(desk.stored());
    // Without a worker it counts from the next start.
    for session in [HUB, ACTOR] {
        (desk.hub()).set_status(session, Status::Exited, None);
        assert!(desk.ask(session, &more).await, "{session}");
    }
    assert_eq!(value(&desk), json!("830k"));
    assert!(desk.stored());
    assert_eq!(desk.settings(HUB), desk.settings(ACTOR));
    desk.host.shutdown().await.unwrap();
}

/// Nobody but an owner switches on what costs money.
#[tokio::test]
async fn an_actor_keeps_who_allowed_paid_requests() {
    let mut desk = Desk::on("default", "codex-deepseek").await;
    let paid = choose("deepseek_cache_protection", &json!(true));
    for session in [HUB, ACTOR] {
        (desk.hub()).set_status(session, Status::Exited, None);
        let agent = RequestCaller::agent("peer");
        assert!(!desk.ask_as(session, &agent, &paid).await);
        assert!(desk.ask(session, &paid).await);
    }
    assert!(desk.stored());
    let all = desk.state().settings.preferences.unwrap();
    let consent = crate::managed_config::effective_cache_protection_consent(&all);
    assert_eq!(consent, Some(true));
    assert_eq!(desk.settings(HUB), desk.settings(ACTOR));
    desk.host.shutdown().await.unwrap();
}
