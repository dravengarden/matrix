//! The pause of a session that a person settled. Its prompts may already have been
//! sent, so only a person ends that pause or sends past it, alike in the Hub and
//! with an actor.
use super::prompts::{asked, resume, say, send_now, signed_in};
use super::*;
use crate::core::PAUSE_NEEDS_A_PERSON;
use crate::core::settings_keys::{SESSION_PAUSE_REASON_PREFIX, SESSION_QUEUE_PAUSED_PREFIX};
use crate::model::PAUSE_MAY_HAVE_BEEN_SENT;
use crate::server::claude_safety_tests::released_hold::{idle, signed_in_as};
use crate::server::{client_commands::settled_pause, send_delivery, session_api};
use axum::extract::{Extension, Json, Path as InPath, State};
use axum::http::StatusCode;

fn put(dir: &Path, prefix: &str, value: &Value) {
    let db = Connection::open(dir.join("matrix.sqlite")).unwrap();
    let write = "INSERT INTO settings(key,value,updated_at_ms) VALUES(?,?,1)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value";
    let key = format!("{prefix}{MOVED}");
    db.execute(write, (key, value.to_string())).unwrap();
}

/// What `held-session --keep hub` or `--keep actor` leaves behind.
fn settled(dir: &Path, home: bool) {
    if home {
        ask_to_pause(dir, "7");
    } else {
        put(dir, SESSION_QUEUE_PAUSED_PREFIX, &json!(true));
        put(
            dir,
            SESSION_PAUSE_REASON_PREFIX,
            &json!(PAUSE_MAY_HAVE_BEEN_SENT),
        );
    }
}

fn programs() -> [RequestCaller; 3] {
    [
        RequestCaller::agent(MOVED),
        RequestCaller::agent("other"),
        RequestCaller::Automation,
    ]
}

fn paused(controller: &HubController) -> bool {
    controller.hub().session_info(MOVED).unwrap().meta.paused
}

/// Whoever is no person asks for everything that goes past a pause.
async fn programs_get_nothing(controller: &HubController, machine: &Machine, case: &str) {
    let hub = controller.hub();
    let before = (machine.settled().await.len(), items(controller));
    let (queue, _) = hub.queue_and_drafts(MOVED, |_| true).unwrap();
    let row = queue[0].id.clone();
    let commands = [
        json!({"type": "set_paused", "paused": false}),
        json!({"type": "request_send_queued", "id": row, "cmid": "p-1"}),
        json!({"type": "force_push_queued", "id": row, "cmid": "p-2"}),
        json!({"type": "submit", "text": "past", "cmid": "p-3", "force": true}),
        json!({"type": "retry_turn"}),
        json!({"type": "move_draft", "id": "a-draft", "to_session": MOVED}),
    ];
    for caller in programs() {
        for command in &commands {
            let done = asked(controller, &caller, command.clone()).await;
            assert!(!done, "{case}, {caller:?}: {command}");
            // It is this check that says no.
            let mut named = command.clone();
            named["session_id"] = json!(MOVED);
            let named = serde_json::from_value(named).unwrap();
            let refuses = settled_pause::refuses(controller.state(), &caller, &named);
            assert!(refuses, "{case}, {caller:?}: {command}");
        }
        for (n, how) in ["front", "force"].into_iter().enumerate() {
            let prompt = json!({"text": "past", how: true, "operation": format!("p-{}", 5 + n)});
            let answer = session_api::api_session_prompt(
                State(Arc::clone(controller.state())),
                Extension(signed_in_as(caller.clone())),
                InPath(MOVED.to_owned()),
                Json(serde_json::from_value(prompt).unwrap()),
            );
            let answer = answer.await;
            assert_eq!(answer.status(), StatusCode::CONFLICT, "{case}, {caller:?}");
            let body = axum::body::to_bytes(answer.into_body(), 4_096).await;
            assert_eq!(body.unwrap(), PAUSE_NEEDS_A_PERSON, "{case}, {caller:?}");
        }
        // The ways inside the Controller, without the check of a command.
        hub.set_paused(MOVED, false);
        hub.drain_now(MOVED, &caller);
        let steers = send_delivery::begin(
            controller.state(),
            MOVED,
            &caller,
            "past",
            &[],
            "p-4".into(),
            None,
            false,
        );
        let refused = steers.err().expect("it does not join a turn");
        assert_eq!(refused, PAUSE_NEEDS_A_PERSON, "{case}, {caller:?}");
        assert!(paused(controller), "{case}, {caller:?}");
    }
    hub.retry_explicit_wait(MOVED);
    hub.retry_connected_head(MOVED, None);
    hub.retry_resource_wait(MOVED);
    hub.context_state_changed(MOVED);
    let now = (machine.settled().await.len(), items(controller));
    assert_eq!(now, before, "{case}");
    assert!(paused(controller), "{case}");
}

