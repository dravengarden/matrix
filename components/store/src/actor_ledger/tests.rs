pub(super) fn crash_at(point: &str) {
    crate::store::preferences::faults::hit(point).expect("ledger crash point");
    if std::env::var("ACTOR_LEDGER_TEST_CRASH").as_deref() == Ok(point) {
        std::process::exit(73);
    }
}

use super::ledger::{DAY, now_ms};
use super::*;
use anyhow::Result;
use rusqlite::Connection;
use std::{
    fs::{self, File},
    path::Path,
    process::Command,
    sync::{Arc, Barrier, Mutex, mpsc},
    thread,
    time::{Duration, SystemTime},
};
use tempfile::tempdir;

mod alarms;
mod core_rows;
mod delivery;
mod end_actor;
mod guard;
mod history;
mod regressions;
mod writer;

const AUTH: Authority<'static> = Authority {
    owner_scope: "owner/session",
    device: "device",
    generation: 1,
};
const EMPTY: RecoveryEvidence<'static> = RecoveryEvidence {
    deleted: &[],
    revoked: &[],
};
const INTENT: EffectIntent<'static> = EffectIntent {
    effect_id: "send",
    class: EffectClass::Unverifiable,
    payload: b"external",
    reservation: 10,
};

fn open(path: &Path) -> Result<HomeWriter> {
    HomeWriter::open(path, 10, 2, Startup::Live, EMPTY)
}

fn request(epoch: i64) -> Transition<'static> {
    Transition {
        priority: TransitionPriority::Foreground,
        authority: AUTH,
        actor: "user",
        home_epoch: epoch,
        expected_revision: 0,
        op_id: "op",
        request_digest: [1; 32],
        created_at_ms: now_ms(),
        state: b"new state",
        messages: &[Message {
            recipient: "next",
            payload: b"go",
        }],
        wakes: &[Wake {
            at_ms: 1,
            payload: b"run",
        }],
        effects: &[INTENT],
        objects: &[],
    }
}

fn scalar(home: &HomeWriter, sql: &str) -> i64 {
    home.db.query_row(sql, [], |r| r.get(0)).unwrap()
}

fn counts(home: &HomeWriter) -> [i64; 9] {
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
    .map(|name| scalar(home, &format!("SELECT count(*) FROM {name}")))
}

