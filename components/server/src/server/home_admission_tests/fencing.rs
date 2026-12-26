use super::*;

#[tokio::test]
async fn pending_fence_waits_for_original_store() {
    let fixture = Fixture::new(Arc::new(agent_api::Bridge)).await;
    let state = &fixture.state;
    enroll(state).await;
    let bytes = settings(fixture._root.path());
    // Stop after the durable floor, before either revocation commits.
    let interrupted: Disconnect = Arc::new(|_| anyhow::bail!("interrupted"));
    let service = from_bytes(&bytes, interrupted).await.unwrap();
    assert_eq!(
        post_revocations(state, service, 3).await,
        StatusCode::SERVICE_UNAVAILABLE
    );

    let mut other = Fixture::new(Arc::new(agent_api::Bridge)).await;
    let empty = Arc::get_mut(&mut other.state).unwrap().store.take();
    assert!(
        from_bytes(&bytes, home_disconnect(&other.state))
            .await
            .is_err()
    );
    Arc::get_mut(&mut other.state).unwrap().store = empty;
    assert!(
        from_bytes(&bytes, home_disconnect(&other.state))
            .await
            .is_err()
    );
    assert_fenced(state, false).await;

    drop(from_bytes(&bytes, home_disconnect(state)).await.unwrap());
    assert_fenced(state, true).await;
    // Once acknowledged, a restart must not fence a new enrollment.
    enroll_machine(state, 11).await;
    drop(from_bytes(&bytes, home_disconnect(state)).await.unwrap());
    assert_machine_fenced(state, false).await;
}

#[tokio::test]
async fn pending_fence_requires_known_identity() {
    let fixture = Fixture::new(Arc::new(agent_api::Bridge)).await;
    let state = &fixture.state;
    assert!(fence_revoked_peers(state, &["peer".into()]).await.is_err());
    assert!(fence_revoked_peers(state, &[DEVICE.into()]).await.is_err());
}

#[tokio::test]
async fn completed_fences_allow_recovery() {
    let mut fixture = Fixture::new(Arc::new(agent_api::Bridge)).await;
    let state = &fixture.state;
    enroll(state).await;
    for id in ["peer", DEVICE, "local"] {
        for _ in 0..2 {
            fence_revoked_peers(state, &[id.into()]).await.unwrap();
        }
    }
    assert_fenced(state, true).await;
    Arc::get_mut(&mut fixture.state).unwrap().store = None;
    let bytes = settings(fixture._root.path());
    drop(
        from_bytes(&bytes, home_disconnect(&fixture.state))
            .await
            .unwrap(),
    );
}

#[tokio::test]
async fn unknown_peer_does_not_prevent_other_fences() {
    let fixture = Fixture::new(Arc::new(agent_api::Bridge)).await;
    let state = &fixture.state;
    enroll(state).await;
    let ids = ["unknown".into(), "peer".into(), DEVICE.into()];
    assert!(fence_revoked_peers(state, &ids).await.is_err());
    assert_fenced(state, true).await;
    fence_revoked_peers(state, &ids[1..]).await.unwrap();
}
