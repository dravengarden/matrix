//! The same commits reach the existing Hub and the independent reader.
//! Real SQLite and object storage. No dispatcher, network or running worker.
use super::*;
use crate::{
    actor_runtime::{
        Turn,
        tests::{Host, open, request},
    },
    admin::AdminRole,
    core::{ActorRows, SessionMark},
    matrix_session_rules::{
        Status,
        session::{Command as Rule, Context, Identity, Kind, New, Origin, Settings, Text as Given},
    },
    server::{
        capability_exposure::test_support::{OWNER_ID, register},
        session_actor::{Command, SessionActor, Text},
    },
    session_rows::SessionTables,
};
use serde_json::{Value, json};

const ID: &str = "edge";
const SCOPE: &str = "owner/session";

fn person() -> ProductPrincipal {
    ProductPrincipal {
        user_id: OWNER_ID.into(),
        username: "viewer".into(),
        role: AdminRole::Viewer,
    }
}

fn reader(host: &Host, hub: &Hub, selected: &str, deltas: bool) -> View {
    View::new(
        host.ledger().clone(),
        hub.clone(),
        SCOPE.into(),
        person(),
        Some(selected.into()),
        deltas,
    )
}

async fn commit(host: &Host, key: &str, command: Command) -> Result<u64> {
    let op = format!("session/{ID}/{key}");
    let turn = Turn {
        component: Some("session"),
        input: serde_json::to_value(command)?,
        ..request(host.ledger().epoch(), "session:edge", &op, 0)
    };
    Ok(host.turn_reply(&turn, None).await?.receipt.id.try_into()?)
}

async fn setup(path: &std::path::Path) -> Result<(Host, Hub)> {
    let hub = Hub::new();
    register(&hub, ID, "codex", false);
    register(&hub, "ordinary", "codex", false);
    hub.mark_session(ID, SessionMark::Moved);
    let host = open(path).await?;
    let actor = SessionActor::new(host.cas().clone()).shown_in(hub.clone());
    let host = host.with_rust_actor(actor);
    host.ledger().install_core::<SessionTables>()?;
    commit(
        &host,
        "begin",
        Command::Begin {
            identity: Identity::default(),
            status: Status::Running,
            settings: Settings {
                title: Some("committed".into()),
                preferences: None,
            },
        },
    )
    .await?;
    Ok((host, hub))
}

fn decide(rule: Rule, body: Option<&str>) -> Command {
    Command::Decide {
        rule,
        open: false,
        unread: false,
        context: Context::Open,
        text: body.map(|text| Text {
            text: text.to_owned(),
            content: vec![],
        }),
        request: None,
        again: false,
    }
}

fn submit() -> Command {
    decide(
        Rule::Submit {
            new: New {
                id: "item".into(),
                cmid: Some("sent".into()),
                kind: Kind::Prompt,
                text: Given::Given,
            },
            origin: Some(Origin::Owner),
            by: Origin::Owner,
            front: false,
            managed: false,
        },
        Some("hello"),
    )
}

fn wire(batch: &Batch) -> Vec<Value> {
    batch.messages.iter().map(|m| json!(m.as_ref())).collect()
}

fn bootstrap(hub: &Hub, id: &str, receipt: Option<u64>) -> Vec<Value> {
    let sessions = hub.session_list_for_client(|owner| person().can_see(owner));
    let mut queue = hub.queue_resync(id).unwrap();
    if let (Some(receipt), Outbound::SyncPatch { version, .. }) = (receipt, &mut queue) {
        *version = receipt;
    }
    vec![json!(Outbound::Sessions { sessions }), json!(queue)]
}

