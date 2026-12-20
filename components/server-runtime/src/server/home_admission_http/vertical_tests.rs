//! Exercise the HTTP surface and Pack APIs without reopening the Home.
use super::*;
use crate::{
    actor_ledger::{Authority, HomeWriter},
    actor_runtime::{TurnAdmission, tests as runtime},
    rich_packs::stream_broker::StreamBroker,
    server::secure_transport,
    store::Store,
};
use anyhow::Result;
use axum::middleware;

async fn unified() -> Result<(Router, Arc<runtime::Host>, Arc<Host>, TempDir)> {
    let dir = tempfile::tempdir()?;
    let hooks = Arc::new(Host::default());
    let storage = hooks.clone();
    let admission = TurnAdmission::new(
        "example.com",
        "https://example.com",
        vec![runtime::fixtures::owner_key()],
        NetmapFloorState::default(),
        move |next| storage.persist_floors(next),
    )?;
    let config = HomeAdmissionConfig {
        home_id: "local".into(),
        role: NodeRole::SessionHome,
        daily_budget_cap_minor: 10,
        wal_cap_frames: 1024,
    };
    let writer = HomeWriter::open(
        dir.path(),
        config.daily_budget_cap_minor,
        config.wal_cap_frames,
        Startup::Live,
        RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        },
    )?;
    let runtime = Arc::new(runtime::start_admitted(writer, admission).await?);
    let service =
        HomeAdmissionHttpService::from_actor_host(runtime.clone(), config, hooks.clone())?;
    let clock = hooks.clone();
    service.home.lock().await.clock = Box::new(move || {
        chrono::Utc::now()
            .timestamp_millis()
            .max(clock.now.load(Ordering::Relaxed))
    });
    let store = Store::connect("sqlite::memory:", dir.path().join("artifacts")).await?;
    let transport =
        secure_transport::SecureTransport::new(store, vec!["https://example.com".into()])?;
    let app = routes()
        .layer(Extension(Arc::new(service)))
        .layer(middleware::from_fn_with_state(
            Arc::new(transport),
            secure_transport::enforce,
        ));
    call(
        &app,
        REVOKE,
        LocalLoopback,
        hooks.signed(fixtures::map(1)),
        Code::OK,
    )
    .await;
    Ok((app, runtime, hooks, dir))
}

#[tokio::test]
async fn http_admission_turn_and_stream_share_the_writer_and_cas() -> Result<()> {
    let (app, host, _, _dir) = unified().await?;
    let phone = peer("phone", 3);
    let mut receipt = call(
        &app,
        SESSIONS,
        phone.clone(),
        payload("first"),
        Code::CREATED,
    )
    .await;
    assert_eq!(receipt["replayed"], false);
    assert_eq!(receipt["revision"], 1);
    assert_eq!(receipt["home_id"], "local");
    assert_eq!(receipt["actor_id"], "first");
    receipt["replayed"] = json!(true);
    assert_eq!(
        call(&app, SESSIONS, phone.clone(), payload("first"), Code::OK).await,
        receipt
    );
    let actor = receipt["actor_id"].as_str().unwrap();
    let mut turn = runtime::request(host.diagnostics()?.epoch, actor, "open-stream", 1);
    turn.owner_scope = receipt["home_id"].as_str().unwrap();
    runtime::remote(&mut turn);
    let object = host.cas().stage(b"input")?;
    turn.input["objects"] = json!([{"sha256": object.digest(), "sizeBytes":5}]);
    turn.input["resources"] = json!([{"type":"bind","binding":{
        "bindingKey":"output","kind":"stream","resourceId":"stream/1",
        "expiresAtMs":turn.created_at_ms+60_000,"metadata":{}
    }}]);
    let committed = host.turn(&turn).await?;
    assert_eq!(committed.revision, 2);
    assert!(!committed.replay);
    assert_eq!(host.scalar("SELECT receipt FROM log_objects"), committed.id);
    assert_eq!(host.scalar("SELECT refcount FROM objects"), 1);

    let binding = host.resource(actor, "output", "stream/1")?;
    let mut stream = StreamBroker::adopt(host.as_ref(), binding.clone(), 64)?;
    let frames = host.diagnostics()?.wal_frames;
    stream.append(&binding, b"hello ")?;
    stream.append(&binding, b"world")?;
    assert_eq!(stream.read(&binding)?, b"hello world");
    assert_eq!(host.diagnostics()?.wal_frames, frames);
    let sealed = stream.finalize_to_cas(host.cas(), &binding)?;
    assert_eq!(host.cas().read(sealed.digest())?, b"hello world");
    assert!(host.validate_binding(&binding).is_err());

    let mut changed = payload("first");
    changed["workspace"] = json!("other");
    call(&app, SESSIONS, phone.clone(), changed, Code::CONFLICT).await;
    call(
        &app,
        SESSIONS,
        phone,
        payload("second"),
        Code::TOO_MANY_REQUESTS,
    )
    .await;
    Ok(())
}