fn budget(home: &HomeWriter) -> (i64, i64) {
    home.db
        .query_row(
            "SELECT coalesce(sum(reserved),0),coalesce(sum(settled),0) FROM budget",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

fn start(home: &mut HomeWriter) -> Result<Attempt> {
    home.start_attempt(&home.effect(AUTH, "send")?.attempt)
}

// Spawn the same test binary and exit without unwinding or closing SQLite.
// This exercises WAL recovery and kernel release of staging/writer locks.
#[test]
fn crash_child() -> Result<()> {
    let Some(root) = std::env::var_os("ACTOR_LEDGER_TEST_ROOT") else {
        return Ok(());
    };
    let mut home = open(Path::new(&root))?;
    let objects = [home.cas().stage(b"immutable")?];
    home.commit(&Transition {
        objects: &objects,
        ..request(home.epoch()?)
    })?;
    let attempt = start(&mut home)?;
    home.mark_may_have_sent(&attempt)?;
    fs::write(Path::new(&root).join("dispatched"), b"sent")?;
    crash_at("dispatched");
    home.complete(&attempt, EffectOutcome::Applied, 8)?;
    panic!("crash point not reached");
}

fn crash(path: &Path, point: &str) -> Result<()> {
    let status = Command::new(std::env::current_exe()?)
        .args(["--exact", "actor_ledger::tests::crash_child"])
        .env("ACTOR_LEDGER_TEST_CRASH", point)
        .env("ACTOR_LEDGER_TEST_ROOT", path)
        .status()?;
    assert_eq!(status.code(), Some(73), "{point}");
    Ok(())
}

#[test]
fn crash_recovery_preserves_intent_uncertainty_and_single_settlement() -> Result<()> {
    for point in [
        "before-intent",
        "after-intent",
        "before-send",
        "after-send",
        "dispatched",
        "before-receipt",
        "after-receipt",
    ] {
        let dir = tempdir()?;
        crash(dir.path(), point)?;
        let mut home = open(dir.path())?;
        if point == "before-intent" {
            assert_eq!(counts(&home), [0; 9]);
            continue;
        }
        assert_eq!(counts(&home), [1; 9]);
        let effect = home.effect(AUTH, "send")?;
        assert_eq!(
            budget(&home),
            if point == "after-receipt" {
                (0, 8)
            } else {
                (10, 0)
            }
        );
        if matches!(point, "after-intent" | "before-send") {
            assert_eq!(effect.outcome, EffectOutcome::NotSent);
            let next = start(&mut home)?;
            assert!(next.attempt_generation > effect.attempt.attempt_generation);
            assert!(home.mark_may_have_sent(&effect.attempt).is_err());
        } else {
            if point == "after-receipt" {
                assert_eq!(
                    (effect.execution, effect.outcome, effect.charged),
                    (ExecutionState::Stopped, EffectOutcome::Applied, Some(8))
                );
            } else {
                assert_eq!(
                    (effect.execution, effect.outcome),
                    (ExecutionState::Abandoned, EffectOutcome::Unknown)
                );
            }
            assert!(home.start_attempt(&effect.attempt).is_err());
            assert!(home.reconcile_retry(&effect.attempt).is_err());
            assert!(
                home.complete(&effect.attempt, EffectOutcome::Applied, 1)
                    .is_err()
            );
        }
    }
    Ok(())
}

#[test]
fn possible_send_requires_reconciliation_before_continuation() -> Result<()> {
    for class in [EffectClass::Idempotent, EffectClass::Authoritative] {
        let dir = tempdir()?;
        let mut home = open(dir.path())?;
        home.commit(&Transition {
            effects: &[EffectIntent { class, ..INTENT }],
            ..request(1)
        })?;
        let first = start(&mut home)?;
        home.mark_may_have_sent(&first)?;
        assert!(home.mark_may_have_sent(&first).is_err());
        home.worker_lost(&first)?;
        assert!(home.start_attempt(&first).is_err());
        assert!(home.complete(&first, EffectOutcome::Applied, 7).is_err());
        if class == EffectClass::Idempotent {
            home.reconcile_retry(&first)?;
            let second = start(&mut home)?;
            home.mark_may_have_sent(&second)?;
            assert!(home.complete(&first, EffectOutcome::Applied, 7).is_err());
            assert_eq!(budget(&home), (10, 0));
            home.complete(&second, EffectOutcome::PartiallyApplied, 6)?;
            assert!(home.complete(&second, EffectOutcome::Applied, 10).is_err());
        } else {
            home.reconcile_receipt(&first, EffectOutcome::Applied, 6)?;
        }
        assert_eq!(budget(&home), (0, 6));
    }
    Ok(())
}

#[test]
fn restore_replays_terminal_journal_revocation_and_unverifiable_intents() -> Result<()> {
    let dir = tempdir()?;
    let snapshot = tempdir()?;
    let mut home = open(dir.path())?;
    home.commit(&request(1))?;
    home.commit(&Transition {
        op_id: "second",
        actor: "deleted",
        effects: &[],
        ..request(1)
    })?;
    home.checkpoints()
        .backup()?
        .vacuum_into(&snapshot.path().join("home.sqlite3"))?;
    let attempt = start(&mut home)?;
    home.mark_may_have_sent(&attempt)?;
    let evidence = || RecoveryEvidence {
        deleted: &["deleted"],
        revoked: &[("device", 1)],
    };
    home.replay_journal(evidence())?;
    assert!(home.commit(&request(1)).is_err());
    let mut restored = HomeWriter::open(
        snapshot.path(),
        10,
        2,
        Startup::Restore { epoch_floor: 7 },
        evidence(),
    )?;
    assert_eq!(restored.epoch()?, 8);
    let fresh = Authority {
        generation: 2,
        ..AUTH
    };
    let before = counts(&restored);
    assert!(restored.commit(&request(8)).is_err());
    assert!(
        restored
            .commit(&Transition {
                actor: "other",
                op_id: "new",
                ..request(8)
            })
            .is_err()
    );
    assert!(
        restored
            .commit(&Transition {
                authority: fresh,
                actor: "deleted",
                op_id: "second",
                ..request(8)
            })
            .is_err()
    );
    assert_eq!(counts(&restored), before);
    assert_eq!(scalar(&restored, "SELECT count(*) FROM wakes"), 1);
    let effect = restored.effect(fresh, "send")?;
    assert_eq!(effect.outcome, EffectOutcome::Unknown);
    assert_eq!(effect.execution, ExecutionState::Abandoned);
    assert!(restored.start_attempt(&effect.attempt).is_err());
    assert!(
        restored
            .complete(&attempt, EffectOutcome::Applied, 10)
            .is_err()
    );
    assert_eq!(budget(&restored), (10, 0));
    Ok(())
}

#[test]
fn scoped_replay_conflict_and_admission_retention_survive_restart() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let original = home.commit(&request(1))?;
    drop(home);
    let mut home = open(dir.path())?;
    let replay = home.commit(&request(2))?;
    assert!(replay.replay);
    assert_eq!(replay.id, original.id);
    assert!(
        home.commit(&Transition {
            request_digest: [2; 32],
            ..request(2)
        })
        .is_err()
    );
    assert_eq!(budget(&home), (10, 0));
    home.commit(&Transition {
        authority: Authority {
            owner_scope: "another",
            ..AUTH
        },
        actor: "other",
        effects: &[],
        ..request(2)
    })?;
    home.db.execute("UPDATE seen_ops SET created_at_ms=0", [])?;
    assert!(
        home.commit(&Transition {
            created_at_ms: now_ms() - 30 * DAY - 1,
            ..request(2)
        })
        .is_err()
    );
    assert!(home.commit(&request(2))?.replay);
    home.commit(&Transition {
        op_id: "cleanup",
        expected_revision: 1,
        effects: &[],
        ..request(2)
    })?;
    assert_eq!(scalar(&home, "SELECT count(*) FROM seen_ops"), 2);
    assert_eq!(scalar(&home, "SELECT count(*) FROM effects"), 1);
    Ok(())
}

#[test]
fn stale_epoch_revision_and_late_completion_cannot_mutate_anything() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let objects = [home.cas().stage(b"data")?];
    home.commit(&Transition {
        objects: &objects,
        ..request(1)
    })?;
    let old = start(&mut home)?;
    drop(home);
    let mut home = open(dir.path())?;
    let current = start(&mut home)?;
    home.mark_may_have_sent(&current)?;
    for (epoch, revision) in [(1, 1), (2, 0)] {
        let result = home.commit(&Transition {
            op_id: "new",
            expected_revision: revision,
            objects: &objects,
            effects: &[EffectIntent {
                effect_id: "late",
                reservation: 0,
                ..INTENT
            }],
            ..request(epoch)
        });
        assert!(result.is_err());
    }
    assert!(home.complete(&old, EffectOutcome::Applied, 9).is_err());
    assert_eq!(counts(&home), [1; 9]);
    assert_eq!(scalar(&home, "SELECT refcount FROM objects"), 1);
    assert_eq!(budget(&home), (10, 0));
    Ok(())
}

