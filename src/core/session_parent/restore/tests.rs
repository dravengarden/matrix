//! Restoring all marks at once must leave the same rows, and run the same held
//! work in the same order, as placing them one after another.
use crate::agent_model::Status;
use crate::core::{DispatchReq, Hub, SessionOrigin, settings_keys};
use crate::prompt_origin::RequestCaller;
use serde_json::{Value, json};
use tokio::sync::mpsc::{Receiver, channel};

/// Ready sessions that each hold one prompt, as before dispatch is wired.
fn holding(ids: &[&str]) -> (Hub, Receiver<DispatchReq>) {
    let hub = Hub::new();
    for id in ids {
        hub.create_local_session(
            (*id).into(),
            "claude-code".into(),
            "/tmp".into(),
            (*id).into(),
            SessionOrigin::Web,
            false,
        );
        hub.set_status(id, Status::Running, None);
        hub.submit(
            id,
            format!("held by {id}"),
            vec![],
            Some(format!("cmid-{id}")),
            &RequestCaller::Person,
        );
    }
    let (tx, rx) = channel(16);
    hub.set_dispatch_tx(tx);
    (hub, rx)
}

fn continued(hub: &Hub, id: &str, source: Value) {
    hub.set_setting(
        format!("{}{id}", settings_keys::SESSION_CONTINUED_FROM_PREFIX),
        source,
    );
}

fn keeps_working(hub: &Hub, id: &str) {
    hub.set_setting(
        format!("{}{id}", settings_keys::SESSION_HANDOFF_RESUMED_PREFIX),
        json!(true),
    );
}

fn dispatched(rx: &mut Receiver<DispatchReq>) -> Vec<String> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .map(|request| request.session_id)
        .collect()
}

fn rows(hub: &Hub) -> Vec<String> {
    hub.session_list()
        .iter()
        .map(|meta| {
            format!(
                "{} from {:?} fork {:?} under {:?} resumed {} work at {:?}",
                meta.id,
                meta.continued_from,
                meta.forked_from,
                meta.sidebar_parent_id,
                meta.handoff_resumed,
                hub.handoff_successor(&meta.id),
            )
        })
        .collect()
}

/// The way startup restored them before: one projection for each mark.
fn one_by_one(hub: &Hub) {
    for meta in hub.session_list() {
        let setting = |prefix: &str| hub.setting(&format!("{prefix}{}", meta.id));
        if let Some(Value::String(source)) = setting(settings_keys::SESSION_CONTINUED_FROM_PREFIX) {
            hub.set_continued_from(&meta.id, Some(source));
        }
        if setting(settings_keys::SESSION_HANDOFF_RESUMED_PREFIX) == Some(json!(true)) {
            hub.set_handoff_resumed(&meta.id, true);
        }
    }
    hub.restore_sidebar_parents(&[]);
}

const CHAIN: [&str; 4] = ["a", "b", "c", "d"];

fn chain(resumed: &[&str]) -> (Hub, Receiver<DispatchReq>) {
    let (hub, rx) = holding(&CHAIN);
    for pair in CHAIN.windows(2) {
        continued(&hub, pair[1], json!(pair[0]));
    }
    for id in resumed {
        keeps_working(&hub, id);
    }
    (hub, rx)
}

#[tokio::test]
async fn a_chain_of_three_continuations_fences_every_source() {
    let (hub, mut rx) = chain(&[]);
    hub.restore_continuations();
    for source in ["a", "b", "c"] {
        assert_eq!(hub.handoff_successor(source).as_deref(), Some("d"));
    }
    assert_eq!(hub.handoff_successor("d"), None);
    assert_eq!(dispatched(&mut rx), Vec::<String>::new());
}

#[tokio::test]
async fn held_work_inside_a_chain_resumes_alone_and_once() {
    let (hub, mut rx) = chain(&["b"]);
    hub.restore_continuations();
    assert_eq!(dispatched(&mut rx), ["b"]);
    assert_eq!(hub.handoff_successor("a").as_deref(), Some("b"));
    assert_eq!(hub.handoff_successor("c").as_deref(), Some("d"));
    hub.restore_continuations();
    assert_eq!(dispatched(&mut rx), Vec::<String>::new());
}

#[tokio::test]
async fn one_pass_equals_one_mark_at_a_time() {
    for resumed in [&[][..], &["b"], &["c", "a"], &["a", "b", "c", "d"]] {
        let (all, mut all_rx) = chain(resumed);
        let (each, mut each_rx) = chain(resumed);
        all.restore_continuations();
        one_by_one(&each);
        assert_eq!(rows(&all), rows(&each), "{resumed:?}");
        let order = dispatched(&mut all_rx);
        assert_eq!(order, dispatched(&mut each_rx), "{resumed:?}");
        assert_eq!(order.len(), resumed.len());
    }
}

/// Both ends of a mark can be deleted for good. Nothing waits for them.
#[tokio::test]
async fn a_deleted_session_at_either_end_holds_nobody() {
    let marks = |hub: &Hub| {
        continued(hub, "b", json!("gone-source"));
        continued(hub, "gone-destination", json!("c"));
        for id in ["a", "b", "c"] {
            keeps_working(hub, id);
        }
    };
    let (all, mut all_rx) = holding(&["a", "b", "c"]);
    let (each, mut each_rx) = holding(&["a", "b", "c"]);
    marks(&all);
    marks(&each);
    all.restore_continuations();
    one_by_one(&each);
    assert_eq!(rows(&all), rows(&each));
    let order = dispatched(&mut all_rx);
    assert_eq!(order, dispatched(&mut each_rx));
    assert_eq!(order.len(), 3);
}

/// The accepted receipt of `b` still names the destination of the bad mark.
#[tokio::test]
async fn an_unreadable_mark_holds_only_its_known_source() {
    let (hub, mut rx) = chain(&["a", "b"]);
    continued(&hub, "c", json!({"source": "b"}));
    hub.set_setting(
        crate::session_context::key("b"),
        json!({"revision":1,"applied_revision":1,"delivery":{
            "operation":"op","fingerprint":"fp","session_id":"c","state":"accepted"}}),
    );
    hub.restore_continuations();
    assert_eq!(dispatched(&mut rx), ["a"]);
    // The hold ends without a restart: the owner continues there once more.
    hub.set_handoff_resumed("b", false);
    hub.set_handoff_resumed("b", true);
    assert_eq!(dispatched(&mut rx), ["b"]);
}

#[tokio::test]
async fn an_unreadable_mark_of_an_unknown_source_holds_nobody() {
    let (hub, mut rx) = chain(&["a", "b"]);
    continued(&hub, "c", json!({"source": "b"}));
    let (each, mut each_rx) = chain(&["a", "b"]);
    continued(&each, "c", json!({"source": "b"}));
    hub.restore_continuations();
    one_by_one(&each);
    assert_eq!(rows(&hub), rows(&each));
    let order = dispatched(&mut rx);
    assert_eq!(order, dispatched(&mut each_rx));
    assert_eq!(order.len(), 2);
    // The readable marks still fence what they fenced before.
    assert_eq!(hub.handoff_successor("c").as_deref(), Some("d"));
}

#[tokio::test]
async fn a_mark_that_lost_its_session_does_not_stop_the_others() {
    let (hub, _rx) = holding(&["a"]);
    let mut lost = super::RestoredMarks::new("gone");
    lost.continued_from = Some(Some("a".into()));
    lost.handoff_resumed = true;
    let mut kept = super::RestoredMarks::new("a");
    kept.handoff_resumed = true;
    assert_eq!(hub.place_restored_marks(vec![lost, kept]), ["a"]);
}
