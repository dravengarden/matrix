use super::*;
use futures::future::join_all;
use rustix::thread::{CpuSet, sched_getaffinity, sched_setaffinity};
use tokio::time::sleep;

type Pool = Arc<PoolSupervisor<SystemWorkerdSpawner>>;

fn generation(id: &str) -> PoolGenerationSpec {
    PoolGenerationSpec {
        memory_mb: 64,
        extra_args: vec![],
        ..crate::bluegreen_pool::tests::spec(id)
    }
}

async fn probe() -> SystemMultithreadProbe {
    let path = std::env::var_os("PATH").expect("PATH missing in nix develop");
    let binary = std::env::split_paths(&path)
        .map(|dir| dir.join("workerd"))
        .find(|path| path.is_file())
        .expect("pinned workerd missing from PATH, run inside nix develop");
    let probe = SystemMultithreadProbe::new(binary).await.unwrap();
    assert!(probe.supports_multithreaded());
    probe
}

async fn pool() -> Pool {
    let probe = probe().await;
    let mut workers = HashMap::new();
    for (id, color) in [("a", "blue"), ("b", "green")] {
        let source = format!(
            r#"export default {{
                async fetch(request) {{
                    await request.text();
                    return new Response("{color}");
                }}
            }}"#
        );
        workers.insert(
            generation(id).bundle_cas_digest,
            probe.compile_module(source, 64).await.unwrap(),
        );
    }
    // Corrupt the encoded Cap'n Proto itself so the real serve process
    // fails before serving HTTP, after the supervisor owns its PID.
    workers.insert(
        generation("c").bundle_cas_digest,
        FrozenWorker {
            memory_mb: 64,
            binary: Arc::from(&b"invalid!"[..]),
        },
    );
    workers.insert(
        generation("d").bundle_cas_digest,
        probe
            .compile_module(
                "export default {fetch(){return new Response('down', {status: 503})}}".into(),
                64,
            )
            .await
            .unwrap(),
    );
    PoolSupervisor::new(SystemWorkerdSpawner::new(probe, workers), 128)
}

async fn pid(pool: &Pool) -> u32 {
    let lease = pool.acquire().unwrap();
    pool.backend.launches.lock().await[&launch_key(lease.instance())]
        .child
        .id()
        .unwrap()
}

fn assert_reaped(pid: u32) {
    assert!(
        !Path::new(&format!("/proc/{pid}")).exists(),
        "workerd {pid} still present"
    );
}

async fn shutdown(pool: &Pool) {
    let pid = pid(pool).await;
    assert_eq!(pool.shutdown().await.unwrap(), Some(DrainOutcome::Clean));
    assert!(pool.backend.launches.lock().await.is_empty());
    assert_reaped(pid);
}

// Leave the body incomplete so no response can finish before the switch.
async fn begin(pool: &Pool) -> (InFlightLease, TcpStream) {
    let lease = pool.acquire().unwrap();
    let mut stream = pool.connect(&lease).await.unwrap();
    stream.write_all(b"POST / HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\nConnection: close\r\n\r\nx")
        .await.unwrap();
    (lease, stream)
}

async fn finish((lease, mut stream): (InFlightLease, TcpStream)) -> PoolColor {
    let color = lease.instance().color;
    timeout(Duration::from_secs(5), async {
        stream.write_all(b"y").await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        let (headers, body) = response.split_once("\r\n\r\n").unwrap();
        assert!(headers.starts_with("HTTP/1.1 200 "), "{headers}");
        assert_eq!(
            body,
            match color {
                PoolColor::Blue => "blue",
                PoolColor::Green => "green",
            }
        );
    })
    .await
    .unwrap();
    color
}

async fn request(pool: &Pool) -> PoolColor {
    finish(begin(pool).await).await
}

#[tokio::test]
async fn live_boot_checks_memory_and_owns_socket_and_control() {
    let pool = pool().await;
    let mut spec = generation("a");
    spec.memory_mb = 0;
    assert_eq!(
        pool.swap_to_candidate(spec).await,
        Err(PoolError::InvalidMemory)
    );
    let mut mismatch = generation("a");
    mismatch.memory_mb = 32;
    assert!(matches!(
        pool.swap_to_candidate(mismatch).await,
        Err(PoolError::SpawnFailed(_))
    ));
    for arg in [
        "--control-fd=2",
        "--socket-addr=http=*:0",
        "--socket-fd=http=3",
    ] {
        let mut spec = generation("a");
        spec.extra_args.push(arg.into());
        assert!(matches!(
            pool.swap_to_candidate(spec).await,
            Err(PoolError::SpawnFailed(_))
        ));
    }
    assert!(pool.backend.launches.lock().await.is_empty());
    pool.swap_to_candidate(generation("a")).await.unwrap();
    assert_eq!(request(&pool).await, PoolColor::Blue);
    shutdown(&pool).await;
}