#[tokio::test]
async fn same_history_as_the_hub_and_resume_at_every_boundary() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (host, hub) = setup(dir.path()).await?;
    let mut reader = reader(&host, &hub, ID, true);
    let start = reader.read(&person(), None).await?;
    assert_eq!(
        wire(&start),
        bootstrap(&hub, ID, Some(start.through.ledger))
    );
    let mut live = hub.subscribe();
    let mut prior = start.through;
    let mut expected = Vec::new();
    for (op, command) in [
        ("pause", decide(Rule::Pause { on: true }, None)),
        ("add", submit()),
        (
            "remove",
            decide(Rule::RemoveQueued { id: "item".into() }, None),
        ),
    ] {
        let receipt = commit(&host, op, command).await?;
        tokio::time::timeout(std::time::Duration::from_secs(2), reader.changed()).await??;
        let batch = reader.read(&person(), Some(prior)).await?;
        assert_eq!(batch.through.ledger, receipt);
        let mut frames = Vec::new();
        while let Ok(frame) = live.try_recv() {
            let mut message = frame.outbound().clone();
            match &mut message {
                Outbound::SessionUpdated { .. } => {}
                Outbound::SyncPatch { state, version, .. } if state == "queue:edge" => {
                    *version = receipt;
                }
                _ => continue,
            }
            frames.push(json!(message));
        }
        assert!(!frames.is_empty(), "{op}");
        assert_eq!(wire(&batch), frames, "{op}");
        expected.extend(frames);
        prior = batch.through;
        assert!(
            reader
                .read(&person(), Some(prior))
                .await?
                .messages
                .is_empty()
        );
    }
    let replay = reader.read(&person(), Some(start.through)).await?;
    assert_eq!(wire(&replay), expected);
    assert_eq!(replay.through, prior);
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn hub_only_changes_legacy_clients_and_expired_positions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (host, hub) = setup(dir.path()).await?;
    let mut modern = reader(&host, &hub, "ordinary", true);
    let mut legacy = reader(&host, &hub, "ordinary", false);
    let start = modern.read(&person(), None).await?;
    let old = legacy.read(&person(), None).await?;
    assert_eq!(wire(&start), bootstrap(&hub, "ordinary", None));
    assert_eq!(wire(&old), wire(&start));
    let mut last = start.through;
    for count in 1..=RETAIN + 1 {
        hub.set_background_tasks("ordinary", count.try_into()?);
        let batch = modern.read(&person(), Some(last)).await?;
        assert_eq!(batch.through.ledger, start.through.ledger);
        assert_eq!(batch.messages.len(), 1);
        assert!(matches!(
            batch.messages[0].as_ref(),
            Outbound::SessionUpdated { .. }
        ));
        last = batch.through;
    }
    let current = bootstrap(&hub, "ordinary", None);
    let reset = modern.read(&person(), Some(start.through)).await?;
    assert_eq!(wire(&reset), current);
    assert_eq!(reset.through, last);
    let list = legacy.read(&person(), Some(old.through)).await?;
    assert_eq!(wire(&list), current[..1]);
    assert!(hub.delete_session("ordinary"));
    let removed = modern.read(&person(), Some(last)).await?;
    assert_eq!(removed.messages.len(), 1);
    assert!(
        matches!(removed.messages[0].as_ref(), Outbound::SessionRemoved { session_id } if session_id == "ordinary")
    );
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn restart_reads_committed_rows_and_refuses_an_old_store_or_wrong_scope() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (host, hub) = setup(dir.path()).await?;
    let start = reader(&host, &hub, ID, true).read(&person(), None).await?;
    let receipt = commit(&host, "add", submit()).await?;
    let expected = bootstrap(&hub, ID, Some(receipt));
    // Lose the process's copy before a read. It must not supply the body.
    hub.show_actor_rows(ID, ActorRows::default());
    assert_ne!(bootstrap(&hub, ID, Some(receipt)), expected);
    let mut missing = reader(&host, &Hub::new(), ID, true);
    // No Store row means no authority to publish the ledger row or its queue.
    assert_eq!(
        wire(&missing.read(&person(), None).await?),
        [json!(Outbound::Sessions { sessions: vec![] })]
    );
    let mut edge = reader(&host, &hub, ID, true);
    hub.unmark_session(ID);
    let unmarked = edge.read(&person(), Some(start.through)).await?;
    assert_eq!(wire(&unmarked), expected[..1]);
    hub.mark_session(ID, SessionMark::Moved);
    let restored = edge.read(&person(), Some(start.through)).await?;
    assert_eq!(wire(&restored), expected);
    assert_eq!(restored.through.ledger, receipt);
    let mut other = person();
    other.user_id = "elsewhere".into();
    assert!(edge.read(&other, Some(restored.through)).await.is_err());
    let mut hidden = View::new(
        host.ledger().clone(),
        hub.clone(),
        SCOPE.into(),
        other.clone(),
        Some(ID.into()),
        true,
    );
    assert_eq!(
        wire(&hidden.read(&other, None).await?),
        [json!(Outbound::Sessions { sessions: vec![] })]
    );
    let mut wrong = reader(&host, &hub, ID, true);
    wrong.scope = "wrong".into();
    let refused = wrong.read(&person(), None).await?;
    assert_eq!(refused.messages.len(), 1);
    let Outbound::Sessions { sessions } = refused.messages[0].as_ref() else {
        panic!("wrong scope exposed a queue");
    };
    assert!(
        sessions
            .iter()
            .find(|row| row.id == ID)
            .unwrap()
            .history_unavailable
            .is_some()
    );
    assert!(
        sessions
            .iter()
            .find(|row| row.id == "ordinary")
            .unwrap()
            .history_unavailable
            .is_none()
    );
    host.shutdown().await?;
    Ok(())
}