fn age(path: &Path, days: u64) -> Result<()> {
    File::open(path)?.set_modified(SystemTime::now() - Duration::from_secs(days * 86400))?;
    Ok(())
}

#[test]
fn cas_crash_ordering_and_grace() -> Result<()> {
    for point in [
        "file-sync",
        "publish",
        "dir-sync",
        "before-intent",
        "after-intent",
    ] {
        let dir = tempdir()?;
        crash(dir.path(), point)?;
        let home = open(dir.path())?;
        let digest = crate::digest::hex_sha256(b"immutable");
        let cas = dir.path().join("objects");
        assert_eq!(cas.join(&digest).exists(), point != "file-sync");
        assert_eq!(
            scalar(&home, "SELECT count(*) FROM objects"),
            i64::from(point == "after-intent")
        );
        for entry in fs::read_dir(&cas)? {
            age(&entry?.path(), 6)?;
        }
        assert_eq!(home.collect_orphans()?, 0);
        for entry in fs::read_dir(&cas)? {
            age(&entry?.path(), 7)?;
        }
        if point == "after-intent" {
            assert_eq!(home.collect_orphans()?, 0);
            assert_eq!(home.cas().read(&digest)?, b"immutable");
        } else {
            assert!(home.collect_orphans()? > 0);
            assert!(!cas.join(digest).exists());
        }
    }
    Ok(())
}

#[test]
fn gc_excludes_staging_and_backup_through_handoff() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let cas = home.cas().clone();
    let digest = cas.stage(b"old")?.digest().to_owned();
    let path = dir.path().join("objects").join(&digest);
    age(&path, 8)?;
    let backup = home.checkpoints().backup()?;
    assert_eq!(home.collect_orphans()?, 0);
    drop(backup);
    let stage = thread::spawn(move || cas.stage(b"old"));
    // Collection may win before acquisition (and staging republishes),
    // or observe a directory or inode pin. Neither can leave a dangling ref.
    home.collect_orphans()?;
    let pin = stage.join().unwrap()?;
    age(&path, 8)?;
    assert_eq!(home.collect_orphans()?, 0);
    home.commit(&Transition {
        objects: &[pin],
        ..request(1)
    })?;
    assert_eq!(home.collect_orphans()?, 0);
    assert_eq!(home.cas().read(&digest)?, b"old");
    Ok(())
}

