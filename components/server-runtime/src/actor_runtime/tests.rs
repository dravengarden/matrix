use super::*;
mod driver;
pub(crate) mod notices;
mod regressions;
mod rust_actor;
mod session_actor;
mod session_lane;
mod until_empty;
use crate::actor_ledger::{
    Attempt, Authority, Effect, EffectOutcome, ExecutionState, Source, Startup,
};
use matrix_codeact_runtime::bluegreen_pool::{
    MultithreadProbe, PoolColor, PoolError, WorkerdCommandSpec,
};
use matrix_server_auth::netmap::{NetmapFloorState, NodeRevocation};
use serde_json::json;
use std::{
    fs,
    path::Path,
    process::Command,
    time::{Duration, SystemTime},
};
use tempfile::tempdir;
use tokio::sync::Notify;
pub(crate) use until_empty::Forward;

pub(crate) mod fixtures {
    include!("../home_admission/tests/fixtures.rs");

    pub(crate) fn owner_key() -> Vec<u8> {
        let _ = pins();
        decode(OWNER)
    }
}

const EMPTY: RecoveryEvidence<'static> = RecoveryEvidence {
    deleted: &[],
    revoked: &[],
};
const AUTH: Authority<'static> = Authority {
    owner_scope: "owner/session",
    device: "matrix.local-loopback",
    generation: 1,
};
const BLOB: &[u8] = b"immutable";
const BILL: DispatchReceipt = DispatchReceipt {
    outcome: EffectOutcome::Applied,
    actual_minor: 7,
};

pub(crate) struct Backend(Arc<Notify>);
impl MultithreadProbe for Backend {
    fn supports_multithreaded(&self) -> bool {
        true
    }
}
impl PoolBackend for Backend {
    async fn spawn_candidate(
        &self,
        _: &PoolInstance,
        command: &WorkerdCommandSpec,
    ) -> Result<(), String> {
        assert!(command.args.iter().any(|a| a == "--multithreaded"));
        Ok(())
    }
    async fn preflight_health(&self, _: &PoolInstance) -> Result<(), String> {
        Ok(())
    }
    async fn terminate_instance(&self, _: &PoolInstance) {
        self.0.notify_waiters();
    }
}

#[derive(Default)]
pub(crate) struct Executor {
    paused: Notify,
    terminated: Arc<Notify>,
    fail_launch: std::sync::atomic::AtomicU64,
    snapshots: Mutex<Vec<Value>>,
    resume: Notify,
    routes: Mutex<Vec<(String, PoolColor, u64)>>,
}
impl ActorPackExecutor for Executor {
    async fn execute(
        &self,
        instance: &PoolInstance,
        snapshot: &ActorSnapshot,
        op: &str,
        input: &Value,
    ) -> Result<Value> {
        self.routes
            .lock()
            .push((op.into(), instance.color, instance.launch_id));
        self.snapshots.lock().push(snapshot.state.clone());
        if instance.launch_id == self.fail_launch.load(Ordering::SeqCst) {
            self.paused.notify_one();
            self.terminated.notified().await;
            anyhow::bail!("workerd terminated");
        }
        if op.starts_with("pause") || input["payload"] == "pause" {
            self.paused.notify_one();
            self.resume.notified().await;
        }
        tokio::task::yield_now().await;
        ProposalExecutor
            .execute(instance, snapshot, op, input)
            .await
    }
}
pub(crate) type Host = ActorRuntimeHost<Backend, Executor>;

fn generation(host: &Host, name: &str) -> Result<PoolGenerationSpec> {
    let publish = |part: &str| -> Result<String> {
        Ok(host
            .cas()
            .stage(format!("{name}-{part}").as_bytes())?
            .digest()
            .to_owned())
    };
    Ok(PoolGenerationSpec {
        generation_id: crate::digest::hex_sha256(name.as_bytes()),
        bundle_cas_digest: publish("bundle")?,
        skills_manifest_cas_digest: publish("skills")?,
        mcp_bindings_cas_digest: publish("mcp")?,
        memory_mb: 64,
        drain_timeout: Duration::from_secs(10),
        preflight_timeout: Duration::from_secs(1),
        extra_args: vec![],
    })
}