/// The actual Store importer fixture includes scheduled drafts, recovery IDs
/// and an attachment in object storage. Check the queue on both sides.
pub(in crate::server) async fn round_trip(
    moves: crate::server::session_actor::import::moves::Moves<
        '_,
        crate::actor_runtime::tests::Backend,
        crate::actor_runtime::tests::Executor,
    >,
    id: &str,
) {
    let mut edge = reader(moves.host, moves.hub, id, true);
    let before = edge.read(&person(), None).await.unwrap();
    assert_eq!(wire(&before), bootstrap(moves.hub, id, None));
    moves.to_actor(id).await.unwrap();
    let moved = edge.read(&person(), None).await.unwrap();
    assert_eq!(
        wire(&moved),
        bootstrap(moves.hub, id, Some(moved.through.ledger))
    );
    assert_eq!(
        wire(&moved)[1]["value"]["drafts"].as_array().unwrap().len(),
        5
    );
    let prior = moved.through;
    // A new reader has no suffix from before the crash.
    let mut restart = reader(moves.host, moves.hub, id, true);
    let replacement = restart.read(&person(), Some(prior)).await.unwrap();
    assert_eq!(wire(&replacement), wire(&moved));
    moves.to_hub(id).await.unwrap();
    let back = edge.read(&person(), Some(prior)).await.unwrap();
    let current = bootstrap(moves.hub, id, None);
    assert_eq!(wire(&back).last(), current.last());
    assert_eq!(wire(&edge.read(&person(), None).await.unwrap()), current);
    assert_eq!(
        wire(&edge.read(&person(), Some(before.through)).await.unwrap()),
        current
    );
    assert!(
        edge.read(&person(), Some(back.through))
            .await
            .unwrap()
            .messages
            .is_empty()
    );
}