#[tokio::test]
async fn http_revocation_fences_admission_turns_and_k2() -> Result<()> {
    let (app, host, hooks, _dir) = unified().await?;
    let phone = peer("phone", 3);
    let receipt = call(
        &app,
        SESSIONS,
        phone.clone(),
        payload("first"),
        Code::CREATED,
    )
    .await;
    let auth = Authority {
        owner_scope: "local",
        device: "phone",
        generation: 3,
    };
    let op = receipt["op_id"].as_str().unwrap();
    let attempt = host.effect(auth, op)?.attempt;
    let mut turn = runtime::request(host.diagnostics()?.epoch, "first", "before", 1);
    turn.owner_scope = auth.owner_scope;
    runtime::remote(&mut turn);
    assert_eq!(host.turn(&turn).await?.revision, 2);
    assert_eq!(
        call(&app, STATUS, phone.clone(), Value::Null, Code::OK).await["netmap_generation"],
        1
    );
    assert_eq!(
        call(
            &app,
            REVOKE,
            LocalLoopback,
            hooks.signed(revocation()),
            Code::OK
        )
        .await,
        json!({"disconnected":["phone"]})
    );
    assert_eq!(
        host.scalar("SELECT generation FROM revoked WHERE device='phone'"),
        3
    );
    for conflict in [fixtures::map(1), fixtures::map(2)] {
        assert_eq!(
            call(
                &app,
                REVOKE,
                LocalLoopback,
                hooks.signed(conflict),
                Code::CONFLICT
            )
            .await,
            json!({"error":"netmap_conflict"})
        );
    }
    assert_eq!(*hooks.disconnected.lock(), ["phone"]);
    call(&app, STATUS, phone.clone(), Value::Null, Code::FORBIDDEN).await;
    call(&app, SESSIONS, phone, payload("first"), Code::FORBIDDEN).await;
    assert!(matches!(
        host.turn(&turn)
            .await
            .unwrap_err()
            .downcast_ref::<AdmissionError>(),
        Some(AdmissionError::PeerRevoked)
    ));
    let mut next = runtime::request(turn.home_epoch, "first", "after", 2);
    next.owner_scope = auth.owner_scope;
    runtime::remote(&mut next);
    assert!(matches!(
        host.turn(&next)
            .await
            .unwrap_err()
            .downcast_ref::<AdmissionError>(),
        Some(AdmissionError::PeerRevoked)
    ));
    assert!(host.effect(auth, op).is_err());
    assert!(host.settlement(auth, op).is_err());
    assert!(
        host.dispatch(auth, &attempt, |_| async { panic!("revoked dispatch") })
            .await
            .is_err()
    );
    assert_eq!(host.scalar("SELECT count(*) FROM log"), 2);
    Ok(())
}

#[tokio::test]
async fn runtime_preserves_disconnects_on_persistence_failure() -> Result<()> {
    let (app, host, hooks, _dir) = unified().await?;
    let update = hooks.signed(revocation());
    hooks.fail_write.store(true, Ordering::Relaxed);
    assert_eq!(
        call(
            &app,
            REVOKE,
            LocalLoopback,
            update.clone(),
            Code::SERVICE_UNAVAILABLE
        )
        .await,
        json!({"error":"home_unavailable"})
    );
    hooks.fail_write.store(false, Ordering::Relaxed);
    call(
        &app,
        STATUS,
        peer("phone", 3),
        Value::Null,
        Code::SERVICE_UNAVAILABLE,
    )
    .await;
    assert!(hooks.disconnected.lock().is_empty());
    assert_eq!(
        call(&app, REVOKE, LocalLoopback, update, Code::OK).await,
        json!({"disconnected":["phone"]})
    );
    assert_eq!(
        host.scalar("SELECT generation FROM revoked WHERE device='phone'"),
        3
    );
    Ok(())
}

#[tokio::test]
async fn status_clock_floor_also_fences_runtime_after_clock_rollback() -> Result<()> {
    let (app, host, hooks, _dir) = unified().await?;
    call(
        &app,
        STATUS,
        peer("worker", 1),
        Value::Null,
        Code::FORBIDDEN,
    )
    .await;
    let expired = fixtures::map(1).not_after_ms + 1;
    hooks.now.store(expired, Ordering::Relaxed);
    call(
        &app,
        STATUS,
        peer("phone", 3),
        Value::Null,
        Code::SERVICE_UNAVAILABLE,
    )
    .await;
    assert_eq!(hooks.persisted.lock().highest_observed_ms, expired);
    hooks.now.store(0, Ordering::Relaxed);
    let mut turn = runtime::request(host.diagnostics()?.epoch, "first", "after", 0);
    runtime::remote(&mut turn);
    assert!(matches!(
        host.turn(&turn)
            .await
            .unwrap_err()
            .downcast_ref::<AdmissionError>(),
        Some(AdmissionError::RemoteAuthStale)
    ));
    Ok(())
}