async fn start(
    path: &Path,
    startup: Startup,
    evidence: RecoveryEvidence<'_>,
    floors: Arc<Mutex<NetmapFloorState>>,
) -> Result<Host> {
    let writer = HomeWriter::open(path, 10, 1024, startup, evidence)?;
    let current = floors.lock().clone();
    let admission = TurnAdmission::new(
        "example.com",
        "https://example.com",
        vec![fixtures::owner_key()],
        current,
        move |state| {
            *floors.lock() = state.clone();
            Ok(())
        },
    )?;
    start_admitted(writer, admission).await
}

pub(crate) async fn start_admitted(writer: HomeWriter, admission: TurnAdmission) -> Result<Host> {
    let executor = Executor::default();
    let backend = Backend(executor.terminated.clone());
    let host = Host::new(writer, admission, backend, 128, executor);
    host.swap_generation(generation(&host, "blue")?).await?;
    Ok(host)
}

pub(crate) async fn open(path: &Path) -> Result<Host> {
    start(path, Startup::Live, EMPTY, Arc::default()).await
}

pub(crate) fn request<'a>(epoch: i64, actor: &'a str, op: &'a str, version: i64) -> Turn<'a> {
    Turn {
        actor,
        component: None,
        delivery: None,
        source: Source::Host,
        owner_scope: AUTH.owner_scope,
        origin: AdmissionOrigin::LocalLoopback,
        home_epoch: epoch,
        op_id: op,
        created_at_ms: now_ms(),
        priority: TransitionPriority::Foreground,
        input: json!({"actorId":actor,"opId":op,"expectedVersion":version,"state":{"value":1},
            "events":[{"event":"commit"}],"messages":[{"recipient":"next","payload":1}],
            "wakes":[{"atMs":500,"payload":"tick"}],"effects":[],"reservations":[],"resources":[],"objects":[]}),
    }
}

fn intent(epoch: i64, class: &str) -> Turn<'static> {
    let mut turn = request(epoch, "actor", "op", 0);
    turn.input["effects"] = json!([{"effectId":"send","class":class,"payload":"external"}]);
    turn.input["reservations"] = json!([{"effectId":"send","reservedMinor":10}]);
    turn
}
fn reference(turn: &mut Turn<'_>) {
    turn.input["objects"] =
        json!([{"sha256":crate::digest::hex_sha256(BLOB),"sizeBytes":BLOB.len()}]);
}

impl Host {
    pub(crate) fn writer_locked(&self) -> bool {
        self.admission.is_locked()
    }

    pub(crate) fn scalar(&self, sql: &str) -> i64 {
        self.ledger
            .read(|db| Ok(db.query_row(sql, [], |r| r.get(0))?))
            .unwrap()
    }
    fn budget(&self) -> (i64, i64) {
        (
            self.scalar("SELECT coalesce(sum(reserved),0) FROM budget"),
            self.scalar("SELECT coalesce(sum(settled),0) FROM budget"),
        )
    }
    fn counts(&self) -> [i64; 9] {
        [
            "actors",
            "log",
            "seen_ops",
            "messages",
            "wakes",
            "effects",
            "budget",
            "objects",
            "log_objects",
        ]
        .map(|table| self.scalar(&format!("SELECT count(*) FROM {table}")))
    }
    fn send(&self) -> Effect {
        self.effect(AUTH, "send").unwrap()
    }
}

pub(super) fn crash_at(point: CrashPoint) {
    if std::env::var("MATRIX_ACTOR_TEST_POINT").ok() == Some(format!("{point:?}")) {
        std::process::exit(73);
    }
}

#[tokio::test]
async fn crash_child() -> Result<()> {
    let Some(path) = std::env::var_os("MATRIX_ACTOR_TEST_HOME") else {
        return Ok(());
    };
    let path = Path::new(&path);
    let host = open(path).await?;
    let mut turn = intent(1, "unverifiable");
    reference(&mut turn);
    host.cas().stage(BLOB)?;
    host.turn(&turn).await?;
    host.dispatch(AUTH, &host.send().attempt, |effect| async move {
        assert!(effect.may_have_sent);
        fs::write(path.join("sent"), effect.payload)?;
        Ok(BILL)
    })
    .await?;
    panic!("injection missed")
}

async fn unexpected(_: Effect) -> Result<DispatchReceipt> {
    panic!("blind dispatch")
}