#[tokio::test]
async fn interrupted_socket_keeps_only_the_unsent_suffix() -> Result<()> {
    use futures::StreamExt as _;

    let dir = tempfile::tempdir()?;
    let (host, hub) = setup(dir.path()).await?;
    let mut edge = reader(&host, &hub, ID, true);
    let mut batch = edge.read(&person(), None).await?;
    let expected = wire(&batch);
    let mut first = std::pin::pin!(futures::sink::unfold(
        false,
        |sent, _: Message| async move { if sent { Err(()) } else { Ok(true) } }
    ));
    assert!(batch.send(&mut first).await.is_err());
    assert_eq!(wire(&batch), expected[1..]);
    let (mut sink, mut received) = futures::channel::mpsc::unbounded();
    let through = batch.send(&mut sink).await?;
    drop(sink);
    let Message::Text(text) = received.next().await.unwrap() else {
        panic!("expected a text frame");
    };
    assert_eq!(serde_json::from_str::<Value>(&text)?, expected[1]);
    assert!(received.next().await.is_none());
    assert!(
        edge.read(&person(), Some(through))
            .await?
            .messages
            .is_empty()
    );
    host.shutdown().await?;
    Ok(())
}

fn remove() -> Command {
    decide(Rule::RemoveQueued { id: "item".into() }, None)
}

