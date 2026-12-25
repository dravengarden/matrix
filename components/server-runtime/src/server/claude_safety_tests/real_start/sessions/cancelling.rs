//! Somebody takes a change of the agent back while its first message waits. The
//! way back is a transaction of the main Store, so a session with an actor comes
//! back to the Hub for it. The message returns once and never leaves.
use axum::extract::{Extension, Path as Named, State};
use axum::http::StatusCode;

use super::*;
use crate::server::AuthenticatedProductRequest;
use crate::server::client_commands::actor::{Admission, Place, submit};
use crate::server::session_context::cancel;
use crate::session_context::{Context, Delivery, Injection, key, read};

const FIRST: &str = "context-op";
const OP: &str = "op";

pub(super) async fn save(
    controller: &HubController,
    session: &str,
    change: impl FnOnce(&mut Context),
) {
    let hub = controller.hub();
    let key = key(session);
    let old = hub.setting(&key);
    let mut context = read(&hub, session).unwrap();
    change(&mut context);
    let new = serde_json::to_value(&context).unwrap();
    let store = controller.store();
    let put = store.compare_and_put_setting(&key, old.as_ref(), &new);
    assert!(put.await.unwrap());
    hub.load_settings(vec![(key, new)]);
}

/// `MOVED` continues `OTHER`. The first message waits there with a draft.
pub(super) async fn handed_over(controller: &HubController) {
    let hub = controller.hub();
    for id in [OTHER, MOVED] {
        assert!(hub.ensure_resident(id, "test").await.unwrap());
    }
    let delivery = Delivery {
        operation: OP.into(),
        session_id: MOVED.into(),
        state: "accepted".into(),
        ..Delivery::default()
    };
    let accepted = delivery.clone();
    save(controller, OTHER, |context| {
        context.delivery = Some(accepted)
    })
    .await;
    save(controller, MOVED, |context| {
        context.delivery = Some(delivery);
        context.injection = Some(Injection {
            cmid: FIRST.into(),
            sources: Vec::new(),
            follows_first_prompt: true,
        });
    })
    .await;
    hub.set_continued_from(MOVED, Some(OTHER.into()));
    hub.set_paused(MOVED, true);
    let (text, person) = ("the first message".to_owned(), RequestCaller::Person);
    hub.submit_context(MOVED, text, Vec::new(), FIRST.into(), &person);
    hub.refresh_handoffs(Some(OTHER));
    assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
}

pub(super) fn person_of(controller: &HubController) -> AuthenticatedProductRequest {
    AuthenticatedProductRequest {
        principal: owner(),
        cookie_session: None,
        device_identity: None,
        permissions: controller.hub().observe_product_permissions("owner"),
        caller: RequestCaller::Person,
    }
}

pub(super) async fn take_back(controller: &HubController) -> (StatusCode, Value) {
    take_back_of(controller, MOVED).await
}

pub(super) async fn take_back_of(controller: &HubController, id: &str) -> (StatusCode, Value) {
    let auth = person_of(controller);
    let request = serde_json::from_value(json!({"operation": OP})).unwrap();
    let state = State(Arc::clone(controller.state()));
    let answer = cancel(
        state,
        Extension(auth),
        Named(id.into()),
        axum::Json(request),
    );
    let answer = answer.await;
    let status = answer.status();
    let body = axum::body::to_bytes(answer.into_body(), 1 << 20).await;
    let mut body: Value = serde_json::from_slice(&body.unwrap()).unwrap_or_default();
    // The row of the session has times and counts of its own.
    if let Some(fields) = body.as_object_mut() {
        fields.remove("session");
    }
    (status, body)
}

/// The two sessions as a person sees them.
pub(super) fn seen(controller: &HubController) -> Vec<(bool, [Vec<String>; 2])> {
    let hub = controller.hub();
    let both = [OTHER, MOVED].into_iter();
    both.map(|id| (hub.session_is_trashed(id), items_of(controller, id)))
        .collect()
}

pub(super) async fn with_actors(controller: &HubController, dir: &Path, sessions: &[&str]) {
    if sessions.is_empty() {
        return;
    }
    let moves = moves(controller, dir);
    let done = run(&moves, json!({"to": "home", "sessions": sessions})).await;
    assert_eq!(done["ended"], "done", "{done}");
    moves.shutdown().await;
    for id in sessions {
        assert!(controller.hub().is_actor_session(id), "{done}");
    }
}

