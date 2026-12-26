//! The load a Home must carry, against the real host: workerd, the ledger's
//! writer thread and fsync, on a scratch ledger. It takes minutes, so the
//! gate skips it. Run it on fast storage:
//! `just test-rust-filter --run-ignored only --no-capture home_carries_peak_load`
use std::{
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::Instant,
};

use super::*;
use crate::actor_ledger::{CoreMessage, CoreTables, DEFAULT_WAL_CAP_FRAMES, Ledger, WriteClass};

const SECONDS: u64 = 60;
const TURNS_PER_SECOND: u64 = 20;
const APPENDS_PER_SECOND: u64 = 300;
const ACTORS: u64 = 16;
const STATE: usize = 8 * 1024;
/// A ledger of the size the hot transcript may reach.
const PREFILL_MIB: usize = 512;

struct Events;

impl CoreTables for Events {
    const NAME: &'static str = "bench";
    const STEPS: &'static [&'static str] = &[
        "CREATE TABLE core_bench_events (session TEXT NOT NULL, seq INTEGER NOT NULL,
            at_ms INTEGER NOT NULL, body BLOB NOT NULL, PRIMARY KEY(session,seq)) STRICT",
    ];
}

/// Sizes like the live transcript's: mostly under 1 KiB, a few large rows.
/// Anything above 64 KiB is an Object by then.
fn body(n: u64) -> Vec<u8> {
    let size = match n {
        n if n % 100 == 0 => 60 * 1024,
        n if n % 20 == 0 => 20 * 1024,
        _ => 800,
    };
    vec![b'a' + (n % 26) as u8; size]
}

async fn append(ledger: &Ledger, n: u64, ends_turn: bool) -> Result<()> {
    let bytes = body(n);
    let class = WriteClass::Background { bytes: bytes.len() };
    ledger
        .core::<Events, _>(class, move |tx| {
            tx.prepare_cached("INSERT INTO core_bench_events VALUES(?,?,?,?)")?
                .execute((format!("s{}", n % 9), n.cast_signed(), 0, bytes))?;
            if ends_turn {
                let sent = tx.send(&CoreMessage {
                    owner_scope: "owner/session",
                    component: "default",
                    recipient: &format!("reader-{}", n % 9),
                    payload: b"{}",
                })?;
                assert_eq!(sent, crate::actor_ledger::CoreSent::Queued);
            }
            Ok(())
        })
        .await
}

fn load() -> String {
    std::fs::read_to_string("/proc/loadavg").unwrap_or_default()
}

fn line(name: &str, mut samples: Vec<Duration>) -> (Duration, Duration) {
    samples.sort_unstable();
    let at = |part: f64| samples[((samples.len() - 1) as f64 * part) as usize];
    println!(
        "{name}: n={} p50={:?} p90={:?} p99={:?} max={:?}",
        samples.len(),
        at(0.5),
        at(0.9),
        at(0.99),
        at(1.0)
    );
    (at(0.5), at(0.99))
}

type Host = ActorRuntimeHost<Arc<SystemWorkerdSpawner>, WorkerdActorPackExecutor>;

