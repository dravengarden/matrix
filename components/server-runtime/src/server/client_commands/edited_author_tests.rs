//! Who a queued prompt belongs to once somebody edited it, through the way a
//! client's command takes.

use super::*;
use crate::core::{DispatchReq, QueuedMessage};
use crate::prompt_origin::{DeliveryOrigin, RequestCaller};
use crate::server::capability_exposure::test_support::Fixture;
use crate::server::peer_notices::tests::{attach_store_hub, document_fixture};

const S: &str = "edited";
const OWNER: &RequestCaller = &RequestCaller::Person;

struct Desk {
    fixture: Fixture,
    principal: ProductPrincipal,
    sent: tokio::sync::mpsc::Receiver<DispatchReq>,
    /// An edited notice is settled in the Store before anybody sees the edit.
    _writer: (
        tokio::sync::watch::Sender<bool>,
        tokio::task::JoinHandle<()>,
    ),
}

fn peer() -> RequestCaller {
    RequestCaller::agent("peer-a")
}

impl Desk {
    async fn new(provider: &str) -> Self {
        let mut fixture = document_fixture().await;
        let owner = fixture.add(S, provider, false).await.owner_user_id.unwrap();
        let writer = attach_store_hub(&mut fixture);
        let hub = &fixture.state.hub;
        let (tx, sent) = tokio::sync::mpsc::channel(8);
        hub.set_dispatch_tx(tx);
        hub.set_status(S, Status::Running, None);
        hub.set_paused(S, true);
        let principal = ProductPrincipal {
            user_id: owner,
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        };
        Self {
            fixture,
            principal,
            sent,
            _writer: writer,
        }
    }

    fn hub(&self) -> &Hub {
        &self.fixture.state.hub
    }

    fn submit(&self, cmid: &str, by: &RequestCaller) {
        let text = format!("text of {cmid}");
        let taken = self
            .hub()
            .submit(S, text, vec![], Some(cmid.to_owned()), by);
        assert!(taken.admitted());
    }

    async fn command(&self, command: serde_json::Value, by: &RequestCaller) {
        let done = crate::server::client_ws::handle_command(
            &self.fixture.state,
            &self.principal,
            by,
            &command.to_string(),
            &mut Default::default(),
            None,
        )
        .await;
        assert!(done, "{command}");
    }

    async fn edit(&self, text: &str, by: &RequestCaller) {
        let id = self.row().id;
        let edit = serde_json::json!({
            "type": "edit_queued", "session_id": S, "id": id, "text": text
        });
        self.command(edit, by).await;
        assert_eq!(self.row().text, text);
    }

    fn queue(&self) -> Vec<QueuedMessage> {
        self.hub().queue_and_drafts(S, |_| true).unwrap().0
    }

    fn row(&self) -> QueuedMessage {
        let mut queue = self.queue();
        assert_eq!(queue.len(), 1);
        queue.remove(0)
    }
}

fn is_by(row: &QueuedMessage, origin: &DeliveryOrigin, by: &DeliveryOrigin) {
    assert_eq!(row.origin.as_ref(), Some(origin), "{row:?}");
    assert_eq!(row.initiator.as_ref(), Some(by), "{row:?}");
}

#[tokio::test]
async fn an_edit_by_somebody_else_makes_them_the_author() {
    for editor in [peer(), RequestCaller::Automation] {
        let mut desk = Desk::new("codex").await;
        desk.submit("own", OWNER);
        desk.edit("rewritten", &editor).await;
        let new = DeliveryOrigin::from_caller(&editor);
        is_by(&desk.row(), &new, &new);
        // The owner's app may send its prompt again until it hears of it.
        assert_eq!(desk.row().cmid.as_deref(), Some("own"));
        let again = serde_json::json!({
            "type": "submit", "session_id": S, "text": "text of own", "cmid": "own"
        });
        desk.command(again, OWNER).await;
        assert_eq!(desk.row().text, "rewritten");

        // It reaches the agent as the editor's prompt, once.
        desk.hub().set_paused(S, false);
        let sent = desk.sent.try_recv().unwrap();
        assert_eq!(sent.text, "rewritten");
        assert_eq!(sent.dispatch_origin, new);
        drop(sent);
        assert!(desk.sent.try_recv().is_err());
    }
}

#[tokio::test]
async fn an_automation_does_not_become_the_owner_by_an_edit() {
    let desk = Desk::new("codex").await;
    desk.submit("theirs", &peer());
    desk.edit("automation", &RequestCaller::Automation).await;
    let automation = DeliveryOrigin::Automation;
    is_by(&desk.row(), &automation, &automation);
}