#[tokio::test]
async fn intent_dispatch_and_receipt_survive_process_loss() -> Result<()> {
    use CrashPoint::*;
    for point in [
        BeforeCommit,
        AfterCommit,
        BeforeSend,
        AfterSend,
        BeforeSettle,
        AfterSettle,
    ] {
        let dir = tempdir()?;
        let status = Command::new(std::env::current_exe()?)
            .args(["--exact", "actor_runtime::tests::crash_child"])
            .env("MATRIX_ACTOR_TEST_HOME", dir.path())
            .env("MATRIX_ACTOR_TEST_POINT", format!("{point:?}"))
            .status()?;
        assert_eq!(status.code(), Some(73), "{point:?}");
        let host = open(dir.path()).await?;
        assert_eq!(
            dir.path().join("sent").exists(),
            matches!(point, AfterSend | BeforeSettle | AfterSettle)
        );
        if point == BeforeCommit {
            assert_eq!(host.counts(), [0; 9]);
            continue;
        }
        assert_eq!(host.counts(), [1; 9]);
        assert_eq!(host.cas().read(&crate::digest::hex_sha256(BLOB))?, BLOB);
        let e = host.send();
        assert_eq!(
            host.budget(),
            if point == AfterSettle {
                (0, 7)
            } else {
                (10, 0)
            }
        );
        let charge = match point {
            AfterCommit => {
                assert!(!e.may_have_sent);
                host.dispatch(AUTH, &e.attempt, |_| async { Ok(BILL) })
                    .await?;
                7
            }
            AfterSettle => {
                assert_eq!(
                    host.dispatch(AUTH, &e.attempt, unexpected).await?.charged,
                    Some(7)
                );
                7
            }
            _ => {
                assert!(e.may_have_sent);
                assert_eq!(
                    (e.execution, e.outcome),
                    (ExecutionState::Abandoned, EffectOutcome::Unknown)
                );
                assert!(host.dispatch(AUTH, &e.attempt, unexpected).await.is_err());
                assert!(
                    host.reconcile_retry(AUTH, &e.attempt, RetryProof::Idempotent)
                        .is_err()
                );
                assert!(host.settle_with_evidence(&e.attempt, BILL, "").is_err());
                host.settle_with_evidence(
                    &e.attempt,
                    DispatchReceipt {
                        actual_minor: 13,
                        ..BILL
                    },
                    "external/1",
                )?;
                13
            }
        };
        assert!(
            host.settle_with_evidence(&e.attempt, BILL, "duplicate")
                .is_err()
        );
        drop(host);
        let reopened = open(dir.path()).await?;
        assert_eq!(reopened.budget(), (0, charge));
        assert_eq!(reopened.send().charged, Some(charge));
        let bill = reopened.settlement(AUTH, "send")?.unwrap();
        assert_eq!(
            (bill.refund_minor, bill.overrun_minor),
            if charge == 7 { (3, 0) } else { (0, 3) }
        );
        assert_eq!(reopened.diagnostics()?.unsettled_effects, 0);
    }
    Ok(())
}

#[tokio::test]
async fn restore_pre_delete_snapshot_never_resurrects_or_proves_non_dispatch() -> Result<()> {
    let live = tempdir()?;
    let backup = tempdir()?;
    let home = open(live.path()).await?;
    let mut first = intent(1, "unverifiable");
    home.turn(&first).await?;
    home.backup()?
        .vacuum_into(&backup.path().join("home.sqlite3"))?;
    home.dispatch(AUTH, &home.send().attempt, |_| async { Ok(BILL) })
        .await?;
    const DELETED: RecoveryEvidence<'static> = RecoveryEvidence {
        deleted: &["actor"],
        revoked: &[],
    };
    home.replay_journal(DELETED)?;
    assert!(home.turn(&first).await.is_err());
    drop(home);
    let restarted = open(live.path()).await?;
    first.home_epoch = 2;
    assert!(restarted.turn(&first).await.is_err());
    assert!(
        restarted
            .turn(&request(2, "actor", "later", 1))
            .await
            .is_err()
    );
    let restored = start(
        backup.path(),
        Startup::Restore { epoch_floor: 2 },
        DELETED,
        Arc::default(),
    )
    .await?;
    first.home_epoch = 3;
    assert!(restored.turn(&first).await.is_err());
    assert!(
        restored
            .turn(&request(3, "actor", "fresh", 1))
            .await
            .is_err()
    );
    assert_eq!(restored.scalar("SELECT count(*) FROM effects WHERE execution='Abandoned' AND outcome='Unknown' AND may_have_sent=1"),1);
    assert_eq!(restored.budget(), (10, 0));
    assert!(
        restored
            .dispatch(
                AUTH,
                &Attempt {
                    effect_id: "send".into(),
                    home_epoch: 3,
                    attempt_generation: 0
                },
                unexpected
            )
            .await
            .is_err()
    );
    assert!(restored.executor.routes.lock().is_empty());
    Ok(())
}

