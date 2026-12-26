use std::{
    fs::{self, OpenOptions},
    io::Write as _,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

use cowboy::session_binding::{Binding, Release};

use super::super::{EffectOutcome, FROM_SEQ, Item};
use super::*;
use crate::{
    actor_ledger::{
        Attempt, Authority, EffectClass, EffectIntent, HomeWriter, RecoveryEvidence, Startup,
        Transition, TransitionPriority,
    },
    matrix_session_rules::{
        Status,
        session::{Identity, Kind, Sent, Session, State},
        snapshot,
    },
    store::preferences::faults,
};
use serde_json::{Value, json};

pub(super) fn hit(point: &str) -> Result<()> {
    faults::hit(point)
}

const ID: &str = "session/s/prompt/1/1";

fn request() -> EffectRequest {
    EffectRequest {
        actor: "session:s".into(),
        owner_scope: "o".into(),
        attempt_generation: 1,
        effect_id: ID.into(),
        payload: json!(Prompt {
            kind: KIND.into(),
            session: "s".into(),
            generation: 1,
            epoch: 1,
            item: "item".into(),
            cmid: Some("m".into()),
            requested: false,
            origin: Some(Origin::Owner),
            by: Origin::Owner,
            supervision: None
        }),
    }
}

fn open(dir: &Path) -> Result<HomeWriter> {
    HomeWriter::open(
        dir,
        10,
        1024,
        Startup::Live,
        RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        },
    )
}

fn seed(dir: &Path, paused: bool) -> Result<HomeWriter> {
    let mut home = open(dir)?;
    home.install_core::<rows::SessionTables>()?;
    home.install_core::<record::Sends>()?;
    home.core::<rows::SessionTables, _>(|tx| {
        tx.execute_batch(binding::STEP)?;
        rows::take(tx, "s")?;
        binding::change_part(
            tx,
            "s",
            binding::part(tx, "s")?,
            binding::Part {
                place: binding::Place::Actor,
                generation: 1,
            },
        )?;
        binding::put(
            tx,
            "s",
            &Binding {
                agent_no: 1,
                release: Release {
                    version: None,
                    digest: None,
                    behavior: None,
                },
                auth_generation: None,
                execution: None,
                cwd: "/work".into(),
                native_id: None,
                colocated_failure: None,
                colocated_request: None,
                cleared_natives: None,
                reload_rollback: None,
                auth_recovery: None,
                update_when_idle: None,
                mcp: None,
            },
            &[],
        )?;
        tx.execute(
            "INSERT INTO core_session_workers VALUES('s','worker',1,NULL,NULL,NULL,'current',1)",
            [],
        )?;
        rows::put_item(
            tx,
            "s",
            "item",
            rows::Body::Inline(json!({"text":"hello","content":[]}).to_string()),
        )?;
        let author = serde_json::to_string(&Origin::Owner)?;
        rows::prompt_leaves(
            tx,
            rows::PromptKey {
                session: "s",
                generation: 1,
                epoch: 1,
            },
            &rows::NewPrompt {
                item: "item",
                cmid: Some("m"),
                origin: &author,
                sender: &author,
                effect_id: ID,
            },
            1,
        )?;
        Ok(())
    })?;
    let mut state = State::new(Identity::default(), Status::Running);
    state.paused = paused;
    state.sent = Some(Sent {
        item: Item {
            id: "item".into(),
            cmid: Some("m".into()),
            kind: Kind::Prompt,
            origin: Some(Origin::Owner),
            by: Some(Origin::Owner),
            schedule: None,
            request: None,
        },
        epoch: 1,
        stage: Stage::Leaving,
        requested: false,
        cancelled: false,
        over: false,
    });
    let snapshot: Value = serde_json::from_slice(&snapshot::encode::<Session>(&state)?)?;
    let home_epoch = home.epoch()?;
    home.commit(&Transition {
        priority: TransitionPriority::Foreground,
        authority: Authority {
            owner_scope: "o",
            device: "d",
            generation: 1,
        },
        actor: "session:s",
        home_epoch,
        expected_revision: 0,
        op_id: "accept",
        request_digest: [1; 32],
        created_at_ms: chrono::Utc::now().timestamp_millis(),
        state: &serde_json::to_vec(&json!({"state":snapshot}))?,
        messages: &[],
        wakes: &[],
        objects: &[],
        effects: &[EffectIntent {
            effect_id: ID,
            class: EffectClass::Unverifiable,
            payload: &serde_json::to_vec(&request().payload)?,
            reservation: 0,
        }],
    })?;
    let attempt = home.start_attempt(&Attempt {
        effect_id: ID.into(),
        home_epoch,
        attempt_generation: 0,
    })?;
    home.mark_may_have_sent(&attempt)?;
    Ok(home)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Normal,
    Hold,
    Spacing,
    Limit,
    WrongReceipt,
    Lost,
    Claude,
    ClearDuringAdmission,
}