#[test]
fn a_change_of_the_agent_is_taken_back_wherever_the_two_sessions_are() {
    let cases: [&[&str]; 4] = [&[], &[MOVED], &[OTHER], &[MOVED, OTHER]];
    let mut answers = Vec::new();
    for actors in cases {
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        process(seeded(dir, &machine));
        process(prepared(dir, &machine, false));
        answers.push(process(async {
            let controller = runs(dir, &machine).await;
            shift_of(&controller, dir, "home", OTHER).await;
            handed_over(&controller).await;
            with_actors(&controller, dir, actors).await;
            let gone = [OTHER.to_owned()];
            let state = controller.state();
            session_trash::trash(state, &owner(), &[], &gone)
                .await
                .unwrap();
            let there = vec![
                (true, Default::default()),
                (false, [vec![FIRST.to_owned()], vec!["draft".to_owned()]]),
            ];
            assert_eq!(seen(&controller), there, "{actors:?}");
            let first = take_back(&controller).await;
            assert_eq!(first.0, StatusCode::OK, "{actors:?}: {}", first.1);
            assert_eq!(first.1["text"], "the first message");
            let after = seen(&controller);
            // Its answer was lost, so somebody asks again.
            let again = take_back(&controller).await;
            assert_eq!((again.0, &again.1["text"]), (first.0, &first.1["text"]));
            assert_eq!(seen(&controller), after, "{actors:?}");
            nothing_leaves(&machine, 0).await;
            let hub = controller.hub();
            assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
            controller.end(End::Crash).await;
            (first.1, after)
        }));
        gone(dir);
        if actors.len() == 1 {
            continue; // One start for each kind is enough.
        }
        process(async {
            let controller = runs(dir, &machine).await;
            let (body, after) = answers.last().unwrap();
            assert_eq!(&seen(&controller), after, "{actors:?}");
            let again = take_back(&controller).await;
            assert_eq!((again.0, &again.1["text"]), (StatusCode::OK, &body["text"]));
            nothing_leaves(&machine, 0).await;
            controller.end(End::Release).await;
        });
        gone(dir);
    }
    let (_, after) = &answers[0];
    let back = [Vec::new(), vec!["draft".to_owned()]];
    assert_eq!(after[0], (false, back), "the original has the draft again");
    assert_eq!(after[1], (true, Default::default()));
    for (answer, actors) in answers.iter().zip(cases) {
        assert_eq!(answer, &answers[0], "{actors:?}");
    }
}

/// The new session is in the Trash already. The message comes back all the same.
#[test]
fn a_change_of_the_agent_is_taken_back_from_the_trash() {
    let mut answers = Vec::new();
    for actors in [&[] as &[&str], &[MOVED, OTHER]] {
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        process(seeded(dir, &machine));
        process(prepared(dir, &machine, false));
        answers.push(process(async {
            let controller = runs(dir, &machine).await;
            shift_of(&controller, dir, "home", OTHER).await;
            handed_over(&controller).await;
            with_actors(&controller, dir, actors).await;
            let person = owner();
            for id in [OTHER, MOVED] {
                let ids = [id.to_owned()];
                let trashed = session_trash::trash(controller.state(), &person, &[], &ids);
                trashed.await.unwrap();
            }
            let (status, body) = take_back(&controller).await;
            assert_eq!(status, StatusCode::OK, "{actors:?}: {body}");
            nothing_leaves(&machine, 0).await;
            let after = seen(&controller);
            controller.end(End::Release).await;
            (body, after)
        }));
        gone(dir);
    }
    let back = [Vec::new(), vec!["draft".to_owned()]];
    let there = vec![(false, back), (true, Default::default())];
    assert_eq!(answers[0].1, there);
    assert_eq!(answers[1], answers[0]);
}

/// A session that is busy does not come back, and then nothing changes.
#[test]
fn a_change_of_the_agent_that_cannot_be_taken_back_changes_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, false));
    process(async {
        let controller = runs(dir, &machine).await;
        handed_over(&controller).await;
        with_actors(&controller, dir, &[MOVED]).await;
        let before = seen(&controller);
        let reserve = Rule::Reserve {
            operation: "an operation".to_owned(),
            changing: false,
            orchestrated: false,
            system: false,
            background: false,
        };
        give(&controller, reserve).await;
        let (status, body) = take_back(&controller).await;
        assert!(!status.is_success(), "{body}");
        assert!(body.to_string().contains("Nothing was changed"), "{body}");
        assert_eq!(seen(&controller), before);
        assert!(controller.hub().is_actor_session(MOVED));
        let release = Rule::Release {
            operation: "an operation".to_owned(),
            to: Release::GiveUp,
        };
        give(&controller, release).await;
        // Another message waits by now, so the change stays.
        let hub = controller.hub();
        let (person, cmid) = (RequestCaller::Person, Some("later".to_owned()));
        let text = ("later".to_owned(), Vec::new());
        let given = submit(controller.state(), &person, MOVED, text, cmid, Place::Back);
        assert_eq!(given.await, Admission::Accepted);
        let rows = items(&controller);
        assert_eq!(rows[0].len(), 2);
        let (status, body) = take_back(&controller).await;
        assert!(!status.is_success(), "{body}");
        assert!(
            hub.is_actor_session(MOVED),
            "it need not come back for that"
        );
        assert_eq!(items(&controller), rows);
        nothing_leaves(&machine, 0).await;
        controller.end(End::Release).await;
    });
    gone(dir);
}