#[tokio::test]
async fn duplicate_operations_race_replay_conflict_and_expire_by_scope() -> Result<()> {
    let root = tempdir()?;
    let host = open(root.path()).await?;
    let mut original = intent(1, "idempotent");
    let mut changed = intent(1, "idempotent");
    changed.input["effects"][0]["payload"] = json!("different");
    let (one, two, other) = tokio::join!(
        host.turn(&original),
        host.turn(&original),
        host.turn(&changed)
    );
    // Blocking workers can commit in either order. Exactly one payload
    // wins, and every request for the other payload must conflict.
    let one = match other {
        Ok(winner) => {
            assert_eq!(one.unwrap_err().to_string(), "operation conflict");
            assert_eq!(two.unwrap_err().to_string(), "operation conflict");
            std::mem::swap(&mut original, &mut changed);
            assert!(!winner.replay);
            let replay = host.turn(&original).await?;
            assert!(replay.replay);
            assert_eq!(winner.id, replay.id);
            winner
        }
        Err(error) => {
            assert_eq!(error.to_string(), "operation conflict");
            let (one, two) = (one?, two?);
            assert_eq!(one.id, two.id);
            assert_ne!(one.replay, two.replay);
            one
        }
    };
    drop(host);
    let host = open(root.path()).await?;
    original.home_epoch = 2;
    changed.home_epoch = 2;
    let replay = host.turn(&original).await?;
    assert!(replay.replay);
    assert_eq!((replay.id, replay.revision), (one.id, one.revision));
    assert_eq!(
        host.turn(&changed).await.unwrap_err().to_string(),
        "operation conflict"
    );
    assert_eq!(host.counts(), [1, 1, 1, 1, 1, 1, 1, 0, 0]);
    assert_eq!(host.budget(), (10, 0));
    assert!(host.executor.routes.lock().is_empty());
    original.created_at_ms -= 31 * fixtures::DAY;
    assert!(host.turn(&original).await.is_err());
    let mut distinct = request(2, "second", "op", 0);
    distinct.owner_scope = "other/session";
    assert!(!host.turn(&distinct).await?.replay);
    Ok(())
}

#[tokio::test]
async fn stale_epoch_and_delayed_attempts_cannot_change_state_or_budget() -> Result<()> {
    for (class, proof, bad) in [
        ("idempotent", RetryProof::Idempotent, RetryProof::NotApplied),
        (
            "authoritative",
            RetryProof::NotApplied,
            RetryProof::Idempotent,
        ),
    ] {
        let dir = tempdir()?;
        let host = open(dir.path()).await?;
        host.turn(&intent(1, class)).await?;
        let mut stale = request(1, "actor", "update", 1);
        reference(&mut stale);
        host.cas().stage(BLOB)?;
        let previous = host.send().attempt;
        let failed = host
            .dispatch(AUTH, &previous, |_| async { anyhow::bail!("worker lost") })
            .await;
        assert!(failed.is_err());
        let old = host.send().attempt;
        assert_eq!(host.send().execution, ExecutionState::WorkerLost);
        drop(host);
        let host = open(dir.path()).await?;
        assert_eq!(
            host.turn(&stale).await.unwrap_err().to_string(),
            "stale Home epoch"
        );
        assert!(host.dispatch(AUTH, &old, unexpected).await.is_err());
        assert!(host.reconcile_retry(AUTH, &old, proof).is_err());
        assert!(host.reconcile_receipt(&old, BILL).is_err());
        let current = host.send().attempt;
        assert!(host.reconcile_retry(AUTH, &current, bad).is_err());
        host.reconcile_retry(AUTH, &current, proof)?;
        let settled = host
            .dispatch(AUTH, &current, |next| {
                assert_eq!(
                    next.attempt.attempt_generation,
                    current.attempt_generation + 1
                );
                assert!(host.worker_lost(&current).is_err());
                assert!(host.reconcile_receipt(&current, BILL).is_err());
                assert_eq!(host.budget(), (10, 0));
                std::future::ready(Ok(BILL))
            })
            .await?;
        assert_eq!(settled.charged, Some(7));
        assert_eq!(host.counts(), [1, 1, 1, 1, 1, 1, 1, 0, 0]);
        assert_eq!(host.budget(), (0, 7));
    }
    Ok(())
}

