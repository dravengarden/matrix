use super::*;
use futures::poll;
use std::sync::atomic::AtomicBool;
use tokio::sync::mpsc;

pub(super) fn spec(digit: &str) -> PoolGenerationSpec {
    PoolGenerationSpec {
        generation_id: digit.repeat(64),
        bundle_cas_digest: format!("{}1", digit.repeat(63)),
        skills_manifest_cas_digest: format!("{}2", digit.repeat(63)),
        mcp_bindings_cas_digest: format!("{}3", digit.repeat(63)),
        memory_mb: 128,
        preflight_timeout: Duration::from_secs(30),
        drain_timeout: Duration::from_secs(30),
        extra_args: vec!["--verbose".into()],
    }
}

#[derive(Clone, Copy, Default)]
enum Behavior {
    #[default]
    Healthy,
    SpawnFailure,
    Unhealthy,
    Block,
}

#[derive(Debug, PartialEq, Eq)]
enum Event {
    Spawn(u64, PoolColor),
    Check(u64),
    Terminate(u64),
}

struct Fake {
    unavailable: AtomicBool,
    behavior: Mutex<Behavior>,
    release: Notify,
    events: mpsc::UnboundedSender<Event>,
}

impl MultithreadProbe for Fake {
    fn supports_multithreaded(&self) -> bool {
        !self.unavailable.load(Ordering::Relaxed)
    }
}

impl PoolBackend for Fake {
    async fn spawn_candidate(
        &self,
        instance: &PoolInstance,
        command: &WorkerdCommandSpec,
    ) -> Result<(), String> {
        assert_eq!(command.program, "workerd");
        assert_eq!(
            command.args,
            ["serve", "--multithreaded", "--binary", "-", "--verbose"]
        );
        assert_eq!(command.memory_mb, instance.generation.memory_mb);
        assert_eq!(command.env, [("WORKERD_ISOLATE_MEMORY_MB", "128".into())]);
        self.events
            .send(Event::Spawn(instance.launch_id, instance.color))
            .unwrap();
        if matches!(*self.behavior.lock().unwrap(), Behavior::SpawnFailure) {
            return Err("spawn".into());
        }
        Ok(())
    }

