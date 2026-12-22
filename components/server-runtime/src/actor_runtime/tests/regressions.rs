use super::*;
use crate::home_admission::{
    HomeAdmissionConfig, HomeAdmissionService, NetmapVerifier, NodeRole, SessionCreateRequest,
};

#[tokio::test]
async fn lease_expiring_during_k1_does_not_fence_other_actors() -> Result<()> {
    let root = tempdir()?;
    let host = open(root.path()).await?;
    // Supply a deterministic admission instant just before expiry. The
    // ledger clock at activation is already past the end of this lease.
    let admitted_now = now_ms() - 1000;
    let mut turn = request(1, "actor", "short", 0);
    turn.created_at_ms = admitted_now;
    turn.input["resources"] = json!([{"type":"bind","binding":{
        "bindingKey":"scope","kind":"tab","resourceId":"short","expiresAtMs":admitted_now+1,"metadata":{}
    }}]);
    for actor in ["matrix.core", "matrix.other"] {
        let error = host
            .turn(&request(1, actor, "forged", 0))
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "actor unavailable");
    }
    let context = Arc::new(turn::TurnContext::new(&turn, "default", true));
    let snapshot = envelope::snapshot(&host.ledger, &context, AUTH)?;
    let receipt = envelope::Admitted::new(
        host.cas(),
        context,
        snapshot,
        &turn.input,
        envelope::proposal(turn.input.clone())?,
        envelope::digest(&turn)?,
        admitted_now,
    )?
    .commit(&host.ledger, host.revoked.clone(), None)?;
    assert_eq!(receipt.revision, 1);
    assert_eq!(
        host.resource("actor", "scope", "short")
            .unwrap_err()
            .to_string(),
        "expired resource"
    );
    assert!(host.turn(&turn).await?.replay);
    host.turn(&request(1, "other", "live", 0)).await?;
    Ok(())
}