#[tokio::test]
async fn cas_digest_before_database_and_pins_across_collection() -> Result<()> {
    let dir = tempdir()?;
    let host = open(dir.path()).await?;
    let mut turn = intent(1, "idempotent");
    reference(&mut turn);
    let digest = crate::digest::hex_sha256(BLOB);
    let path = dir.path().join("objects").join(&digest);
    let frames = host.diagnostics()?.wal_frames;
    assert!(host.turn(&turn).await.is_err());
    fs::write(&path, b"corrupted")?;
    assert_eq!(
        host.turn(&turn).await.unwrap_err().to_string(),
        "CAS digest mismatch"
    );
    assert_eq!(host.counts(), [0; 9]);
    assert_eq!(host.diagnostics()?.wal_frames, frames);
    fs::remove_file(&path)?;
    host.cas().stage(BLOB)?;
    let age = |days: u64| {
        fs::File::open(&path)?.set_modified(SystemTime::now() - Duration::from_secs(days * 86400))
    };
    age(6)?;
    assert_eq!(host.maintain()?.orphans_collected, 0);
    age(8)?;
    let cas = host.cas().clone();
    let racing = std::thread::spawn(move || cas.stage(BLOB));
    host.maintain()?;
    let pin = racing.join().unwrap()?;
    age(8)?;
    assert_eq!(host.maintain()?.orphans_collected, 0);
    host.turn(&turn).await?;
    drop(pin);
    drop(host);
    let host = open(dir.path()).await?;
    age(8)?;
    assert_eq!(host.maintain()?.orphans_collected, 0);
    assert_eq!(host.cas().read(&digest)?, BLOB);
    assert_eq!(host.scalar("SELECT refcount FROM objects"), 1);
    Ok(())
}

pub(crate) fn remote(turn: &mut Turn<'_>) {
    turn.origin = AdmissionOrigin::RemotePeer {
        peer_node_id: "phone",
        presentation_generation: 3,
    };
}

#[tokio::test]
async fn revoked_peer_fenced_before_commit_and_after_restore() -> Result<()> {
    let live = tempdir()?;
    let backup = tempdir()?;
    let floors = Arc::default();
    let host = start(live.path(), Startup::Live, EMPTY, Arc::clone(&floors)).await?;
    let map = fixtures::map(1);
    host.apply_authenticated(map.clone())?;
    let mut accepted = request(1, "peer", "allowed", 0);
    remote(&mut accepted);
    host.turn(&accepted).await?;
    host.backup()?
        .vacuum_into(&backup.path().join("home.sqlite3"))?;
    let mut pending = request(1, "peer", "pause-revoked", 1);
    remote(&mut pending);
    let (result, ()) = tokio::join!(host.turn(&pending), async {
        host.executor.paused.notified().await;
        let mut next = fixtures::map(2);
        next.revocations.push(NodeRevocation {
            node_id: "phone".into(),
            revoked_generation: 3,
        });
        assert_eq!(host.apply_authenticated(next).unwrap(), ["phone"]);
        host.executor.resume.notify_one();
    });
    assert!(result.is_err());
    let mut denied = intent(1, "unverifiable");
    remote(&mut denied);
    assert!(host.turn(&denied).await.is_err());
    assert_eq!(host.executor.routes.lock().len(), 2);
    drop(host);
    let host = start(
        backup.path(),
        Startup::Restore { epoch_floor: 1 },
        EMPTY,
        floors,
    )
    .await?;
    assert!(host.apply_authenticated(map).is_err());
    host.apply_authenticated(fixtures::map(3))?;
    denied.home_epoch = 2;
    accepted.home_epoch = 2;
    assert!(host.turn(&denied).await.is_err());
    assert!(host.turn(&accepted).await.is_err());
    assert!(host.executor.routes.lock().is_empty());
    assert_eq!(host.counts(), [1, 1, 1, 1, 1, 0, 0, 0, 0]);
    Ok(())
}

