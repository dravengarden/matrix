use super::*;
use crate::{
    core::{Hub, SessionMark},
    server::capability_exposure::test_support::register,
};
use futures::FutureExt as _;

fn check_isolation(batch: &Batch, visible: bool, missing: &[&str]) {
    let Outbound::Sessions { sessions } = batch.messages[0].as_ref() else {
        panic!("list")
    };
    assert!(
        batch
            .messages
            .iter()
            .any(|m| matches!(m.as_ref(), Outbound::Usage { .. }))
    );
    assert_eq!(sessions.len(), if visible { 1 + missing.len() } else { 0 });
    for id in missing {
        let row = sessions.iter().find(|m| m.id == *id);
        assert_eq!(row.is_some(), visible);
        if let Some(row) = row {
            assert!(row.attention.is_empty());
            if *id == "absent" {
                assert_eq!(row.history_unavailable.as_deref(), Some("restore failed"));
            }
        }
    }
    let mut approvals = 0;
    let mut reviews = 0;
    for m in &batch.messages {
        match m.as_ref() {
            Outbound::CallApproval { session_id, .. } => {
                assert_eq!(session_id, ID);
                approvals += 1;
            }
            Outbound::SyncPatch { state, .. } => {
                assert_eq!(state, MOBILE);
                reviews += 1;
            }
            _ => {}
        }
    }
    assert_eq!((approvals, reviews), if visible { (1, 1) } else { (0, 0) });
}

async fn audiences(world: &World, missing: &[&str]) -> Result<()> {
    let mut notices = world.notices(1)?;
    for id in missing {
        let mut pending = notices.pending[ID].clone();
        pending.attention.approvals = 2;
        notices.pending.insert((*id).to_owned(), pending);
    }
    for (client, visible) in [
        (person(OWNER_ID, AdminRole::Viewer), true),
        (person("other", AdminRole::Viewer), false),
        (person("other", AdminRole::Owner), true),
    ] {
        let batch = world
            .view(&client)
            .read_global(&client, None, world.store(), public(1), &notices)
            .await?;
        check_isolation(&batch, visible, missing);
    }
    Ok(())
}

#[tokio::test]
async fn left_out_rows_keep_their_audience_without_private_details() -> Result<()> {
    let world = World::new().await?;
    let hub = &world.fixture.state.hub;
    let mut meta = register(&Hub::new(), "absent", "codex", false);
    world.store().insert_session(&meta).await?;
    meta.attention.approvals = 1;
    hub.leave_out(
        "absent",
        Some(meta),
        SessionMark::Unavailable("restore failed".into()),
    );
    assert!(hub.session_row("absent").is_none());
    audiences(&world, &["absent"]).await?;
    world.host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn missing_and_undecodable_documents_are_local_to_the_row() -> Result<()> {
    let world = World::new().await?;
    register(&world.fixture.state.hub, "new", "codex", false);
    audiences(&world, &["new"]).await?;
    world.fixture.add("bad", "codex", false).await;
    // Valid SQLite JSON, outside the range of serde_json numbers.
    world
        .store()
        .execute_for_test("UPDATE sessions SET mobile_review_state='[1e999]' WHERE id='bad'")
        .await?;
    audiences(&world, &["new", "bad"]).await?;
    world
        .store()
        .update_mobile_review_state("bad", &json!({"tabs": false}))
        .await?;
    audiences(&world, &["new", "bad"]).await?;
    world.host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn ahead_of_writer_keeps_previous_state_then_catches_up() -> Result<()> {
    let world = World::new().await?;
    let hub = &world.fixture.state.hub;
    let client = person(OWNER_ID, AdminRole::Viewer);
    let mut view = world.view(&client);
    let start = world.read(&mut view, None, 0).await?.through;
    hub.sync_apply(MOBILE, "one".into(), "setMode", &json!({"mode":"files"}))
        .map_err(anyhow::Error::msg)?;
    tokio::time::timeout(std::time::Duration::from_secs(2), view.changed()).await??;
    let public_only = world.read(&mut view, Some(start), 1).await?;
    assert!(
        public_only
            .messages
            .iter()
            .any(|m| matches!(m.as_ref(), Outbound::Usage { .. }))
    );
    assert!(!public_only.messages.iter().any(|m| matches!(
        m.as_ref(),
        Outbound::SyncPatch { .. } | Outbound::CallApproval { .. }
    )));
    let cold = world.read(&mut world.view(&client), None, 1).await?;
    assert!(
        matches!(cold.messages[0].as_ref(), Outbound::Sessions { sessions } if sessions.len()==1)
    );
    assert!(!cold.messages.iter().any(|m| matches!(
        m.as_ref(),
        Outbound::SyncPatch { .. } | Outbound::CallApproval { .. }
    )));
    world
        .store()
        .update_mobile_review_state(ID, &hub.sync_value(MOBILE))
        .await?;
    tokio::time::timeout(std::time::Duration::from_secs(2), view.changed()).await??;
    let catchup = world.read(&mut view, Some(public_only.through), 1).await?;
    assert_eq!(catchup.messages.len(), 2);
    assert!(matches!(
        catchup.messages[0].as_ref(),
        Outbound::CallApproval {
            approval: Some(_),
            ..
        }
    ));
    assert!(
        matches!(catchup.messages[1].as_ref(), Outbound::SyncPatch { confirmed, resync:false, .. } if confirmed.len()==1 && confirmed[0]=="one")
    );
    assert!(
        world
            .read(&mut view, Some(catchup.through), 1)
            .await?
            .messages
            .is_empty()
    );
    world.host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn publication_between_snapshot_and_read_remains_ready() -> Result<()> {
    let world = World::new().await?;
    let client = person(OWNER_ID, AdminRole::Viewer);
    let mut view = world.view(&client);
    let start = world.read(&mut view, None, 0).await?.through;
    view.commits.borrow_and_update();
    let earlier = public(1);
    let notices = world.notices(1)?;
    world.fixture.state.hub.broadcast_usage(public(2).usage);
    let first = view
        .read_global(&client, Some(start), world.store(), earlier, &notices)
        .await?;
    assert!(view.changed().now_or_never().is_some(), "lost usage wakeup");
    let second = world.read(&mut view, Some(first.through), 2).await?;
    assert!(
        second.messages.iter().any(
            |m| matches!(m.as_ref(), Outbound::Usage {snapshot} if snapshot == &public(2).usage)
        )
    );
    assert!(view.changed().now_or_never().is_none());
    world.host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn failed_read_keeps_the_consumed_wakeup() -> Result<()> {
    let world = World::new().await?;
    let client = person(OWNER_ID, AdminRole::Viewer);
    let mut view = world.view(&client);
    let start = world.read(&mut view, None, 0).await?.through;
    view.commits.borrow_and_update();
    world.fixture.state.hub.broadcast_usage(public(1).usage);
    tokio::time::timeout(std::time::Duration::from_secs(2), view.changed()).await??;
    let mut stale = world.notices(1)?;
    stale.receipt += 1;
    assert!(
        view.read_global(&client, Some(start), world.store(), public(1), &stale)
            .await
            .is_err()
    );
    assert_eq!(view.current.as_ref().unwrap().0, start);
    assert!(
        view.changed().now_or_never().is_some(),
        "lost failed-read wakeup"
    );
    let first = world.read(&mut view, Some(start), 1).await?;
    assert!(!first.messages.is_empty());
    assert!(view.changed().now_or_never().is_none());
    world.host.shutdown().await?;
    Ok(())
}