#[tokio::test]
async fn live_rejects_effective_single_thread_even_when_help_advertises_support() {
    let pool = pool().await;
    // The current-thread runtime spawns workerd on this thread. Restrict
    // only this test thread so the child inherits one CPU and falls back.
    let original = sched_getaffinity(None).unwrap();
    let mut single = CpuSet::new();
    single.set((0..CpuSet::MAX_CPU).find(|&n| original.is_set(n)).unwrap());
    sched_setaffinity(None, &single).unwrap();
    let result = pool.swap_to_candidate(generation("a")).await;
    sched_setaffinity(None, &original).unwrap();
    assert_eq!(
        result,
        Err(PoolError::PreflightFailed(
            PoolError::MultithreadedUnavailable.to_string()
        ))
    );
    assert!(pool.backend.launches.lock().await.is_empty());
}

#[tokio::test]
async fn live_switch_under_continuous_traffic_drains_every_blue_request() {
    let pool = pool().await;
    pool.swap_to_candidate(generation("a")).await.unwrap();
    let blue = pid(&pool).await;
    let pending = join_all((0..16).map(|_| begin(&pool))).await;
    assert_eq!(pool.diagnostics().active_leases, 16);
    let traffic = async {
        let mut count = 0;
        while !pool.diagnostics().draining {
            request(&pool).await;
            count += 1;
        }
        assert!(count > 0);
        assert!(Path::new(&format!("/proc/{blue}")).exists());
        for _ in 0..16 {
            assert_eq!(request(&pool).await, PoolColor::Green);
        }
        assert_eq!(
            join_all(pending.into_iter().map(finish)).await,
            [PoolColor::Blue; 16]
        );
    };
    let (swap, ()) = timeout(Duration::from_secs(15), async {
        tokio::join!(pool.swap_to_candidate(generation("b")), traffic)
    })
    .await
    .unwrap();
    assert_eq!(swap.unwrap().drain, Some(DrainOutcome::Clean));
    assert_reaped(blue);
    assert_eq!(request(&pool).await, PoolColor::Green);
    shutdown(&pool).await;
}

#[tokio::test]
async fn live_bad_config_and_http_failure_preserve_green_and_rollback_once() {
    let pool = pool().await;
    pool.swap_to_candidate(generation("a")).await.unwrap();
    let blue = pid(&pool).await;
    pool.swap_to_candidate(generation("b")).await.unwrap();
    assert_reaped(blue);
    let green = pid(&pool).await;
    for id in ["c", "d"] {
        let result = pool.swap_to_candidate(generation(id)).await;
        assert!(
            matches!(result, Err(PoolError::PreflightFailed(_))),
            "{result:?}"
        );
        assert_eq!(pool.backend.launches.lock().await.len(), 1);
        assert_eq!(pid(&pool).await, green);
        assert_eq!(request(&pool).await, PoolColor::Green);
    }
    assert_eq!(
        pool.rollback_to_lkg().await.unwrap().drain,
        Some(DrainOutcome::Clean)
    );
    assert_reaped(green);
    assert_eq!(request(&pool).await, PoolColor::Blue);
    assert_eq!(
        pool.rollback_to_lkg().await,
        Err(PoolError::NoRollbackTarget)
    );
    shutdown(&pool).await;
}