#[tokio::test]
async fn edge_regression_duplicate_after_removal_survives_failed_read_and_resume() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (host, hub) = setup(dir.path()).await?;
    commit(&host, "submit", submit()).await?;
    let receipt = commit(&host, "remove", remove()).await?;
    let mut view = reader(&host, &hub, ID, true);
    let start = view.read(&person(), None).await?.through;
    let mut live = hub.subscribe();
    hub.confirm_proven_delivery(ID, "sent");
    let mut patch = live.try_recv()?.outbound().clone();
    let Outbound::SyncPatch {
        version, confirmed, ..
    } = &mut patch
    else {
        panic!("expected receipt");
    };
    assert_eq!(confirmed.as_slice(), ["sent"]);
    *version = receipt;
    let expected = [json!(patch)];
    tokio::time::timeout(std::time::Duration::from_secs(2), view.changed()).await??;
    // Simulate a stale read that the position check refuses.
    view.current.as_mut().unwrap().0.ledger += 1;
    assert!(view.read(&person(), Some(start)).await.is_err());
    view.current.as_mut().unwrap().0 = start;
    let batch = view.read(&person(), Some(start)).await?;
    assert_eq!(wire(&batch), expected);
    assert_eq!(wire(&view.read(&person(), Some(start)).await?), expected);
    assert!(
        view.read(&person(), Some(batch.through))
            .await?
            .messages
            .is_empty()
    );
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn edge_regression_submit_and_removal_between_reads() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (host, hub) = setup(dir.path()).await?;
    let mut view = reader(&host, &hub, ID, true);
    let start = view.read(&person(), None).await?.through;
    hub.confirm_proven_delivery("ordinary", "unrelated");
    commit(&host, "submit", submit()).await?;
    let receipt = commit(&host, "remove", remove()).await?;
    let mut expected = hub.queue_resync(ID).unwrap();
    let Outbound::SyncPatch {
        confirmed,
        version,
        resync,
        ..
    } = &mut expected
    else {
        panic!("expected queue");
    };
    *version = receipt;
    *resync = false;
    confirmed.push("sent".into());
    let batch = view.read(&person(), Some(start)).await?;
    assert_eq!(wire(&batch), [json!(expected)]);
    assert!(
        view.read(&person(), Some(batch.through))
            .await?
            .messages
            .is_empty()
    );
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn edge_regression_another_owners_left_out_actor_does_not_block_the_list() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (host, original) = setup(dir.path()).await?;
    let hub = Hub::new();
    register(&hub, "ordinary", "codex", false);
    let mut row = original.session_info(ID).unwrap().meta;
    row.owner_user_id = Some("other".into());
    hub.leave_out(
        ID,
        Some(row),
        SessionMark::Unavailable("restore failed".into()),
    );
    let mut view = reader(&host, &hub, "ordinary", true);
    assert_eq!(
        wire(&view.read(&person(), None).await?),
        bootstrap(&hub, "ordinary", None)
    );
    let mut owner = person();
    owner.user_id = "other".into();
    let mut other = View::new(
        host.ledger().clone(),
        hub.clone(),
        SCOPE.into(),
        owner.clone(),
        Some(ID.into()),
        true,
    );
    let shown = hub.session_list_for_client(|id| owner.can_see(id));
    assert_eq!(
        shown[0].history_unavailable.as_deref(),
        Some("restore failed")
    );
    assert_eq!(
        wire(&other.read(&owner, None).await?),
        [json!(Outbound::Sessions { sessions: shown })]
    );
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn edge_regression_moving_session_has_no_queue() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (host, hub) = setup(dir.path()).await?;
    let mut view = reader(&host, &hub, ID, true);
    let start = view.read(&person(), None).await?.through;
    hub.mark_session(ID, SessionMark::Moving);
    hub.confirm_proven_delivery(ID, "held");
    let held = view.read(&person(), Some(start)).await?;
    assert!(
        held.messages
            .iter()
            .all(|m| !matches!(m.as_ref(), Outbound::SyncPatch { .. }))
    );
    let list = view.read(&person(), None).await?;
    assert_eq!(list.messages.len(), 1);
    assert!(
        matches!(list.messages[0].as_ref(), Outbound::Sessions{sessions} if sessions.len() == 2)
    );
    let normal = reader(&host, &hub, "ordinary", true)
        .read(&person(), None)
        .await?;
    assert_eq!(
        wire(&normal).last(),
        bootstrap(&hub, "ordinary", None).last()
    );
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn edge_regression_missing_generation_and_global_hold_keep_display_rows() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (host, hub) = setup(dir.path()).await?;
    register(&hub, "unknown", "codex", false);
    hub.mark_session("unknown", SessionMark::Moved);
    hub.show_actor("unknown", Some(crate::core::ActorView::default()));
    assert_eq!(hub.work_owner("unknown"), crate::core::WorkOwner::Actor);
    let mut normal = reader(&host, &hub, ID, true);
    let available = normal.read(&person(), None).await?;
    let expected = bootstrap(&hub, ID, Some(available.through.ledger));
    assert_eq!(wire(&available).last(), expected.last());
    let blocked = reader(&host, &hub, "unknown", true)
        .read(&person(), None)
        .await?;
    assert_eq!(blocked.messages.len(), 1);
    let Outbound::Sessions { sessions } = blocked.messages[0].as_ref() else {
        panic!("expected list");
    };
    assert!(
        sessions
            .iter()
            .find(|row| row.id == "unknown")
            .unwrap()
            .history_unavailable
            .is_some()
    );
    hub.hold_every_session("cannot read ledger".into());
    let list = hub.session_list_for_client(|owner| person().can_see(owner));
    assert_eq!(
        wire(&normal.read(&person(), None).await?),
        [json!(Outbound::Sessions { sessions: list })]
    );
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn edge_regression_confirmations_and_lag_on_an_ordinary_queue() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (host, hub) = setup(dir.path()).await?;
    let mut view = reader(&host, &hub, "ordinary", true);
    let first = view.read(&person(), None).await?.through;
    for id in ["original", "recovery-original", "original"] {
        hub.confirm_proven_delivery("ordinary", id);
    }
    let batch = view.read(&person(), Some(first)).await?;
    assert_eq!(batch.messages.len(), 1);
    assert_eq!(
        wire(&batch)[0]["confirmed"],
        json!(["original", "recovery-original"])
    );
    let (sender, receiver) = tokio::sync::broadcast::channel(1);
    view.events = receiver;
    let mut live = hub.subscribe();
    for id in ["missed", "also missed"] {
        hub.confirm_proven_delivery("ordinary", id);
        assert!(sender.send(live.try_recv()?).is_ok());
    }
    let resynced = view.read(&person(), Some(batch.through)).await?;
    assert_eq!(wire(&resynced), bootstrap(&hub, "ordinary", None));
    host.shutdown().await?;
    Ok(())
}