#[tokio::test]
async fn public_maintenance_backup_and_cancellation_release_holds_and_pins() -> Result<()> {
    let root = tempdir()?;
    let copy = tempdir()?;
    let host = Arc::new(open(root.path()).await?);
    host.turn(&intent(1, "unverifiable")).await?;
    let attempt = host.effect(AUTH, "send")?.attempt;
    host.cancel_never_sent(&attempt)?;
    assert!(host.cancel_never_sent(&attempt).is_err());
    let bill = host.settlement(AUTH, "send")?.unwrap();
    assert_eq!((bill.actual_minor, bill.refund_minor), (0, 10));
    assert_eq!(host.diagnostics()?.unsettled_effects, 0);
    let mut second = intent(1, "idempotent");
    second.actor = "second";
    second.op_id = "another";
    second.input["actorId"] = json!(second.actor);
    second.input["opId"] = json!(second.op_id);
    second.input["effects"][0]["effectId"] = json!("send-again");
    second.input["reservations"][0]["effectId"] = json!("send-again");
    host.turn(&second).await?;

    let age = |digest: &str| {
        fs::File::open(root.path().join("objects").join(digest))?
            .set_modified(SystemTime::now() - Duration::from_secs(8 * 86400))
    };
    let orphan = host.cas().stage(BLOB)?.digest().to_owned();
    age(&orphan)?;
    let mut backup = host.backup()?;
    backup.vacuum_into(&copy.path().join("home.sqlite3"))?;
    let held = host.maintain()?;
    assert!(held.checkpoint.checkpointed_frames > 0);
    assert_eq!(held.checkpoint.uncheckpointed_frames, 0);
    assert_eq!(held.orphans_collected, 0);
    drop(backup);
    assert_eq!(host.maintain()?.orphans_collected, 1);
    assert!(host.cas().read(&orphan).is_err());
    let restored = start(
        copy.path(),
        Startup::Restore { epoch_floor: 1 },
        EMPTY,
        Arc::default(),
    )
    .await?;
    assert_eq!(restored.effect(AUTH, "send")?.charged, Some(0));
    assert_eq!(restored.diagnostics()?.unsettled_effects, 1);

    let orphan = host.cas().stage(BLOB)?.digest().to_owned();
    age(&orphan)?;
    let (tx, rx) = tokio::sync::watch::channel(false);
    let worker = host
        .clone()
        .spawn_maintenance_loop(Duration::from_secs(60), rx)?;
    tokio::time::timeout(Duration::from_secs(5), async {
        while host.cas().read(&orphan).is_ok() {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    tx.send(true)?;
    worker.await?;
    Ok(())
}

#[tokio::test]
async fn admitted_sessions_run_on_the_same_writer_and_interoperate_on_reopen() -> Result<()> {
    let root = tempdir()?;
    let host = open(root.path()).await?;
    let create = SessionCreateRequest {
        create_request_id: "create",
        actor_id: "session",
        workspace: "workspace",
        day_key: "today",
        budget_minor: 4,
        created_at_ms: now_ms(),
    };
    let admitted = host.admit_session(AUTH.owner_scope, &create, AdmissionOrigin::LocalLoopback)?;
    assert_eq!(admitted.revision, 1);
    assert_eq!(
        host.effect(AUTH, &admitted.op_id)?.execution,
        ExecutionState::Prepared
    );
    let first = request(1, "session", "update", 1);
    assert_eq!(host.turn(&first).await?.revision, 2);
    host.turn(&request(1, "session", "next", 2)).await?;
    assert_eq!(
        *host.executor.snapshots.lock(),
        [json!(create), first.input["state"].clone()]
    );
    drop(host);

    let mut service = HomeAdmissionService::open(
        HomeAdmissionConfig {
            home_id: AUTH.owner_scope.into(),
            role: NodeRole::SessionHome,
            daily_budget_cap_minor: 10,
            wal_cap_frames: 1024,
        },
        root.path(),
        Startup::Live,
        EMPTY,
        NetmapVerifier::new(fixtures::pins(), NetmapFloorState::default(), |_| Ok(())),
    )?;
    let replay = service.admit_session(&create, AdmissionOrigin::LocalLoopback, now_ms())?;
    assert!(replay.replayed);
    assert_eq!(replay.receipt_id, admitted.receipt_id);
    let legacy = SessionCreateRequest {
        actor_id: "legacy",
        create_request_id: "older",
        ..create
    };
    service.admit_session(&legacy, AdmissionOrigin::LocalLoopback, now_ms())?;
    drop(service);

    let host = open(root.path()).await?;
    assert!(
        host.admit_session(AUTH.owner_scope, &legacy, AdmissionOrigin::LocalLoopback)?
            .replayed
    );
    host.turn(&request(3, "legacy", "resume", 1)).await?;
    assert_eq!(*host.executor.snapshots.lock(), [json!(legacy)]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn forced_drain_reexecutes_once_on_the_new_launch_for_swap_and_rollback() -> Result<()> {
    let root = tempdir()?;
    let host = open(root.path()).await?;
    for (launch, actor, op) in [(1, "first", "swap"), (2, "second", "rollback")] {
        host.executor.fail_launch.store(launch, Ordering::SeqCst);
        let turn = request(1, actor, op, 0);
        let (receipt, promotion) = tokio::join!(host.turn(&turn), async {
            host.executor.paused.notified().await;
            if launch == 1 {
                host.swap_generation(generation(&host, "green")?).await
            } else {
                host.rollback_to_lkg().await
            }
        });
        assert_eq!(
            promotion?.drain,
            Some(DrainOutcome::ForcedAfterTimeout {
                remaining_leases: 1
            })
        );
        let committed = receipt?;
        assert!(!committed.replay);
        assert_eq!(committed.revision, 1);
        assert_eq!(host.turn(&turn).await?.id, committed.id);
        assert_eq!(host.diagnostics()?.in_flight, 0);
    }
    assert_eq!(
        *host.executor.routes.lock(),
        vec![
            ("swap".into(), PoolColor::Blue, 1),
            ("swap".into(), PoolColor::Green, 2),
            ("rollback".into(), PoolColor::Green, 2),
            ("rollback".into(), PoolColor::Blue, 3)
        ]
    );
    assert_eq!(host.counts(), [2, 2, 2, 2, 2, 0, 0, 0, 0]);
    Ok(())
}

#[tokio::test]
async fn live_revocation_fences_k2_and_survives_a_cold_netmap() -> Result<()> {
    let root = tempdir()?;
    let host = open(root.path()).await?;
    host.apply_authenticated(fixtures::map(1))?;
    let phone = Authority {
        device: "phone",
        generation: 3,
        ..AUTH
    };
    let mut turn = intent(1, "idempotent");
    remote(&mut turn);
    host.turn(&turn).await?;
    let attempt = host.effect(phone, "send")?.attempt;
    let mut next = fixtures::map(2);
    next.revocations.push(NodeRevocation {
        node_id: "phone".into(),
        revoked_generation: 3,
    });
    assert_eq!(host.apply_authenticated(next)?, ["phone"]);
    assert!(host.effect(phone, "send").is_err());
    assert!(host.settlement(phone, "send").is_err());
    assert!(host.dispatch(phone, &attempt, unexpected).await.is_err());
    assert!(
        host.reconcile_retry(phone, &attempt, RetryProof::Idempotent)
            .is_err()
    );
    assert_eq!(
        host.effect(AUTH, "send")?.execution,
        ExecutionState::Prepared
    );
    drop(host);
    let host = open(root.path()).await?;
    assert!(host.effect(phone, "send").is_err());
    assert_eq!(
        host.effect(
            Authority {
                generation: 4,
                ..phone
            },
            "send"
        )?
        .execution,
        ExecutionState::Prepared
    );
    Ok(())
}

// Hold the writer on a blocking worker. The current-thread runtime must
// remain able to poll the operation and release the writer without a timer.
async fn while_writer_held(host: &Host, work: impl Future<Output = ()>) -> Result<()> {
    let ledger = host.ledger.clone();
    let (held, ready) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let holder = tokio::task::spawn_blocking(move || {
        ledger.write(WriteClass::Control, move |_| {
            held.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(())
        })
    });
    ready.await?;
    work.await;
    release.send(())?;
    holder.await??;
    Ok(())
}

#[tokio::test]
async fn contended_turn_and_dispatch_do_not_park_the_runtime() -> Result<()> {
    let root = tempdir()?;
    let host = open(root.path()).await?;
    let turn = intent(1, "idempotent");
    let mut update = std::pin::pin!(host.turn(&turn));
    while_writer_held(&host, async {
        assert!(futures::poll!(&mut update).is_pending());
    })
    .await?;
    update.await?;
    let attempt = host.send().attempt;
    let worker = std::thread::current().id();
    let (sent, response) = tokio::sync::oneshot::channel();
    let (started, sending) = tokio::sync::oneshot::channel();
    let mut dispatch = std::pin::pin!(host.dispatch(AUTH, &attempt, |_| async {
        started.send(()).unwrap();
        response.await?;
        assert_eq!(std::thread::current().id(), worker);
        Ok(BILL)
    }));
    while_writer_held(&host, async {
        assert!(futures::poll!(&mut dispatch).is_pending());
    })
    .await?;
    tokio::select! {
        result = &mut dispatch => panic!("dispatch finished before send: {result:?}"),
        ready = sending => ready?,
    }
    while_writer_held(&host, async {
        sent.send(()).unwrap();
        assert!(futures::poll!(&mut dispatch).is_pending());
    })
    .await?;
    assert_eq!(dispatch.await?.charged, Some(7));
    Ok(())
}

#[tokio::test]
async fn cancelled_dispatch_fences_claim_without_blocking_on_the_writer() -> Result<()> {
    let root = tempdir()?;
    let host = Arc::new(open(root.path()).await?);
    host.turn(&intent(1, "idempotent")).await?;
    let attempt = host.send().attempt;
    let (started, sending) = tokio::sync::oneshot::channel();
    let task = host.clone();
    let dispatch = tokio::spawn(async move {
        task.dispatch(AUTH, &attempt, |_| async {
            started.send(()).unwrap();
            std::future::pending().await
        })
        .await
    });
    sending.await?;
    while_writer_held(&host, async {
        dispatch.abort();
        assert!(dispatch.await.unwrap_err().is_cancelled());
    })
    .await?;
    tokio::time::timeout(Duration::from_secs(5), async {
        while host.send().execution != ExecutionState::WorkerLost {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    assert!(host.send().may_have_sent);
    assert_eq!(host.budget(), (10, 0));
    Ok(())
}