#[tokio::test]
async fn live_forced_drain_kills_stalled_child_and_fences_stale_lease() {
    let pool = pool().await;
    pool.swap_to_candidate(generation("a")).await.unwrap();
    let blue = pid(&pool).await;
    // Hold a stale lease without sacrificing a real HTTP response.
    let lease = pool.acquire().unwrap();
    assert_eq!(request(&pool).await, PoolColor::Blue);
    kill_process(Pid::from_raw(blue as i32).unwrap(), Signal::STOP).unwrap();
    let mut next = generation("b");
    next.drain_timeout = Duration::ZERO;
    let traffic = async {
        while pool.diagnostics().active_color == Some(PoolColor::Blue) {
            sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(request(&pool).await, PoolColor::Green);
    };
    let (swap, ()) = timeout(Duration::from_secs(15), async {
        tokio::join!(pool.swap_to_candidate(next), traffic)
    })
    .await
    .unwrap();
    assert_eq!(
        swap.unwrap().drain,
        Some(DrainOutcome::ForcedAfterTimeout {
            remaining_leases: 1
        })
    );
    assert_reaped(blue);
    assert_eq!(request(&pool).await, PoolColor::Green);
    pool.rollback_to_lkg().await.unwrap();
    assert!(pool.connect(&lease).await.is_err());
    assert_eq!(request(&pool).await, PoolColor::Blue);
    shutdown(&pool).await;
}

#[tokio::test]
async fn live_drop_without_shutdown_kills_child() {
    let pool = pool().await;
    pool.swap_to_candidate(generation("a")).await.unwrap();
    let blue = pid(&pool).await;
    drop(pool);
    timeout(Duration::from_secs(5), async {
        while Path::new(&format!("/proc/{blue}")).exists() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

async fn boot_module(source: &str) -> Pool {
    let probe = probe().await;
    let worker = probe.compile_module(source.to_owned(), 64).await.unwrap();
    let spec = generation("a");
    let workers = HashMap::from([(spec.bundle_cas_digest.clone(), worker)]);
    let pool = PoolSupervisor::new(SystemWorkerdSpawner::new(probe, workers), 128);
    pool.swap_to_candidate(spec).await.unwrap();
    pool
}

#[tokio::test]
async fn live_module_logs_cannot_choose_the_listener() {
    let pool = boot_module(
        r#"
        console.log('{"event":"listen","socket":"http","port":1}');
        console.log("module loaded");
        export default { async fetch(request) {
            await request.text();
            return new Response("blue");
        } }
    "#,
    )
    .await;
    let address = pool
        .backend
        .address(pool.acquire().unwrap().instance())
        .await
        .unwrap();
    assert_eq!(address.ip(), Ipv4Addr::LOCALHOST);
    assert_ne!(address.port(), 1);
    for _ in 0..8 {
        let turn = begin(&pool).await;
        assert_eq!(turn.1.peer_addr().unwrap(), address);
        assert_eq!(finish(turn).await, PoolColor::Blue);
    }
    shutdown(&pool).await;
}

#[test]
fn capnp_text_escapes_controls_and_preserves_utf8() {
    assert_eq!(
        capnp_text("π\"\\\n\r\t\x08\x0c\x00\x0b\x1b\x1f\x7f🌿"),
        r#""π\"\\\n\r\t\b\f\x00\x0b\x1b\x1f\x7f🌿""#,
    );
}

#[tokio::test]
async fn live_module_preserves_vertical_tab_and_escape() {
    let pool = boot_module(
        "export\x0bdefault { async fetch(request) {
            await request.text();
            const ansi = '\x1b[34m';
            return new Response(ansi.charCodeAt(0) === 27 ? 'blue' : 'bad');
        } }",
    )
    .await;
    assert_eq!(request(&pool).await, PoolColor::Blue);
    shutdown(&pool).await;
}

#[tokio::test]
async fn register_and_promote_shared_worker() {
    let backend = Arc::new(SystemWorkerdSpawner::new(probe().await, HashMap::new()));
    let pool = PoolSupervisor::new(backend.clone(), 128);
    let spec = generation("a");
    let key = spec.bundle_cas_digest.clone();
    let source = "export default {fetch(){return new Response('ok')}}";
    assert!(
        backend
            .register_worker(String::new(), source.into(), 64)
            .await
            .is_err()
    );
    for _ in 0..2 {
        backend
            .register_worker(key.clone(), source.into(), 64)
            .await
            .unwrap();
    }
    assert!(
        backend
            .register_worker(key.clone(), source.replace("ok", "changed"), 64)
            .await
            .is_err()
    );
    backend.unregister_worker(&key, 64);
    pool.swap_to_candidate(spec.clone()).await.unwrap();
    let other = PoolSupervisor::new(backend.clone(), 128);
    other.swap_to_candidate(spec).await.unwrap();
    let a = pool.acquire().unwrap();
    let b = other.acquire().unwrap();
    assert_eq!((a.instance().launch_id, b.instance().launch_id), (1, 1));
    assert_ne!(launch_key(a.instance()), launch_key(b.instance()));
    let foreign = PoolInstance {
        launch_id: a.instance().launch_id,
        color: a.instance().color,
        generation: Arc::new((*a.instance().generation).clone()),
    };
    backend.terminate_instance(&foreign).await;
    backend.connect_instance(a.instance()).await.unwrap();
    backend.connect_instance(b.instance()).await.unwrap();
    drop(b);
    other.shutdown().await.unwrap();
    backend.connect_instance(a.instance()).await.unwrap();
    drop(a);
    pool.shutdown().await.unwrap();
    backend.unregister_worker(&key, 64);
    assert!(backend.workers.lock().unwrap().is_empty());
    assert!(backend.launches.lock().await.is_empty());
}

#[tokio::test]
async fn same_generation_recovery_requires_a_dead_launch_and_preserves_fallback() {
    let pool = pool().await;
    assert!(!pool.is_active_alive().await);
    pool.swap_to_candidate(generation("a")).await.unwrap();
    pool.swap_to_candidate(generation("b")).await.unwrap();
    let recover = || pool.promote(Promotion::Recover(Arc::new(generation("b"))));
    assert!(pool.is_active_alive().await);
    assert_eq!(recover().await, Err(PoolError::DuplicateGeneration));
    let old = pid(&pool).await;
    {
        let lease = pool.acquire().unwrap();
        let mut launches = pool.backend.launches.lock().await;
        let launch = launches.get_mut(&launch_key(lease.instance())).unwrap();
        launch.child.kill().await.unwrap();
    }
    assert_reaped(old);
    assert!(!pool.is_active_alive().await);
    assert_eq!(
        pool.swap_to_candidate(generation("b")).await,
        Err(PoolError::DuplicateGeneration)
    );
    let revived = recover().await.unwrap();
    assert_eq!(revived.active_color, PoolColor::Blue);
    assert_eq!(revived.drain, Some(DrainOutcome::Clean));
    assert!(pool.is_active_alive().await);
    assert_eq!(pool.backend.launches.lock().await.len(), 1);
    assert_eq!(
        pool.rollback_to_lkg().await.unwrap().generation_id,
        generation("a").generation_id
    );
    shutdown(&pool).await;
}
