//! Two readers of the same publications. SQLite and the ledger are real.
//! No usage collection, approvals, admin sessions or workers are started.

use serde_json::json;

use super::*;
use crate::{
    actor_runtime::tests::{Host, open},
    admin::{ADMIN_IDENTITIES_SETTING, AdminRole},
    core::{Envelope, Event},
    server::{
        capability_exposure::test_support::{Fixture, OWNER_ID},
        peer_notices::tests::fixture,
    },
    session_rows::SessionTables,
};

const ID: &str = "example";
const MOBILE: &str = "mobile-review:example";

fn person(id: &str, role: AdminRole) -> ProductPrincipal {
    ProductPrincipal {
        user_id: id.into(),
        username: "viewer".into(),
        role,
    }
}

fn public(revision: u64) -> Public {
    Public::published(
        revision,
        &crate::usage::UsageSnapshot {
            refreshed_at_ms: i64::try_from(revision).unwrap(),
            next_refresh_at_ms: 10,
            refresh_interval_ms: 10,
            providers: Vec::new(),
            reset_schedules: BTreeMap::new(),
            refreshing: Vec::new(),
        },
        revision,
        Vec::new(),
    )
    .unwrap()
}

struct World {
    host: Host,
    fixture: Fixture,
    _home: tempfile::TempDir,
}

impl World {
    async fn new() -> Result<Self> {
        let home = tempfile::tempdir()?;
        let host = open(home.path()).await?;
        host.ledger().install_core::<SessionTables>()?;
        let fixture = fixture().await;
        fixture.add(ID, "codex", false).await;
        Ok(Self {
            host,
            fixture,
            _home: home,
        })
    }

    fn store(&self) -> &Store {
        self.fixture.state.store.as_ref().unwrap()
    }

    fn view(&self, principal: &ProductPrincipal) -> View {
        View::new(
            self.host.ledger().clone(),
            self.fixture.state.hub.clone(),
            "owner/session".into(),
            principal.clone(),
            None,
            true,
        )
    }

    async fn read(
        &self,
        view: &mut View,
        cursor: Option<Position>,
        revision: u64,
    ) -> Result<Batch> {
        let receipt = self.host.ledger().read(|db| {
            Ok(
                db.query_row("SELECT coalesce(max(receipt),0) FROM log", [], |row| {
                    row.get::<_, u64>(0)
                })?,
            )
        })?;
        let notices = Notices {
            scope: "owner/session".into(),
            receipt,
            accounts: BTreeMap::from([(OWNER_ID.to_owned(), revision)]),
            settings: revision,
            pending: BTreeMap::from([(
                ID.to_owned(),
                Pending {
                    revision,
                    provider: "codex".into(),
                    owner: Some(OWNER_ID.into()),
                    attention: self.fixture.state.hub.session_row(ID).unwrap().attention,
                    approval: (revision == 1).then(|| json!({"request":"private"})),
                },
            )]),
        };
        let principal = view.principal.clone();
        view.read_global(&principal, cursor, self.store(), public(revision), &notices)
            .await
    }
}

fn wire(batch: &Batch) -> Vec<Value> {
    batch.messages.iter().map(|m| json!(m.as_ref())).collect()
}