#[test]
fn passive_checkpoint_exempts_vacuum_and_drains_after_backup() -> Result<()> {
    let dir = tempdir()?;
    let mut home = HomeWriter::open(dir.path(), 10, 128, Startup::Live, EMPTY)?;
    home.commit(&request(1))?;
    let output = dir.path().join("backup.sqlite3");
    let mut backup = home.checkpoints().backup()?;
    let (ready, wait) = mpsc::channel();
    let (resume, release) = mpsc::channel();
    let mut first = true;
    backup.db.progress_handler(
        100,
        Some(move || {
            if first {
                first = false;
                let _ = ready.send(());
                let _ = release.recv_timeout(Duration::from_secs(20));
            }
            false
        }),
    )?;
    let dest = output.clone();
    let handle = thread::spawn(move || backup.copy_into(&dest));
    wait.recv_timeout(Duration::from_secs(10))?;
    assert!(!home.checkpoints().status().background_writes_paused);
    home.commit(&Transition {
        op_id: "more",
        state: &vec![1; 1024 * 1024],
        expected_revision: 1,
        effects: &[],
        ..request(1)
    })?;
    let background = Transition {
        priority: TransitionPriority::Background,
        op_id: "deferred",
        expected_revision: 2,
        effects: &[],
        ..request(1)
    };
    // No maintenance tick between the foreground write and this attempt.
    assert!(home.checkpoints().status().background_writes_paused);
    let before = counts(&home);
    assert!(
        home.commit(&background)
            .unwrap_err()
            .is::<BackgroundWritesPaused>()
    );
    assert_eq!(counts(&home), before);
    let stats = home.checkpoint()?;
    assert_eq!(
        stats.uncheckpointed_frames,
        stats.total_frames - stats.checkpointed_frames
    );
    assert!(stats.background_writes_paused, "{stats:?}");
    assert!(
        home.commit(&background)
            .unwrap_err()
            .is::<BackgroundWritesPaused>()
    );
    resume.send(())?;
    handle.join().unwrap()?;
    assert!(!home.checkpoints().status().background_writes_paused);
    assert_eq!(home.commit(&background)?.revision, 3);
    assert_eq!(home.checkpoint()?.uncheckpointed_frames, 0);
    let db = Connection::open(output)?;
    assert_eq!(
        db.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))?,
        "ok"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM log", [], |r| r.get::<_, i64>(0))?,
        1
    );
    home.checkpoints().with_reader(|reader| {
        assert!(reader.execute("DELETE FROM actors", []).is_err());
        Ok(())
    })?;
    Ok(())
}

#[test]
fn concurrent_actors_cannot_overspend_or_leak_partial_rows() -> Result<()> {
    let dir = tempdir()?;
    let home = Arc::new(Mutex::new(open(dir.path())?));
    let barrier = Arc::new(Barrier::new(2));
    let workers = ["a", "b"].map(|actor| {
        let home = home.clone();
        let barrier = barrier.clone();
        thread::spawn(move || {
            let effects = [EffectIntent {
                effect_id: actor,
                ..INTENT
            }];
            let t = Transition {
                actor,
                op_id: actor,
                effects: &effects,
                ..request(1)
            };
            barrier.wait();
            home.lock().unwrap().commit(&t)
        })
    });
    let results = workers.map(|h| h.join().unwrap());
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    let mut home = home.lock().unwrap();
    assert_eq!(counts(&home), [1, 1, 1, 1, 1, 1, 1, 0, 0]);
    assert_eq!(budget(&home), (10, 0));
    let id = if results[0].is_ok() { "a" } else { "b" };
    let effect = home.effect(AUTH, id)?;
    let attempt = home.start_attempt(&effect.attempt)?;
    home.mark_may_have_sent(&attempt)?;
    home.complete(&attempt, EffectOutcome::Applied, 7)?;
    assert!(
        home.commit(&Transition {
            actor: "c",
            op_id: "c",
            effects: &[EffectIntent {
                reservation: 4,
                ..INTENT
            }],
            ..request(1)
        })
        .is_err()
    );
    home.commit(&Transition {
        actor: "c",
        op_id: "c",
        effects: &[EffectIntent {
            reservation: 3,
            ..INTENT
        }],
        ..request(1)
    })?;
    assert_eq!(budget(&home), (3, 7));
    Ok(())
}