#[tokio::test]
async fn blue_green_drains_active_turns_and_consumes_lkg_once() -> Result<()> {
    let dir = tempdir()?;
    let host = open(dir.path()).await?;
    let blue = generation(&host, "blue")?;
    let green = generation(&host, "green")?;
    let paused = request(1, "first", "pause-blue", 0);
    let (blue_turn, swap, green_turn) = tokio::join!(
        host.turn(&paused),
        async {
            host.executor.paused.notified().await;
            assert_eq!(host.diagnostics()?.in_flight, 1);
            host.swap_generation(green.clone()).await
        },
        async {
            while !host.first().pool.diagnostics().draining {
                tokio::task::yield_now().await;
            }
            let diag = host.diagnostics()?;
            assert_eq!(diag.active_generation, Some(green.generation_id.clone()));
            assert_eq!(diag.lkg_generation, Some(blue.generation_id.clone()));
            assert_eq!(diag.in_flight, 1);
            let result = host.turn(&request(1, "second", "on-green", 0)).await;
            host.executor.resume.notify_one();
            result
        }
    );
    assert_ne!(blue_turn?.id, green_turn?.id);
    assert_eq!(swap?.drain, Some(DrainOutcome::Clean));
    let rollback = host.rollback_to_lkg().await?;
    assert_eq!(rollback.generation_id, blue.generation_id);
    assert_eq!(rollback.drain, Some(DrainOutcome::Clean));
    assert_eq!(
        host.rollback_to_lkg()
            .await
            .unwrap_err()
            .downcast::<PoolError>()?,
        PoolError::NoRollbackTarget
    );
    host.turn(&request(1, "first", "back", 1)).await?;
    assert_eq!(
        *host.executor.routes.lock(),
        vec![
            ("pause-blue".into(), PoolColor::Blue, 1),
            ("on-green".into(), PoolColor::Green, 2),
            ("back".into(), PoolColor::Blue, 3)
        ]
    );
    assert_eq!(host.scalar("SELECT count(*) FROM log"), 3);
    assert_eq!(host.diagnostics()?.in_flight, 0);
    assert_eq!(host.shutdown().await?, Some(DrainOutcome::Clean));
    Ok(())
}

#[tokio::test]
async fn resource_changes_follow_k1_and_fence_late_cleanup() -> Result<()> {
    let root = tempdir()?;
    let host = open(root.path()).await?;
    let mut bind = request(1, "actor", "bind", 0);
    let expires = now_ms() + 60_000;
    bind.input["resources"] = json!([{"type":"bind","binding":{
        "bindingKey":"scope","kind":"tab","resourceId":"tab/1","expiresAtMs":expires,"metadata":{}
    }}]);
    host.turn(&bind).await?;
    let old = host.resource("actor", "scope", "tab/1")?;
    assert!(host.resource("other", "scope", "tab/1").is_err());
    assert!(host.turn(&bind).await?.replay);
    let renewed = host.renew(&old, expires + 60_000)?;
    let mut release = request(1, "actor", "release", 1);
    release.input["resources"] =
        json!([{"type":"release","bindingKey":"scope","resourceId":"tab/1","generation":1}]);
    reference(&mut release);
    assert!(host.turn(&release).await.is_err());
    host.validate_binding(&renewed)?;
    host.cas().stage(BLOB)?;
    host.turn(&release).await?;
    assert!(host.validate_binding(&old).is_err());
    let mut replacement = request(1, "actor", "replace", 2);
    replacement.input["resources"] = bind.input["resources"].clone();
    host.turn(&replacement).await?;
    assert!(!host.revoke(&old)?);
    let new = host.resource("actor", "scope", "tab/1")?;
    assert_eq!(new.generation, 2);
    drop(host);
    let host = open(root.path()).await?;
    replacement.home_epoch = 2;
    assert!(host.turn(&replacement).await?.replay);
    assert!(host.validate_binding(&new).is_err());
    assert!(host.resource("actor", "scope", "tab/1").is_err());
    Ok(())
}