#[tokio::test]
async fn same_publications_reconnect_and_partial_delivery() -> Result<()> {
    use super::super::Message;
    use futures::StreamExt as _;

    let world = World::new().await?;
    let hub = &world.fixture.state.hub;
    let mut view = world.view(&person(OWNER_ID, AdminRole::Viewer));
    let start = world.read(&mut view, None, 0).await?.through;
    let principal = view.principal.clone();
    let stale = Notices {
        scope: "owner/session".into(),
        receipt: start.ledger + 1,
        ..Notices::default()
    };
    assert!(
        view.read_global(&principal, Some(start), world.store(), public(1), &stale)
            .await
            .is_err()
    );
    let mut frames = hub.subscribe();
    hub.broadcast_usage(public(1).usage);
    hub.broadcast_account_usage_changed(OWNER_ID);
    hub.broadcast_machines(1, Vec::new());
    hub.publish_setting(
        ADMIN_IDENTITIES_SETTING.to_owned(),
        json!({"issuer":"private"}),
        Default::default(),
    );
    hub.broadcast_call_approval(ID, Some(json!({"request":"private"})));
    hub.sync_apply(MOBILE, "one".into(), "setMode", &json!({"mode":"files"}))
        .map_err(anyhow::Error::msg)?;
    let mut expected = Vec::new();
    while let Ok(frame) = frames.try_recv() {
        if wake(frame.outbound()) {
            expected.push(json!(frame.outbound()));
        }
    }
    assert_eq!(expected.len(), 6);
    // The Hub is ahead of its writer. Do not advance even the public prefix.
    assert!(world.read(&mut view, Some(start), 1).await.is_err());
    assert_eq!(view.current.as_ref().unwrap().0, start);
    world
        .store()
        .update_mobile_review_state(ID, &hub.sync_value(MOBILE))
        .await?;
    let mut first = world.read(&mut view, Some(start), 1).await?;
    assert_eq!(wire(&first), expected);
    let mut fresh = world.view(&principal);
    let bootstrap = world.read(&mut fresh, None, 1).await?;
    let mobile = |m: &Outbound| matches!(m, Outbound::SyncPatch { state, .. } if state == MOBILE);
    let original = hub.sync_resync().into_iter().find(mobile).unwrap();
    assert_eq!(
        json!(original),
        json!(
            bootstrap
                .messages
                .iter()
                .find(|m| mobile(m))
                .unwrap()
                .as_ref()
        )
    );
    let mut sink = std::pin::pin!(futures::sink::unfold(
        false,
        |sent, _: Message| async move { if sent { Err(()) } else { Ok(true) } }
    ));
    assert!(first.send(&mut sink).await.is_err());
    let (mut next, mut received) = futures::channel::mpsc::unbounded();
    let one = first.send(&mut next).await?;
    drop(next);
    let mut rest = Vec::new();
    while let Some(message) = received.next().await {
        let Message::Text(text) = message else {
            panic!("expected text")
        };
        rest.push(serde_json::from_str::<Value>(&text)?);
    }
    assert_eq!(rest, expected[1..]);
    assert!(
        world
            .read(&mut view, Some(one), 1)
            .await?
            .messages
            .is_empty()
    );
    let second = world.read(&mut view, Some(one), 2).await?;
    assert!(
        second
            .messages
            .iter()
            .any(|m| matches!(m.as_ref(), Outbound::CallApproval { approval: None, .. }))
    );
    expected.extend(wire(&second));
    let resumed = world.read(&mut view, Some(start), 2).await?;
    assert_eq!(wire(&resumed), expected);
    assert_eq!(resumed.through, second.through);
    assert!(world.read(&mut view, Some(one), 1).await.is_err());
    assert!(
        world
            .read(&mut view, Some(second.through), 2)
            .await?
            .messages
            .is_empty()
    );
    world.host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn audiences_for_usage_machines_approvals_review_attention_and_admin() -> Result<()> {
    let world = World::new().await?;
    let hub = &world.fixture.state.hub;
    hub.push(
        ID,
        Event::PermissionRequest {
            request_id: "one".into(),
            tool_call: json!({"title":"Shell"}),
            options: json!([]),
        },
    );
    assert_eq!(hub.session_row(ID).unwrap().attention.approvals, 1);
    for (client, visible, own) in [
        (person(OWNER_ID, AdminRole::Viewer), true, true),
        (person("another", AdminRole::Owner), true, false),
        (person("another", AdminRole::Operator), false, false),
        (person("another", AdminRole::Viewer), false, false),
    ] {
        let mut view = world.view(&client);
        let batch = world.read(&mut view, None, 1).await?;
        let messages = &batch.messages;
        assert!(
            messages
                .iter()
                .any(|m| matches!(m.as_ref(), Outbound::Usage { .. }))
        );
        assert!(messages.iter().any(|m| matches!(
            m.as_ref(),
            Outbound::Machines {
                revision: 1,
                resync: true,
                ..
            }
        )));
        assert!(
            messages.iter().any(
                |m| matches!(m.as_ref(), Outbound::Settings { settings } if settings.is_empty())
            )
        );
        assert_eq!(
            messages
                .iter()
                .any(|m| matches!(m.as_ref(), Outbound::AccountUsageChanged { .. })),
            own
        );
        assert_eq!(
            messages
                .iter()
                .any(|m| matches!(m.as_ref(), Outbound::CallApproval { .. })),
            visible
        );
        assert_eq!(
            messages
                .iter()
                .any(|m| matches!(m.as_ref(), Outbound::SyncPatch {state, ..} if state == MOBILE)),
            visible
        );
        let Outbound::Sessions { sessions } = messages[0].as_ref() else {
            panic!("list")
        };
        let expected = hub.session_list_for_client(|owner| client.can_see(owner));
        assert_eq!(json!(sessions), json!(expected));
        assert_eq!(
            sessions
                .iter()
                .any(|s| s.id == ID && s.attention.approvals == 1),
            visible
        );
        let other = person("different", AdminRole::Viewer);
        assert!(
            view.read_global(
                &other,
                Some(batch.through),
                world.store(),
                public(2),
                &Notices::default()
            )
            .await
            .is_err()
        );
    }
    world.host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn preview_only_reads_visible_committed_text() -> Result<()> {
    let world = World::new().await?;
    let hub = &world.fixture.state.hub;
    let viewer = person(OWNER_ID, AdminRole::Viewer);
    let mut events = Vec::new();
    for (seq, kind, text) in [
        (0, "user_message_chunk", "prompt"),
        (1, "agent_message_chunk", "working"),
        (2, "agent_thought_chunk", "secret"),
    ] {
        let update = json!({"sessionUpdate":kind, "content":{"type":"text","text":text}});
        let event = Event::Update { update };
        hub.push(ID, event.clone());
        events.push(Envelope {
            session_id: ID.into(),
            seq,
            event,
            cmid: None,
        });
    }
    let preview = || activity::preview(world.store(), hub, &viewer, ID);
    assert_eq!(preview().await?.unwrap().0, None);
    world
        .store()
        .upsert_event_batch(&events, &[(ID.to_owned(), 3)].into())
        .await?;
    let (seq, value) = preview().await?.unwrap();
    assert_eq!(seq, Some(2));
    assert_eq!(
        value,
        json!({"activity_preview":hub.session_activity_preview(ID).unwrap()})
    );
    assert_eq!(value["activity_preview"], "working");
    let other = person("another", AdminRole::Viewer);
    assert!(
        activity::preview(world.store(), hub, &other, ID)
            .await?
            .is_none()
    );
    world.host.shutdown().await?;
    Ok(())
}