#[test]
fn binding_expiry_rebind_and_late_cleanup_are_generation_scoped() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.commit(&request(1))?;
    let expiry = now_ms() + DAY;
    let binding = home.bind(1, "gpu", "turn", "user", expiry)?;
    assert!(home.bind(1, "gpu", "other", "user", expiry).is_err());
    for wrong in [
        ResourceBinding {
            scope_ref: "other".into(),
            ..binding.clone()
        },
        ResourceBinding {
            owner_actor: "other".into(),
            ..binding.clone()
        },
    ] {
        assert!(home.validate_binding(&wrong).is_err());
        assert!(home.renew(&wrong, expiry + 1).is_err());
        assert!(!home.revoke(&wrong)?);
    }
    let mut renewed = home.renew(&binding, expiry + 1)?;
    home.validate_binding(&renewed)?;
    renewed.expires_at_ms = now_ms();
    home.db.execute(
        "UPDATE bindings SET expires_at_ms=?",
        [renewed.expires_at_ms],
    )?;
    assert!(home.validate_binding(&renewed).is_err());
    let next = home.bind(1, "gpu", "turn", "user", expiry)?;
    assert!(next.generation > renewed.generation);
    assert!(!home.revoke(&renewed)?);
    assert!(!home.revoke(&renewed)?);
    home.validate_binding(&next)?;
    assert!(home.revoke(&next)?);
    assert!(home.validate_binding(&next).is_err());
    Ok(())
}

#[test]
fn admission_verifies_each_connection_setting_and_single_writer() -> Result<()> {
    let dir = tempdir()?;
    let home = open(dir.path())?;
    assert!(open(dir.path()).is_err());
    for wrong in [
        "synchronous=NORMAL",
        "foreign_keys=OFF",
        "wal_autocheckpoint=10",
        "journal_mode=DELETE",
    ] {
        home.db.execute_batch(&format!("PRAGMA {wrong}"))?;
        assert!(ledger::verify(&home.db).is_err(), "{wrong}");
        ledger::configure(&home.db, true)?;
    }
    drop(home);
    assert!(HomeWriter::open(dir.path(), 11, 2, Startup::Live, EMPTY).is_err());
    Ok(())
}

#[test]
fn racing_requests_share_one_scoped_receipt() -> Result<()> {
    let dir = tempdir()?;
    let home = Arc::new(Mutex::new(open(dir.path())?));
    let barrier = Arc::new(Barrier::new(3));
    let workers = [1, 1, 2].map(|digest| {
        let home = home.clone();
        let barrier = barrier.clone();
        thread::spawn(move || {
            let t = Transition {
                request_digest: [digest; 32],
                ..request(1)
            };
            barrier.wait();
            home.lock().unwrap().commit(&t)
        })
    });
    let results = workers.map(|worker| worker.join().unwrap());
    let successful: Vec<_> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
    assert_eq!(successful.iter().filter(|r| !r.replay).count(), 1);
    assert!(successful.iter().all(|r| r.id == successful[0].id));
    assert_eq!(results[0].is_ok(), results[1].is_ok());
    assert_ne!(results[0].is_ok(), results[2].is_ok());
    let home = home.lock().unwrap();
    assert_eq!(budget(&home), (10, 0));
    assert_eq!(counts(&home), [1, 1, 1, 1, 1, 1, 1, 0, 0]);
    Ok(())
}

#[test]
fn missing_publication_fences_commit_and_incomplete_restore() -> Result<()> {
    let dir = tempdir()?;
    let snapshot = tempdir()?;
    let mut home = open(dir.path())?;
    let objects = [home.cas().stage(b"bytes")?];
    let path = dir.path().join("objects").join(objects[0].digest());
    fs::remove_file(&path)?;
    assert!(
        home.commit(&Transition {
            objects: &objects,
            ..request(1)
        })
        .is_err()
    );
    assert_eq!(counts(&home), [0; 9]);
    let replacement = [home.cas().stage(b"bytes")?];
    home.commit(&Transition {
        objects: &replacement,
        ..request(1)
    })?;
    home.checkpoints()
        .backup()?
        .vacuum_into(&snapshot.path().join("home.sqlite3"))?;
    let restore = || {
        HomeWriter::open(
            snapshot.path(),
            10,
            2,
            Startup::Restore { epoch_floor: 1 },
            EMPTY,
        )
    };
    assert!(restore().is_err());
    let target = snapshot
        .path()
        .join("objects")
        .join(replacement[0].digest());
    fs::write(&target, b"wrong")?;
    assert!(restore().is_err());
    fs::copy(path, target)?;
    assert_eq!(
        restore()?.effect(AUTH, "send")?.outcome,
        EffectOutcome::Unknown
    );
    Ok(())
}
