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
    let mut edge = reader(&host, &hub, ID, true);
    hub.unmark_session(ID);
    assert!(edge.read(&person(), Some(start.through)).await.is_err());
    assert!(edge.current.is_none());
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
    assert!(wrong.read(&person(), None).await.is_err());
    host.shutdown().await?;
    Ok(())
}