/// A turn runs that a person sent past the pause.
async fn programs_do_not_touch_the_turn(controller: &HubController, machine: &Machine) {
    let state = controller.state();
    let running = async {
        loop {
            match state.supervisor.delivery_target(MOVED) {
                Some(target) if machine.running() == 1 => return target,
                _ => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
    };
    let running = tokio::time::timeout(Duration::from_secs(60), running);
    let target = running.await.expect("a turn runs");
    for (n, caller) in programs().into_iter().enumerate() {
        for delivery in ["interrupt", "current_turn"] {
            let request = serde_json::from_value(json!({
                "text": "instead", "delivery": delivery, "target": target,
                "operation": format!("{delivery}-{n}"),
            }));
            let (state, request) = (Arc::clone(state), request.unwrap());
            let answer = send_delivery::submit(state, MOVED.into(), caller.clone(), request);
            let body = axum::body::to_bytes(answer.await.into_body(), 4_096).await;
            let says = String::from_utf8(body.unwrap().to_vec()).unwrap();
            assert!(says.contains(PAUSE_NEEDS_A_PERSON), "{caller:?}: {says}");
        }
    }
    assert_eq!((machine.cancelled(), machine.running()), (0, 1));
    assert_eq!(controller.hub().delivery_hold(MOVED), None);
}

async fn stored_now(controller: &HubController) {
    let stored = controller.hub().store_barrier().unwrap().await;
    assert!(stored.unwrap().unwrap());
}

#[test]
fn only_a_person_goes_past_the_pause_of_a_settled_session_alike_in_the_hub() {
    for home in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        signed_in(dir, &machine, true);
        process(async {
            let controller = runs(dir, &machine).await;
            if home {
                shifts(&controller, dir, "home").await;
            }
            say(&controller, "next").await;
            stored_now(&controller).await;
            controller.end(End::Crash).await;
        });
        gone(dir);
        settled(dir, home);
        // After it was settled, after a restart, and where it moves to from there.
        for (when, to) in [
            ("settled", None),
            ("restarted", Some(!home)),
            ("moved", Some(home)),
        ] {
            process(async {
                let controller = runs(dir, &machine).await;
                let case = format!("actor={home}, {when}");
                programs_get_nothing(&controller, &machine, &case).await;
                if let Some(to_home) = to {
                    let to = if to_home { "home" } else { "main" };
                    shifts(&controller, dir, to).await;
                    assert_eq!(controller.hub().is_actor_session(MOVED), to_home);
                    let case = format!("{case}, to {to}");
                    programs_get_nothing(&controller, &machine, &case).await;
                }
                stored_now(&controller).await;
                controller.end(End::Crash).await;
            });
            gone(dir);
        }
        process(async {
            let controller = runs(dir, &machine).await;
            assert_eq!(controller.hub().is_actor_session(MOVED), home);
            // A person sends one, and the others go on waiting for a person.
            send_now(&controller).await;
            assert!(machine.wait_for(1).await, "{}", controller.explain().await);
            assert_eq!(machine.settled().await[0].id, "waits");
            programs_do_not_touch_the_turn(&controller, &machine).await;
            machine.echo(MOVED, "waits", "waits");
            machine.finish(MOVED);
            idle(&controller, MOVED).await;
            programs_get_nothing(&controller, &machine, "after one prompt").await;
            if !home {
                // The worker is idle, and a message has ended the turn before.
                let hub = controller.hub();
                hub.publish_delivery_hold(MOVED, Some("p-10".into()));
                for caller in programs() {
                    let text = "instead".to_owned();
                    let sent = hub.dispatch_interrupt_once(MOVED, "p-10", text, vec![], &caller);
                    assert!(!sent, "{caller:?}");
                }
                hub.publish_delivery_hold(MOVED, None);
                nothing_leaves(&machine, 1).await;
            }
            resume(&controller).await;
            assert!(machine.wait_for(2).await, "{}", controller.explain().await);
            assert_eq!(machine.settled().await[1].id, "next");
            machine.echo(MOVED, "next", "next");
            machine.finish(MOVED);
            idle(&controller, MOVED).await;
            // From here on a pause is an ordinary one again.
            let program = RequestCaller::Automation;
            let pause = |paused: bool| json!({"type": "set_paused", "paused": paused});
            assert!(asked(&controller, &program, pause(true)).await);
            assert!(asked(&controller, &program, pause(false)).await);
            assert!(!paused(&controller));
            stored_now(&controller).await;
            controller.end(End::Release).await;
        });
        gone(dir);
        process(async {
            let controller = runs(dir, &machine).await;
            assert!(!paused(&controller), "a person ended it for good");
            controller.end(End::Release).await;
        });
        gone(dir);
    }
}

/// A later release may know another reason, and an older one, which knows none, may
/// have resumed the session.
#[test]
fn an_unknown_reason_waits_for_a_person_and_keeps_the_session_in_the_hub() {
    for reason in [json!("a later reason"), json!({"new": 1}), json!(false)] {
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        signed_in(dir, &machine, true);
        put(dir, SESSION_QUEUE_PAUSED_PREFIX, &json!(false));
        put(dir, SESSION_PAUSE_REASON_PREFIX, &reason);
        process(async {
            let controller = runs(dir, &machine).await;
            programs_get_nothing(&controller, &machine, &reason.to_string()).await;
            let (hub, by) = (controller.hub(), RequestCaller::Automation);
            let forced = hub.force_submit_admission(
                MOVED,
                "past".into(),
                vec![],
                Some("p-9".into()),
                true,
                &by,
            );
            let waits = PromptAdmission::Accepted { interrupt: false };
            assert_eq!(forced, waits, "it ends no turn");
            nothing_leaves(&machine, 0).await;
            let moves = moves(&controller, dir);
            let done = run(&moves, json!({"to": "home", "sessions": [MOVED]})).await;
            assert_eq!(done["moved"], json!([]), "{done}");
            assert!(done.to_string().contains("setting_value"), "{done}");
            moves.shutdown().await;
            resume(&controller).await;
            assert!(!paused(&controller), "{reason}");
            send_now(&controller).await;
            assert!(machine.wait_for(1).await, "{}", controller.explain().await);
            controller.end(End::Release).await;
        });
        gone(dir);
    }
}