/// The whole load for `SECONDS`, starting at second `from` of its numbering.
/// Returns p50 and p99 of the commands and of the appends.
async fn drive(host: &Arc<Host>, ledger: &Ledger, from: u64) -> Result<[(Duration, Duration); 2]> {
    // Open loop: each request has its own start time and is measured from
    // it, so a stall delays nobody else and hides nothing.
    let start = tokio::time::Instant::now() + Duration::from_millis(200);
    let due = move |n: u64, rate: u64| start + Duration::from_micros(n * 1_000_000 / rate);
    let mut turns = tokio::task::JoinSet::new();
    for n in 0..SECONDS * TURNS_PER_SECOND {
        let host = host.clone();
        turns.spawn(async move {
            let due = due(n, TURNS_PER_SECOND);
            tokio::time::sleep_until(due).await;
            let actor = format!("actor-{}", n % ACTORS);
            let op = format!("turn-{from}-{n}");
            let mut turn = actors::request(1, &actor, &op, 0);
            turn.input = json!({"state":{"value":"s".repeat(STATE)}});
            host.turn(&turn).await?;
            anyhow::Ok(due.elapsed())
        });
    }
    let mut appends = tokio::task::JoinSet::new();
    for n in 0..SECONDS * APPENDS_PER_SECOND {
        let ledger = ledger.clone();
        appends.spawn(async move {
            let due = due(n, APPENDS_PER_SECOND);
            tokio::time::sleep_until(due).await;
            append(&ledger, from * APPENDS_PER_SECOND + n, n % 300 == 299).await?;
            anyhow::Ok(due.elapsed())
        });
    }
    let turns: Vec<_> = turns.join_all().await.into_iter().collect::<Result<_>>()?;
    let appends: Vec<_> = appends
        .join_all()
        .await
        .into_iter()
        .collect::<Result<_>>()?;
    Ok([
        line("user command, receive to commit", turns),
        line("append, submit to durable", appends),
    ])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a load test of several minutes"]
async fn home_carries_peak_load_during_a_backup() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let writer = HomeWriter::open(
        dir.path(),
        10,
        DEFAULT_WAL_CAP_FRAMES,
        Startup::Live,
        RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        },
    )?;
    let backend = spawner().await?;
    let pool = DeployPool::new(backend.clone(), 128);
    let deploy_dir = dir.path().join("deploy");
    let pack = artifact("v1", "read");
    let local = LocalPackDeployHost::new(
        Arc::new(writer.cas().clone()),
        backend.clone(),
        Handle::current(),
        dir.path().join("packs"),
        PackProvenance {
            first_party_digests: [digest(&pack)].into(),
        },
    );
    let client = Client {
        path: deploy_dir.clone(),
        online: Some(false),
    };
    let activator = DeployActivator::open(&deploy_dir, profile(), local, client)?;
    let admission = TurnAdmission::new(
        "example.com",
        "https://example.com",
        vec![actors::fixtures::owner_key()],
        Default::default(),
        |_| Ok(()),
    )?;
    let executor = WorkerdActorPackExecutor::new(backend.clone());
    let host = Arc::new(ActorRuntimeHost::with_deploy_pool(
        writer, admission, &pool, executor,
    ));
    deploy(&activator, &pool, &pack, None).await?;
    let ledger = host.ledger().clone();
    ledger.install_core::<Events>()?;
    let filler = ledger.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        for chunk in 0..PREFILL_MIB {
            filler.write(WriteClass::Command, move |home| {
                home.core::<Events, _>(|tx| {
                    tx.execute(
                        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<256)
                         INSERT INTO core_bench_events SELECT 'old',?1*256+i,0,randomblob(4000) FROM n",
                        [chunk as i64],
                    )?;
                    Ok(())
                })
            })?;
        }
        filler.checkpoint()?;
        Ok(())
    })
    .await??;
    println!(
        "{}: ledger {} MiB, load before: {}",
        dir.path().display(),
        std::fs::metadata(dir.path().join("home.sqlite3"))?.len() >> 20,
        load().trim()
    );

    let stop = Arc::new(AtomicBool::new(false));
    let wal = Arc::new(AtomicU64::new(0));
    let (stop_loops, stopped) = tokio::sync::watch::channel(false);
    let driver = tokio::spawn(host.clone().run_driver(stopped.clone()));
    let maintenance = host
        .clone()
        .spawn_maintenance_loop(Duration::from_secs(20), stopped)?;
    println!("without a backup, load {}", load().trim());
    drive(&host, &ledger, 0).await?;
    println!("during backups, load {}", load().trim());
    let backups = {
        let (host, stop, wal) = (host.clone(), stop.clone(), wal.clone());
        let target = dir.path().join("copy.sqlite3");
        tokio::task::spawn_blocking(move || -> Result<Vec<Duration>> {
            let mut times = Vec::new();
            while !stop.load(Ordering::SeqCst) {
                let started = Instant::now();
                host.backup()?.vacuum_into(&target)?;
                times.push(started.elapsed());
                std::fs::remove_file(&target)?;
                let frames = host.diagnostics()?.wal_frames;
                wal.fetch_max(frames, Ordering::SeqCst);
            }
            Ok(times)
        })
    };

    let during = drive(&host, &ledger, SECONDS).await?;
    stop.store(true, Ordering::SeqCst);
    let backups = backups.await??;
    stop_loops.send_replace(true);
    driver.await?;
    maintenance.await?;
    println!("load after: {}", load().trim());
    println!(
        "backups: {} running back to back, longest {:?}; WAL peak seen {} frames",
        backups.len(),
        backups.iter().max().unwrap(),
        wal.load(Ordering::SeqCst)
    );
    let [turn, append] = during;
    host.shutdown().await?;
    let ms = Duration::from_millis;
    assert!(turn.0 <= ms(10) && turn.1 <= ms(50), "command over budget");
    assert!(append.1 <= ms(25), "append over budget");
    Ok(())
}