#[tokio::test]
async fn the_owners_edit_changes_no_author() {
    let mut desk = Desk::new("codex").await;
    desk.submit("own", OWNER);
    desk.edit("better", OWNER).await;
    is_by(&desk.row(), &DeliveryOrigin::Owner, &DeliveryOrigin::Owner);
    assert_eq!(desk.row().cmid.as_deref(), Some("own"));
    desk.hub().set_paused(S, false);
    assert!(desk.sent.try_recv().unwrap().dispatch_origin.is_owner());

    // The prompt of an automation stays its prompt.
    for author in [peer(), RequestCaller::Automation] {
        let mut desk = Desk::new("codex").await;
        desk.submit("theirs", &author);
        desk.edit("by the owner", OWNER).await;
        let author = DeliveryOrigin::from_caller(&author);
        is_by(&desk.row(), &author, &author);
        assert_eq!(desk.row().cmid.as_deref(), Some("theirs"));
        desk.hub().set_paused(S, false);
        assert_eq!(desk.sent.try_recv().unwrap().dispatch_origin, author);
    }
}

#[tokio::test]
async fn an_edit_of_a_notice_settles_it_and_takes_the_author() {
    for editor in [OWNER.clone(), peer()] {
        let desk = Desk::new("codex").await;
        desk.hub().submit_call_notice(S, "one", "it ended".into());
        let before = desk.row();
        assert!(before.cmid.is_some());
        desk.edit("changed", &editor).await;
        assert_eq!(desk.row().cmid, None);
        // An edit by the owner leaves whatever author the notice had.
        let expected = match editor.is_person() {
            true => before.origin.unwrap(),
            false => DeliveryOrigin::from_caller(&editor),
        };
        assert_eq!(desk.row().origin, Some(expected));
    }
}

/// Everything that keeps a queued prompt from its agent keeps the edited one.
#[tokio::test]
async fn an_edited_prompt_passes_no_hold() {
    type Hold = fn(&Hub);
    let holds: [(&str, Hold); 5] = [
        ("pause", |_| {}),
        ("crash", |hub| {
            hub.set_status(S, Status::Crashed, Some("exit 1".into()));
            hub.set_paused(S, false);
        }),
        ("turn", |hub| {
            hub.set_status(S, Status::Busy, None);
            hub.set_paused(S, false);
        }),
        ("editor", |hub| {
            let id = hub.queue_and_drafts(S, |_| true).unwrap().0[0].id.clone();
            hub.set_queue_editing(S, Some(id));
            hub.set_paused(S, false);
        }),
        ("delivery", |hub| {
            hub.publish_delivery_hold(S, Some("operation".into()));
            hub.set_paused(S, false);
        }),
    ];
    for provider in ["codex", "claude-code"] {
        for (name, hold) in holds {
            for author in [OWNER.clone(), peer()] {
                for editor in [OWNER.clone(), peer(), RequestCaller::Automation] {
                    let mut desk = Desk::new(provider).await;
                    desk.submit("held", &author);
                    hold(desk.hub());
                    assert!(desk.sent.try_recv().is_err(), "{name}");
                    desk.edit("edited", &editor).await;
                    assert!(desk.sent.try_recv().is_err(), "{name} {editor:?}");
                }
            }
        }
    }
}

/// After a failed automatic start, wakeups and scheduled drafts wait for a
/// person. An edit by another agent is no person.
#[tokio::test]
async fn an_edited_wakeup_still_waits_after_a_failed_restart() {
    for prefix in ["__wake__", "__sched__"] {
        for editor in [OWNER.clone(), peer(), RequestCaller::Automation] {
            let mut desk = Desk::new("claude-code").await;
            let hub = desk.hub();
            let cmid = format!("{prefix}{S}-1");
            let timer = RequestCaller::Automation;
            desk.submit(&cmid, &timer);
            hub.set_status(S, Status::Crashed, Some("exit 1".into()));
            let key = format!(
                "{}{S}",
                crate::core::settings_keys::SESSION_AUTOMATIC_RESTART_PREFIX
            );
            let spent = serde_json::json!({"cmid": cmid, "started": true, "held": false});
            hub.set_setting(key, spent);
            hub.set_paused(S, false);
            desk.edit("edited", &editor).await;
            assert_eq!(desk.row().cmid.as_deref(), Some(cmid.as_str()));
            // Another automatic prompt may ask for a start; neither goes.
            let next = format!("{prefix}{S}-2");
            hub_submit(desk.hub(), &next, &timer);
            assert!(desk.sent.try_recv().is_err(), "{prefix} {editor:?}");
            assert_eq!(desk.queue().len(), 2);
        }
    }
}

/// The same for the function of the Hub that gives an edit by somebody else no
/// message ID.
#[tokio::test]
async fn an_edit_in_the_hub_leaves_a_timer_a_timer() {
    for (cmid, stays) in [("__wake__1", true), ("__sched__1", true), ("own", false)] {
        let desk = Desk::new("claude-code").await;
        desk.submit(cmid, &RequestCaller::Automation);
        let id = desk.row().id;
        let edited = desk
            .hub()
            .edit_queued(S, &id, "edited".into(), vec![], &peer());
        assert!(edited);
        let row = desk.row();
        assert_eq!(row.cmid.as_deref(), stays.then_some(cmid));
        is_by(
            &row,
            &DeliveryOrigin::peer("peer-a"),
            &DeliveryOrigin::peer("peer-a"),
        );
    }
}

fn hub_submit(hub: &Hub, cmid: &str, by: &RequestCaller) {
    hub.submit(S, cmid.to_owned(), vec![], Some(cmid.to_owned()), by);
}