struct Fake {
    ledger: Ledger,
    path: PathBuf,
    permits: Arc<Semaphore>,
    admissions: AtomicUsize,
    mode: Mode,
}

impl Transport for Fake {
    type Admission = ();
    fn places(&self) -> Arc<Semaphore> {
        self.permits.clone()
    }
    fn target(&self, _: &str) -> Option<Target> {
        let provider = if self.mode == Mode::Claude {
            "claude-code"
        } else {
            "codex"
        };
        Some(Target {
            line: Line {
                provider: provider.into(),
                account: "a".into(),
            },
            part: 1,
            revision: 1,
            worker: "worker".into(),
        })
    }
    fn admit<'a>(&'a self, frame: &'a Frame) -> BoxFuture<'a, Result<Option<()>>> {
        Box::pin(async move {
            assert_eq!(frame.body.text, "hello");
            self.admissions.fetch_add(1, Ordering::SeqCst);
            if self.mode == Mode::ClearDuringAdmission {
                self.ledger
                    .core::<rows::SessionTables, _>(WriteClass::Control, |tx| {
                        tx.execute("UPDATE core_session_workers SET state='cleared'", [])?;
                        Ok(())
                    })
                    .await?;
            }
            Ok((self.mode != Mode::Limit).then_some(()))
        })
    }
    fn try_write(&self, (): (), frame: Frame) -> Result<Handoff> {
        if matches!(self.mode, Mode::Hold | Mode::Spacing) {
            return Ok(Handoff::Refused);
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        writeln!(file, "{}", frame.command.effect)?;
        file.sync_all()?;
        hit("written")?;
        let (reply, delivered) = oneshot::channel();
        let mut command = frame.command;
        if self.mode == Mode::WrongReceipt {
            command.target.worker = "other".into();
        }
        if self.mode != Mode::Lost {
            let _ = reply.send(command);
        }
        Ok(Handoff::Written {
            from_seq: 7,
            delivered,
        })
    }
}

fn handler(home: HomeWriter, dir: &Path, mode: Mode) -> Direct<Fake> {
    let ledger = Ledger::start(home);
    Direct {
        ledger: ledger.clone(),
        floor: dir.join("floor"),
        transport: Arc::new(Fake {
            ledger,
            path: dir.join("frames"),
            permits: Arc::new(Semaphore::new(2)),
            admissions: AtomicUsize::new(0),
            mode,
        }),
    }
}
async fn send(d: &Direct<Fake>) -> Result<EffectReply> {
    d.dispatch_from(request(), d.transport.places().acquire_owned().await?)
        .await
}

#[tokio::test]
async fn one_frame_even_after_concurrent_claims_and_lost_or_foreign_receipts() -> Result<()> {
    for mode in [Mode::Normal, Mode::Lost, Mode::WrongReceipt] {
        let dir = tempfile::tempdir()?;
        let path = dir.path();
        let d = handler(seed(path, false)?, path, mode);
        let (a, b) = tokio::join!(send(&d), send(&d));
        let retry = send(&d).await;
        if mode == Mode::Normal {
            assert!(a.is_ok() || b.is_ok(), "{a:?} {b:?}");
            let reply = retry?;
            assert_eq!(reply.outcome, EffectOutcome::Applied);
            assert_eq!(reply.result[FROM_SEQ], 7);
        } else {
            assert!(a.is_err() && b.is_err() && retry.is_err());
        }
        assert_eq!(fs::read_to_string(path.join("frames"))?, format!("{ID}\n"));
    }
    Ok(())
}

#[tokio::test]
async fn refuses_claude_and_pause_before_admission_and_rechecks_final_gates() -> Result<()> {
    for (mode, paused) in [
        (Mode::Claude, false),
        (Mode::Normal, true),
        (Mode::Hold, false),
        (Mode::Spacing, false),
        (Mode::Limit, false),
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path();
        let d = handler(seed(path, paused)?, path, mode);
        let result = send(&d).await;
        if paused || mode == Mode::Claude {
            assert!(result.is_err());
            assert_eq!(d.transport.admissions.load(Ordering::SeqCst), 0);
        } else {
            assert_eq!(result?.outcome, EffectOutcome::NotApplied);
            assert_eq!(send(&d).await?.outcome, EffectOutcome::NotApplied);
            assert_eq!(d.transport.admissions.load(Ordering::SeqCst), 1);
        }
        assert!(!path.join("frames").exists());
    }
    Ok(())
}

#[tokio::test]
async fn owner_return_and_retake_stale_binding_and_old_workers_cannot_send() -> Result<()> {
    for sql in [
        "UPDATE core_session_parts SET place='main'",
        "UPDATE core_session_parts SET place='leaving'",
        "UPDATE core_session_parts SET generation=2",
        "UPDATE core_session_bindings SET revision=2",
        "UPDATE core_session_workers SET state='ended'",
        "UPDATE core_session_workers SET state='cleared'",
        "DELETE FROM core_session_workers",
        "UPDATE core_session_owners SET generation=2",
        "UPDATE core_session_prompts SET stage='unconfirmed'",
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path();
        let mut home = seed(path, false)?;
        home.core::<rows::SessionTables, _>(|tx| {
            assert!(!bridge_allowed(tx, "s", "item", Some("m"))?);
            tx.execute(sql, [])?;
            assert_eq!(
                bridge_allowed(tx, "s", "item", Some("m"))?,
                sql.ends_with("'main'")
            );
            Ok(())
        })?;
        let d = handler(home, path, Mode::Normal);
        assert!(send(&d).await.is_err(), "{sql}");
        assert_eq!(d.transport.admissions.load(Ordering::SeqCst), 0);
        assert!(!path.join("frames").exists());
    }
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "child killed by the crash test"]
async fn child() -> Result<()> {
    let dir = PathBuf::from(std::env::var("DIRECT_TEST_HOME")?);
    let d = handler(seed(&dir, false)?, &dir, Mode::Normal);
    send(&d).await?;
    bail!("kill point missed")
}

#[cfg(unix)]
#[tokio::test]
async fn kills_on_both_sides_of_each_commit_and_write_never_repeat() -> Result<()> {
    use std::{os::unix::process::ExitStatusExt as _, process};
    let (_, module) = module_path!().split_once("::").unwrap();
    for point in [
        "prepared", "marking", "marked", "checked", "written", "received", "settling", "settled",
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path();
        let status = process::Command::new(std::env::current_exe()?)
            .args(["--exact", "--ignored", &format!("{module}::child")])
            .env("DIRECT_TEST_HOME", path)
            .env(faults::KILL_AT, point)
            .status()?;
        assert_eq!(status.signal(), Some(9), "{point}");
        let d = handler(open(path)?, path, Mode::Normal);
        let result = send(&d).await;
        if point == "settled" {
            assert_eq!(result?.outcome, EffectOutcome::Applied);
        } else {
            assert!(result.is_err(), "{point}");
        }
        assert_eq!(d.transport.admissions.load(Ordering::SeqCst), 0);
        let written = matches!(point, "written" | "received" | "settling" | "settled");
        if written {
            assert_eq!(fs::read_to_string(path.join("frames"))?, format!("{ID}\n"));
        } else {
            assert!(!path.join("frames").exists());
        }
    }
    Ok(())
}

#[tokio::test]
async fn lost_delivery_survives_return_and_an_older_main_view() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let d = handler(seed(path, false)?, path, Mode::Lost);
    assert!(send(&d).await.is_err());
    d.ledger
        .core::<rows::SessionTables, _>(WriteClass::Control, |tx| {
            binding::change_part(
                tx,
                "s",
                binding::part(tx, "s")?,
                binding::Part {
                    place: binding::Place::Main,
                    generation: 2,
                },
            )?;
            rows::give_back(tx, "s")?;
            // The restored Main view lacks any evidence of this send. Home keeps it.
            assert!(!bridge_allowed(tx, "s", "item", None)?);
            assert!(!bridge_allowed(tx, "s", "another", Some("m"))?);
            assert!(bridge_allowed(tx, "s", "another", Some("new"))?);
            rows::take(tx, "s")?;
            binding::change_part(
                tx,
                "s",
                binding::part(tx, "s")?,
                binding::Part {
                    place: binding::Place::Actor,
                    generation: 3,
                },
            )?;
            Ok(())
        })
        .await?;
    assert!(send(&d).await.is_err());
    assert_eq!(fs::read_to_string(path.join("frames"))?, format!("{ID}\n"));
    Ok(())
}

#[tokio::test]
async fn clear_during_admission_fences_the_leaving_commit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let d = handler(seed(path, false)?, path, Mode::ClearDuringAdmission);
    assert!(send(&d).await.is_err());
    assert_eq!(d.transport.admissions.load(Ordering::SeqCst), 1);
    assert!(!path.join("frames").exists());
    let count: i64 = d.ledger.read(|db| {
        Ok(
            db.query_row("SELECT count(*) FROM core_delivery_sends", [], |row| {
                row.get(0)
            })?,
        )
    })?;
    assert_eq!(count, 0);
    Ok(())
}