    async fn preflight_health(&self, instance: &PoolInstance) -> Result<(), String> {
        self.events.send(Event::Check(instance.launch_id)).unwrap();
        let behavior = *self.behavior.lock().unwrap();
        match behavior {
            Behavior::Unhealthy => Err("health".into()),
            Behavior::Block => {
                self.release.notified().await;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    async fn terminate_instance(&self, instance: &PoolInstance) {
        self.events
            .send(Event::Terminate(instance.launch_id))
            .unwrap();
    }
}

fn setup() -> (Arc<PoolSupervisor<Fake>>, mpsc::UnboundedReceiver<Event>) {
    let (events, receiver) = mpsc::unbounded_channel();
    let backend = Fake {
        unavailable: AtomicBool::new(false),
        behavior: Mutex::default(),
        release: Notify::new(),
        events,
    };
    (PoolSupervisor::new(backend, 256), receiver)
}

async fn wait_for_drain(pool: &PoolSupervisor<Fake>) {
    timeout(Duration::from_secs(5), async {
        while !pool.diagnostics().draining {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[test]
fn rejects_invalid_memory_digests_and_unsafe_args() {
    let mut generation = spec("a");
    for memory in [0, 257] {
        generation.memory_mb = memory;
        assert_eq!(generation.validate(256), Err(PoolError::InvalidMemory));
    }
    generation.memory_mb = 3585;
    assert_eq!(generation.validate(u32::MAX), Err(PoolError::InvalidMemory));
    generation.memory_mb = 256;
    assert_eq!(generation.validate(256), Ok(()));
    for arg in [
        "--experimental",
        "--EXPERIMENTAL=yes",
        "--other=workerLoader",
        "WORKER_LOADER",
        "--loops=1",
        "--watch",
    ] {
        generation.extra_args = vec![arg.into()];
        assert_eq!(generation.validate(256), Err(PoolError::ForbiddenArgument));
    }
    for invalid in [
        PoolGenerationSpec {
            generation_id: "A".repeat(64),
            ..spec("a")
        },
        PoolGenerationSpec {
            bundle_cas_digest: "b".repeat(63),
            ..spec("b")
        },
        PoolGenerationSpec {
            skills_manifest_cas_digest: "0".repeat(65),
            ..spec("c")
        },
        PoolGenerationSpec {
            mcp_bindings_cas_digest: "g".repeat(64),
            ..spec("d")
        },
    ] {
        assert!(matches!(
            invalid.validate(256),
            Err(PoolError::InvalidDigest(_))
        ));
    }
}

#[test]
fn command_accepts_only_operational_flags_with_explicit_values() {
    let (pool, _events) = setup();
    let builder = WorkerdCommandBuilder(&pool.backend);
    let build = |args: &[&str]| {
        let generation = PoolGenerationSpec {
            extra_args: args.iter().map(|s| (*s).to_owned()).collect(),
            ..spec("a")
        };
        builder.build(&WorkerdLaunchConfig {
            generation: &generation,
            max_memory_mb: 256,
        })
    };
    for args in [
        &[][..],
        &[
            "--verbose",
            "-s",
            "http=127.0.0.1:0",
            "-S",
            "admin=3",
            "--control-fd",
            "4",
        ],
        &[
            "--socket-addr",
            "http=127.0.0.1:0",
            "--socket-fd",
            "admin=3",
        ],
        &[
            "--socket-addr=http=127.0.0.1:0",
            "--socket-fd=admin=3",
            "--control-fd=4",
        ],
    ] {
        assert_eq!(&build(args).unwrap().args[4..], args);
    }
    for arg in [
        "-wb",
        "-bw",
        "-ww",
        "-wshttp=127.0.0.1:0",
        "worker-loader",
        "prod",
        "--debug-port=9229",
        "--inspector-addr=127.0.0.1:9229",
        "--cluster-addr=...",
        "--cluster-advertise=...",
        "--env-file=.env",
        "--data-dir=.",
        "-i",
        "-d",
        "-e",
        "-I",
        "--",
        "-s",
        "-S",
        "--socket-addr",
        "--socket-fd",
        "--control-fd",
        "--socket-addr=",
        "--socket-fd=",
        "--control-fd=",
        "--verbose=true",
        "-s=http=127.0.0.1:0",
        "-Sadmin=3",
        "--socket-fd=worker-loader=3",
    ] {
        assert_eq!(build(&[arg]), Err(PoolError::ForbiddenArgument), "{arg}");
    }
    for args in [
        ["--verbose", "prod"],
        ["-s", "--verbose"],
        ["-S", "-wb"],
        ["--control-fd", ""],
        ["--socket-addr", "http=\0"],
        ["--socket-fd", "WorkerLoader=3"],
        ["-s", "WORKER_LOADER=addr"],
        ["--socket-addr", "http=--experimental"],
    ] {
        assert_eq!(build(&args), Err(PoolError::ForbiddenArgument), "{args:?}");
    }
    pool.backend.unavailable.store(true, Ordering::Relaxed);
    assert_eq!(build(&[]), Err(PoolError::MultithreadedUnavailable));
}

#[tokio::test]
async fn invalid_or_unsupported_launch_never_spawns() {
    let (pool, mut events) = setup();
    assert!(matches!(pool.acquire(), Err(PoolError::NoActiveGeneration)));
    assert_eq!(
        pool.swap_to_candidate(spec("x")).await,
        Err(PoolError::InvalidDigest("generation_id"))
    );
    pool.backend.unavailable.store(true, Ordering::Relaxed);
    assert_eq!(
        pool.swap_to_candidate(spec("a")).await,
        Err(PoolError::MultithreadedUnavailable)
    );
    assert!(events.try_recv().is_err());
    assert_eq!(pool.diagnostics().active_color, None);
}

#[tokio::test]
async fn routes_during_preflight_and_drains_only_after_last_old_turn() {
    let (pool, mut events) = setup();
    let initial = pool.swap_to_candidate(spec("a")).await.unwrap();
    assert_eq!(initial.drain, None);
    assert_eq!(events.try_recv(), Ok(Event::Spawn(1, PoolColor::Blue)));
    assert_eq!(events.try_recv(), Ok(Event::Check(1)));
    drop(pool.acquire().unwrap()); // leave an idle notification before retirement
    let first = pool.acquire().unwrap();
    *pool.backend.behavior.lock().unwrap() = Behavior::Block;
    let mut swapping = Box::pin(pool.swap_to_candidate(spec("b")));
    assert!(poll!(&mut swapping).is_pending());
    assert_eq!(events.recv().await, Some(Event::Spawn(2, PoolColor::Green)));
    assert_eq!(events.recv().await, Some(Event::Check(2)));
    let second = pool.acquire().unwrap();
    assert_eq!(pool.diagnostics().active_leases, 2);
    pool.backend.release.notify_one();
    wait_for_drain(&pool).await;
    let green = pool.acquire().unwrap();
    assert_eq!(green.instance().color, PoolColor::Green);
    assert_eq!(*green.instance().generation, spec("b"));
    assert_eq!(*first.instance().generation, spec("a"));
    let snapshot = pool.diagnostics();
    assert_eq!(snapshot.active_leases, 1);
    assert_eq!(snapshot.lkg_generation_id, Some(spec("a").generation_id));
    assert_eq!(
        snapshot.bundle_cas_digest,
        Some(spec("b").bundle_cas_digest)
    );
    assert_eq!(
        snapshot.skills_manifest_cas_digest,
        Some(spec("b").skills_manifest_cas_digest)
    );
    assert_eq!(
        snapshot.mcp_bindings_cas_digest,
        Some(spec("b").mcp_bindings_cas_digest)
    );
    drop(first);
    tokio::task::yield_now().await;
    assert!(events.try_recv().is_err());
    assert_eq!(second.instance().launch_id, 1);
    drop(second);
    let result = swapping.await.unwrap();
    assert_eq!(result.drain, Some(DrainOutcome::Clean));
    assert_eq!(events.try_recv(), Ok(Event::Terminate(1)));
    assert!(!pool.diagnostics().draining);
    assert_eq!(
        pool.diagnostics().last_outcome,
        Some(PromotionOutcome::Swap(Ok(result)))
    );
}

#[tokio::test]
async fn failed_candidates_are_reaped_without_changing_active_or_fallback() {
    let (pool, mut events) = setup();
    pool.swap_to_candidate(spec("a")).await.unwrap();
    pool.swap_to_candidate(spec("b")).await.unwrap();
    let turn = pool.acquire().unwrap();
    while events.try_recv().is_ok() {}
    for (id, behavior, error) in [
        (
            3,
            Behavior::SpawnFailure,
            PoolError::SpawnFailed("spawn".into()),
        ),
        (
            4,
            Behavior::Unhealthy,
            PoolError::PreflightFailed("health".into()),
        ),
        (
            5,
            Behavior::Block,
            PoolError::PreflightTimeout(Duration::ZERO),
        ),
    ] {
        *pool.backend.behavior.lock().unwrap() = behavior;
        let mut candidate = spec("c");
        candidate.preflight_timeout = Duration::ZERO;
        assert_eq!(pool.swap_to_candidate(candidate).await, Err(error.clone()));
        assert_eq!(events.try_recv(), Ok(Event::Spawn(id, PoolColor::Blue)));
        if !matches!(behavior, Behavior::SpawnFailure) {
            assert_eq!(events.try_recv(), Ok(Event::Check(id)));
        }
        assert_eq!(events.try_recv(), Ok(Event::Terminate(id)));
        assert!(events.try_recv().is_err());
        assert_eq!(
            pool.acquire().unwrap().instance().launch_id,
            turn.instance().launch_id
        );
        let snapshot = pool.diagnostics();
        assert_eq!(snapshot.active_generation_id, Some(spec("b").generation_id));
        assert_eq!(snapshot.active_leases, 1);
        assert_eq!(snapshot.lkg_generation_id, Some(spec("a").generation_id));
        assert_eq!(
            snapshot.last_outcome,
            Some(PromotionOutcome::Swap(Err(error)))
        );
    }
}

#[tokio::test]
async fn forced_drain_fences_the_old_launch_even_after_rollback() {
    let (pool, mut events) = setup();
    pool.swap_to_candidate(spec("a")).await.unwrap();
    let old = pool.acquire().unwrap();
    let mut candidate = spec("b");
    candidate.drain_timeout = Duration::ZERO;
    let result = pool.swap_to_candidate(candidate).await.unwrap();
    assert_eq!(
        result.drain,
        Some(DrainOutcome::ForcedAfterTimeout {
            remaining_leases: 1
        })
    );
    assert_eq!(events.try_recv(), Ok(Event::Spawn(1, PoolColor::Blue)));
    assert_eq!(events.try_recv(), Ok(Event::Check(1)));
    assert_eq!(events.try_recv(), Ok(Event::Spawn(2, PoolColor::Green)));
    assert_eq!(events.try_recv(), Ok(Event::Check(2)));
    assert_eq!(events.try_recv(), Ok(Event::Terminate(1)));
    pool.rollback_to_lkg().await.unwrap();
    let new = pool.acquire().unwrap();
    assert_ne!(old.instance().launch_id, new.instance().launch_id);
    drop(old);
    assert_eq!(pool.diagnostics().active_leases, 1);
}

#[tokio::test]
async fn rollback_rechecks_previous_frozen_generation_and_preserves_it_on_failure() {
    let (pool, mut events) = setup();
    pool.swap_to_candidate(spec("a")).await.unwrap();
    assert_eq!(
        pool.rollback_to_lkg().await,
        Err(PoolError::NoRollbackTarget)
    );
    assert_eq!(
        pool.swap_to_candidate(spec("a")).await,
        Err(PoolError::DuplicateGeneration)
    );
    assert_eq!(events.try_recv(), Ok(Event::Spawn(1, PoolColor::Blue)));
    assert_eq!(events.try_recv(), Ok(Event::Check(1)));
    assert!(events.try_recv().is_err());
    pool.swap_to_candidate(spec("b")).await.unwrap();
    *pool.backend.behavior.lock().unwrap() = Behavior::Unhealthy;
    assert!(matches!(
        pool.rollback_to_lkg().await,
        Err(PoolError::PreflightFailed(_))
    ));
    assert_eq!(*pool.acquire().unwrap().instance().generation, spec("b"));
    *pool.backend.behavior.lock().unwrap() = Behavior::Healthy;
    let result = pool.rollback_to_lkg().await.unwrap();
    assert_eq!(result.active_color, PoolColor::Blue);
    assert_eq!(result.drain, Some(DrainOutcome::Clean));
    assert_eq!(*pool.acquire().unwrap().instance().generation, spec("a"));
    assert_eq!(pool.diagnostics().lkg_generation_id, None);
    assert_eq!(
        pool.diagnostics().last_outcome,
        Some(PromotionOutcome::Rollback(Ok(result)))
    );
    assert_eq!(
        pool.rollback_to_lkg().await,
        Err(PoolError::NoRollbackTarget)
    );
    assert_eq!(*pool.acquire().unwrap().instance().generation, spec("a"));
    pool.swap_to_candidate(spec("b")).await.unwrap();
    assert_eq!(*pool.acquire().unwrap().instance().generation, spec("b"));
}

#[tokio::test]
async fn overlapping_swaps_wait_for_cleanup_even_if_the_first_caller_disconnects() {
    let (pool, mut events) = setup();
    pool.swap_to_candidate(spec("a")).await.unwrap();
    let turn = pool.acquire().unwrap();
    while events.try_recv().is_ok() {}
    let mut first = Box::pin(pool.swap_to_candidate(spec("b")));
    assert!(poll!(&mut first).is_pending());
    wait_for_drain(&pool).await;
    drop(first);
    let mut next = Box::pin(pool.swap_to_candidate(spec("c")));
    assert!(poll!(&mut next).is_pending());
    assert_eq!(events.try_recv(), Ok(Event::Spawn(2, PoolColor::Green)));
    assert_eq!(events.try_recv(), Ok(Event::Check(2)));
    assert!(events.try_recv().is_err());
    drop(turn);
    assert_eq!(next.await.unwrap().active_color, PoolColor::Blue);
    assert_eq!(events.try_recv(), Ok(Event::Terminate(1)));
    assert_eq!(events.try_recv(), Ok(Event::Spawn(3, PoolColor::Blue)));
    assert_eq!(events.try_recv(), Ok(Event::Check(3)));
    assert_eq!(events.try_recv(), Ok(Event::Terminate(2)));
    assert_eq!(
        pool.diagnostics().active_generation_id,
        Some(spec("c").generation_id)
    );
    assert_eq!(
        pool.diagnostics().lkg_generation_id,
        Some(spec("b").generation_id)
    );
}

#[tokio::test]
async fn shutdown_closes_admission_before_draining_and_is_idempotent() {
    let (pool, mut events) = setup();
    pool.swap_to_candidate(spec("a")).await.unwrap();
    let turn = pool.acquire().unwrap();
    let mut shutdown = Box::pin(pool.shutdown());
    assert!(poll!(&mut shutdown).is_pending());
    wait_for_drain(&pool).await;
    assert!(matches!(pool.acquire(), Err(PoolError::Shutdown)));
    drop(turn);
    assert_eq!(shutdown.await, Ok(Some(DrainOutcome::Clean)));
    assert_eq!(pool.shutdown().await, Ok(None));
    assert_eq!(
        pool.swap_to_candidate(spec("b")).await,
        Err(PoolError::Shutdown)
    );
    assert_eq!(events.try_recv(), Ok(Event::Spawn(1, PoolColor::Blue)));
    assert_eq!(events.try_recv(), Ok(Event::Check(1)));
    assert_eq!(events.try_recv(), Ok(Event::Terminate(1)));
    assert!(events.try_recv().is_err());
}
