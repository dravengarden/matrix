use std::{
    fs::{self, OpenOptions},
    io::Write as _,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

use crate::actor_ledger::WriteClass;
use crate::remote_runtime::handoff::Settled;
use crate::session_binding::{Binding, Release, workers::Epoch};

use super::super::{EffectOutcome, FROM_SEQ, Origin};
use super::*;
use crate::{
    actor_ledger::{
        Attempt, Authority, EffectClass, EffectIntent, HomeWriter, RecoveryEvidence, Startup,
        Transition, TransitionPriority,
    },
    matrix_session_rules::{
        Now, Rules, Status,
        session::{
            Command, Context, Facts, Identity, Input, Kind, New, Session, State, Text as PromptText,
        },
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
    prompt_request(false)
}

fn prompt_request(requested: bool) -> EffectRequest {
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
            requested,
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
    seed_prompt(dir, paused, false)
}

fn seed_prompt(dir: &Path, paused: bool, requested: bool) -> Result<HomeWriter> {
    let mut state = submitted();
    state.paused = paused;
    state.sent.as_mut().unwrap().requested = requested;
    seed_state(dir, &state)
}

fn seed_state(dir: &Path, state: &State) -> Result<HomeWriter> {
    let mut home = open(dir)?;
    home.install_core::<rows::SessionTables>()?;
    home.install_core::<Sends>()?;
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
            "INSERT INTO core_session_workers(session_id, epoch, agent_no, state, changed_at_ms, cwd, login_counts)
             VALUES('s','worker',1,'current',1,'/work',0)",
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
    let requested = state.sent.as_ref().unwrap().requested;
    commit_prompt(&mut home, state, &prompt_request(requested), 0)?;
    Ok(home)
}

fn decide(state: &State, command: Command) -> State {
    let facts = facts();
    Session::decide(state, Input { facts, command }, Now::from_unix_ms(1000))
        .unwrap()
        .state
}

fn facts() -> Facts {
    Facts {
        prompts_held: false,
        open: true,
        context: Context::Open,
        unread: false,
        known: Vec::new(),
    }
}

fn submitted() -> State {
    decide(
        &State::new(Identity::default(), Status::Running),
        Command::Submit {
            new: New {
                id: "item".into(),
                cmid: Some("m".into()),
                kind: Kind::Prompt,
                text: PromptText::Given,
            },
            origin: Some(Origin::Owner),
            by: Origin::Owner,
            front: false,
            managed: false,
        },
    )
}

fn commit_prompt(
    home: &mut HomeWriter,
    state: &State,
    request: &EffectRequest,
    revision: i64,
) -> Result<crate::actor_ledger::Receipt> {
    let effects = [EffectIntent {
        effect_id: &request.effect_id,
        class: EffectClass::Unverifiable,
        payload: &serde_json::to_vec(&request.payload)?,
        reservation: 0,
    }];
    hit("before-intent")?;
    let receipt = commit_state(home, state, &request.effect_id, revision, &effects)?;
    hit("intent")?;
    let home_epoch = home.epoch()?;
    let attempt = home.start_attempt(&Attempt {
        effect_id: request.effect_id.clone(),
        home_epoch,
        attempt_generation: 0,
    })?;
    hit("attempt")?;
    home.mark_may_have_sent(&attempt)?;
    hit("claimed")?;
    Ok(receipt)
}

fn commit_state(
    home: &mut HomeWriter,
    state: &State,
    op_id: &str,
    revision: i64,
    effects: &[EffectIntent<'_>],
) -> Result<crate::actor_ledger::Receipt> {
    let snapshot: Value = serde_json::from_slice(&snapshot::encode::<Session>(state)?)?;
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
        expected_revision: revision,
        op_id,
        request_digest: [1; 32],
        created_at_ms: chrono::Utc::now().timestamp_millis(),
        state: &serde_json::to_vec(&json!({"state":snapshot}))?,
        messages: &[],
        wakes: &[],
        objects: &[],
        effects,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Normal,
    Recovery,
    Hold,
    Spacing,
    Limit,
    WrongReceipt,
    Lost,
    Claude,
    Named,
    NamedAtPrepare,
    ForeignAdmission,
    Repeated,
    Refused,
    Disconnected,
    Expired,
    Policy,
    ClearAtGate,
    OutdatedAtGate,
    PauseDuringPrepare,
    StopAtGate,
    StopAfterGate,
    CancelAtGate,
    HoldAtGate,
    OwnerAtGate,
    RestoreAtGate,
    RestoreAfterWrite,
    ChangeDuringAdmission(&'static str),
}

use crate::provider_account::ProviderAccountId;
use tokio::sync::RwLock;

struct Fake {
    provider: String,
    ownership: Arc<RwLock<()>>,
    starts: AtomicUsize,
    ledger: Ledger,
    path: PathBuf,
    permits: Arc<Semaphore>,
    admissions: AtomicUsize,
    mode: Mode,
}

struct Prepared {
    provider: String,
    account: ProviderAccountId,
}
impl ports::Identity for Prepared {
    fn session(&self) -> &str {
        "s"
    }
    fn provider(&self) -> &str {
        &self.provider
    }
    fn account(&self) -> &ProviderAccountId {
        &self.account
    }
}

struct Start(std::rc::Rc<Expected>);
impl Admitted for Start {
    fn is_for(&self, session: &str, prompt: u64, worker: &str) -> bool {
        self.0.session == session && self.0.prompt == prompt && self.0.worker == worker
    }
}
fn no(reason: &str, account: bool) -> Refusal {
    Refusal {
        reason: reason.into(),
        account,
        passes: true,
        unknown: None,
    }
}

fn named() -> ProviderAccountId {
    ProviderAccountId::try_from("00000000-0000-0000-0000-000000000001".to_owned()).unwrap()
}

impl Ports for Fake {
    type SessionIdentity = Prepared;
    type AdmittedPrompt = Start;
    type Runtime = Self;
    fn connection(&self) -> &Self {
        self
    }
    fn places(&self) -> Arc<Semaphore> {
        self.permits.clone()
    }
    fn ownership(&self, _: &str) -> Arc<RwLock<()>> {
        self.ownership.clone()
    }
    fn line(&self, _: &str) -> Option<Line> {
        let account = if self.mode == Mode::Named {
            named()
        } else {
            ProviderAccountId::default()
        };
        Some(Line {
            provider: self.provider.clone(),
            account: account.as_str().into(),
        })
    }
    fn prompt_start_seq(&self, _: &Connection, _: &str) -> Result<u64> {
        Ok(7)
    }
    async fn prepare(
        &self,
        _: &PromptRows,
        _: &LocalCas,
        expected: Expected,
    ) -> Result<Prepared, Refusal> {
        assert_eq!(
            expected,
            Expected {
                session: "s".into(),
                owner: 1,
                part: 1,
                binding: 1,
                worker: "worker".into(),
                prompt: if self.mode == Mode::Recovery { 2 } else { 1 }
            }
        );
        hit("preparing").unwrap();
        self.admissions.fetch_add(1, Ordering::SeqCst);
        if self.mode == Mode::Limit {
            return Err(no("limit", true));
        }
        if self.mode == Mode::PauseDuringPrepare {
            self.ledger
                .write_async(WriteClass::Control, |home| {
                    let mut before = submitted();
                    before.sent.as_mut().unwrap().requested = false;
                    let paused = decide(&before, Command::Pause { on: true });
                    assert!(paused.is_paused());
                    commit_state(home, &paused, "pause", 1, &[])
                })
                .await
                .unwrap();
        }
        if let Mode::ChangeDuringAdmission(sql) = self.mode {
            self.ledger
                .core::<rows::SessionTables, _>(WriteClass::Control, move |tx| {
                    tx.execute(sql, [])?;
                    Ok(())
                })
                .await
                .unwrap();
        }
        Ok(Prepared {
            provider: self.provider.clone(),
            account: if self.mode == Mode::NamedAtPrepare {
                named()
            } else {
                ProviderAccountId::default()
            },
        })
    }
    async fn admit_dispatch(&self, _: &str) -> Result<(), Refusal> {
        if self.mode == Mode::Policy {
            Err(no("policy", false))
        } else {
            Ok(())
        }
    }
    fn admit(
        &self,
        _: &Connection,
        _: &LocalCas,
        expected: &Expected,
        _: &Prepared,
    ) -> Result<Start, Refusal> {
        if matches!(self.mode, Mode::Hold | Mode::Spacing) {
            return Err(no("blocked", true));
        }
        hit("admitting").unwrap();
        let mut for_prompt = expected.clone();
        if self.mode == Mode::ForeignAdmission {
            for_prompt.prompt += 1;
        }
        self.starts.fetch_add(1, Ordering::SeqCst);
        Ok(Start(std::rc::Rc::new(for_prompt)))
    }
}

impl Transport for Fake {
    fn hand_off(
        &self,
        prompt: Handoff,
        gate: FinalGate,
        stopped: super::handoff::StopCheck,
    ) -> impl Future<Output = Settled> + Send {
        let (mode, ledger, path, ownership) = (
            self.mode,
            self.ledger.clone(),
            self.path.clone(),
            self.ownership.clone(),
        );
        async move {
            assert!(ownership.try_write().is_err());
            let (effect, message) = if mode == Mode::Recovery {
                (NEW_ID, "fresh")
            } else {
                (ID, "m")
            };
            assert_eq!(prompt.command_id, format!("handoff:{effect}"));
            assert_eq!(prompt.content[0]["text"], "hello");
            assert_eq!(prompt.cmid.as_deref(), Some(message));
            assert_eq!(prompt.provider, "codex");
            assert!(prompt.account.is_default());
            let marked: String = ledger
                .read(|db| {
                    Ok(db.query_row(
                        "SELECT command_id FROM core_delivery_sends WHERE effect=? AND outcome='unknown'",
                        [effect],
                        |row| row.get(0),
                    )?)
                })
                .unwrap();
            assert_eq!(marked, prompt.command_id);
            if mode == Mode::ClearAtGate {
                clear(&ledger).await;
            }
            if mode == Mode::OutdatedAtGate {
                ledger
                    .core::<rows::SessionTables, _>(WriteClass::Control, |tx| {
                        tx.execute("UPDATE core_session_bindings SET cwd='/new'", [])?;
                        Ok(())
                    })
                    .await
                    .unwrap();
            }
            if matches!(
                mode,
                Mode::StopAtGate | Mode::CancelAtGate | Mode::HoldAtGate
            ) {
                ledger
                    .write_async(WriteClass::Control, move |home| {
                        let mut state = submitted();
                        let sent = state.sent.as_mut().unwrap();
                        sent.requested = false;
                        match mode {
                            Mode::StopAtGate => state.stop_asked = true,
                            Mode::CancelAtGate => sent.cancelled = true,
                            Mode::HoldAtGate => state.delivery_hold = Some("held".into()),
                            _ => unreachable!(),
                        }
                        commit_state(home, &state, "stop-or-hold", 1, &[])
                    })
                    .await
                    .unwrap();
            }
            if mode == Mode::OwnerAtGate {
                ledger
                    .core::<rows::SessionTables, _>(WriteClass::Control, |tx| {
                        rows::give_back(tx, "s")
                    })
                    .await
                    .unwrap();
            }
            if mode == Mode::RestoreAtGate {
                restore(&ledger).await;
            }
            hit("before-gate").unwrap();
            let outcome = match mode {
                Mode::Repeated => Outcome::Repeated,
                Mode::Disconnected => Outcome::NotWritten(NotWritten::NotConnected),
                Mode::Expired => Outcome::NotWritten(NotWritten::TooLate),
                _ => match gate() {
                    Err(reason) => Outcome::NotWritten(NotWritten::Gate(reason)),
                    Ok(()) => {
                        hit("admitted").unwrap();
                        if mode == Mode::StopAfterGate {
                            ledger
                                .write_async(WriteClass::Control, |home| {
                                    let mut state = submitted();
                                    state.status = Status::Busy;
                                    let state =
                                        decide(&state, Command::AskStop { by: Origin::Owner });
                                    assert!(state.stop_asked);
                                    commit_state(home, &state, "stop-after-gate", 1, &[])
                                })
                                .await
                                .unwrap();
                        }
                        let mut file = OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(path)
                            .unwrap();
                        hit("before-write").unwrap();
                        writeln!(file, "{}", prompt.command_id).unwrap();
                        file.sync_all().unwrap();
                        hit("written").unwrap();
                        if stopped().unwrap() {
                            writeln!(file, "cancel {} {}", prompt.worker_epoch, prompt.turn_id)
                                .unwrap();
                        }
                        match mode {
                            Mode::Lost | Mode::StopAfterGate => Outcome::Unknown,
                            Mode::Refused => Outcome::Refused("worker refused".into()),
                            _ => Outcome::Delivered,
                        }
                    }
                },
            };
            hit("reply").unwrap();
            if mode == Mode::RestoreAfterWrite {
                restore(&ledger).await;
            }
            Settled {
                session_id: prompt.session_id,
                part: prompt.part,
                worker_epoch: if mode == Mode::WrongReceipt {
                    "other".into()
                } else {
                    prompt.worker_epoch
                },
                command_id: prompt.command_id,
                outcome,
            }
        }
    }
}

async fn clear(ledger: &Ledger) {
    ledger
        .core::<rows::SessionTables, _>(WriteClass::Control, |tx| {
            tx.execute("UPDATE core_session_workers SET state='cleared'", [])?;
            Ok(())
        })
        .await
        .unwrap();
}

async fn handler(home: HomeWriter, dir: &Path, mode: Mode) -> Direct<Fake> {
    connected(Ledger::start(home), dir, mode).await
}

async fn connected(ledger: Ledger, dir: &Path, mode: Mode) -> Direct<Fake> {
    let store = Store::connect("sqlite::memory:", dir.join("artifacts"))
        .await
        .unwrap();
    let origins = store.origins();
    origins.locate(dir.to_owned());
    origins.suppose(crate::file_origin::DataFile::Ledger, None);
    Direct {
        store,
        ledger: ledger.clone(),
        floor: dir.join("floor"),
        transport: Arc::new(Fake {
            provider: if mode == Mode::Claude {
                "claude-code"
            } else {
                "codex"
            }
            .into(),
            ownership: Arc::new(RwLock::new(())),
            starts: AtomicUsize::new(0),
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
        let d = handler(seed(path, false)?, path, mode).await;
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
        assert_eq!(
            fs::read_to_string(path.join("frames"))?,
            format!("handoff:{ID}\n")
        );
    }
    Ok(())
}

#[tokio::test]
async fn refuses_claude_named_accounts_and_pause_and_rechecks_final_gates() -> Result<()> {
    for (mode, paused) in [
        (Mode::Claude, false),
        (Mode::Named, false),
        (Mode::NamedAtPrepare, false),
        (Mode::Policy, false),
        (Mode::ClearAtGate, false),
        (Mode::OutdatedAtGate, false),
        (Mode::Disconnected, false),
        (Mode::Expired, false),
        (Mode::ForeignAdmission, false),
        (Mode::Normal, true),
        (Mode::Hold, false),
        (Mode::Spacing, false),
        (Mode::Limit, false),
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path();
        let d = handler(seed(path, paused)?, path, mode).await;
        let reply = send(&d).await?;
        if paused {
            assert_unstarted(&reply);
        } else {
            assert_eq!(reply.outcome, EffectOutcome::NotApplied);
            assert_eq!(reply.result[UNSTARTED], true);
            if mode == Mode::Expired {
                assert_eq!(reply.result["reason"], "handoff expired");
                assert_eq!(d.transport.starts.load(Ordering::SeqCst), 0);
            }
            if matches!(mode, Mode::Hold | Mode::Spacing | Mode::Limit) {
                assert_eq!(reply.result[ACCOUNT_REFUSED], true);
                assert_eq!(reply.result[PASSES], true);
            }
            assert_eq!(send(&d).await?.result, reply.result);
        }
        let prepared = !paused && !matches!(mode, Mode::Claude | Mode::Named);
        assert_eq!(
            d.transport.admissions.load(Ordering::SeqCst),
            usize::from(prepared)
        );
        assert!(!path.join("frames").exists());
    }
    Ok(())
}

#[tokio::test]
async fn owner_return_and_retake_stale_binding_and_old_workers_cannot_send() -> Result<()> {
    for sql in [
        "UPDATE core_session_parts SET place='main'",
        "UPDATE core_session_parts SET place='leaving'",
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
            assert!(!bridge_allowed(
                tx,
                "s",
                "item",
                Some("m"),
                "another-effect",
                false
            )?);
            tx.execute(sql, [])?;
            assert_eq!(
                bridge_allowed(tx, "s", "item", Some("m"), "another-effect", false)?,
                sql.ends_with("'main'")
            );
            Ok(())
        })?;
        let d = handler(home, path, Mode::Normal).await;
        let result = send(&d).await;
        if sql.contains("core_session_workers") {
            assert_unstarted(&result?);
        } else {
            assert!(result.is_err(), "{sql}");
        }
        assert_eq!(d.transport.admissions.load(Ordering::SeqCst), 0);
        assert!(!path.join("frames").exists());
    }
    Ok(())
}

#[cfg(unix)]
mod crash;

#[cfg(unix)]
#[tokio::test]
#[ignore = "child killed by the crash test"]
async fn child() -> Result<()> {
    let dir = PathBuf::from(std::env::var("DIRECT_TEST_HOME")?);
    let mode = match std::env::var("DIRECT_TEST_REPLY")?.as_str() {
        "delivered" => Mode::Normal,
        "refused" => Mode::Refused,
        "lost" => Mode::Lost,
        "expired" => Mode::Expired,
        _ => bail!("unknown fixture"),
    };
    let d = handler(seed(&dir, false)?, &dir, mode).await;
    if mode == Mode::Lost {
        assert!(send(&d).await.is_err());
        hit("lost")?;
    } else if mode == Mode::Refused {
        record_refusal(&d, send(&d).await?).await?;
    } else {
        send(&d).await?;
    }
    bail!("kill point missed")
}

#[cfg(unix)]
#[tokio::test]
async fn kills_on_both_sides_of_each_commit_and_write_never_repeat() -> Result<()> {
    crash::matrix().await
}

#[tokio::test]
async fn lost_delivery_survives_return_and_an_older_main_view() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let d = handler(seed(path, false)?, path, Mode::Lost).await;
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
            assert!(!bridge_allowed(
                tx,
                "s",
                "item",
                None,
                "another-effect",
                false
            )?);
            assert!(!bridge_allowed(
                tx,
                "s",
                "another",
                Some("m"),
                "another-effect",
                false
            )?);
            assert!(!bridge_allowed(
                tx,
                "s",
                "another",
                Some("new"),
                "another-effect",
                false
            )?);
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
    assert_eq!(
        fs::read_to_string(path.join("frames"))?,
        format!("handoff:{ID}\n")
    );
    Ok(())
}

#[tokio::test]
async fn pause_during_prepare_returns_the_prompt_without_marking_or_writing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let d = handler(seed(path, false)?, path, Mode::PauseDuringPrepare).await;
    let reply = send(&d).await?;
    assert_unstarted(&reply);
    assert_eq!(reply.result["reason"], "session paused");
    assert_eq!(d.transport.admissions.load(Ordering::SeqCst), 1);
    assert_eq!(d.transport.starts.load(Ordering::SeqCst), 0);
    assert!(!path.join("frames").exists());
    d.ledger.read(|db| {
        let count: i64 = db.query_row("SELECT count(*) FROM core_delivery_sends", [], |row| {
            row.get(0)
        })?;
        assert_eq!(count, 0);
        Ok(())
    })
}

#[tokio::test]
async fn conflicting_delivery_evidence_cannot_return_a_prompt() -> Result<()> {
    for stage in [Stage::Delivered, Stage::Unconfirmed] {
        let dir = tempfile::tempdir()?;
        let mut state = submitted();
        let sent = state.sent.as_mut().unwrap();
        sent.requested = false;
        sent.stage = stage;
        let d = handler(seed_state(dir.path(), &state)?, dir.path(), Mode::Normal).await;
        assert!(send(&d).await.is_err());
        assert_eq!(d.transport.admissions.load(Ordering::SeqCst), 0);
        assert!(!dir.path().join("frames").exists());
    }
    Ok(())
}

#[tokio::test]
async fn withdrawn_prompt_returns_unstarted_only_for_the_matching_effect() -> Result<()> {
    for cancelled in [true, false] {
        let dir = tempfile::tempdir()?;
        let mut state = submitted();
        let sent = state.sent.as_mut().unwrap();
        sent.requested = false;
        sent.cancelled = cancelled;
        sent.over = !cancelled;
        let d = handler(seed_state(dir.path(), &state)?, dir.path(), Mode::Normal).await;
        let mut foreign = request();
        foreign.payload["item"] = json!("another");
        assert!(
            d.dispatch_from(foreign, d.transport.places().try_acquire_owned()?)
                .await
                .is_err()
        );
        let reply = send(&d).await?;
        assert_unstarted(&reply);
        assert_eq!(reply.result["reason"], "prompt no longer leaving");
        assert_eq!(d.transport.admissions.load(Ordering::SeqCst), 0);
        assert!(!dir.path().join("frames").exists());
    }
    Ok(())
}

#[tokio::test]
async fn changes_during_admission_fence_the_leaving_commit() -> Result<()> {
    for sql in [
        "UPDATE core_session_parts SET generation=2",
        "UPDATE core_session_bindings SET revision=2",
        "UPDATE core_session_workers SET state='cleared'",
        "UPDATE core_session_owners SET generation=2",
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path();
        let d = handler(seed(path, false)?, path, Mode::ChangeDuringAdmission(sql)).await;
        let result = send(&d).await;
        if sql.contains("core_session_workers") {
            assert_unstarted(&result?);
        } else {
            assert!(result.is_err(), "{sql}");
        }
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
    }
    Ok(())
}

#[tokio::test]
async fn repeated_is_uncertain_and_only_a_definite_refusal_returns() -> Result<()> {
    for mode in [Mode::Repeated, Mode::Refused] {
        let dir = tempfile::tempdir()?;
        let path = dir.path();
        let d = handler(seed(path, false)?, path, mode).await;
        for _ in 0..2 {
            let reply = send(&d).await;
            if mode == Mode::Repeated {
                assert!(reply.is_err());
                let access = PromptAccess::acquire(Some(&d.store), &d.ledger, "s", 1, true).await;
                assert!(
                    !access
                        .here
                        .rows(|db, session| Sends::available(
                            db,
                            session,
                            "another",
                            Some("new"),
                            NEW_ID,
                            true
                        ))
                        .await?
                );
            } else {
                let reply = reply?;
                assert_eq!(reply.outcome, EffectOutcome::NotApplied);
                assert_eq!(reply.result[UNSTARTED], false);
            }
        }
        assert_eq!(
            d.transport.starts.load(Ordering::SeqCst),
            usize::from(mode == Mode::Refused)
        );
        assert_eq!(path.join("frames").exists(), mode == Mode::Refused);
        assert!(d.transport.ownership.try_write().is_ok());
    }
    Ok(())
}

/// The process died after the binding commit and before stopping the old
/// worker. Its row still says current when the sender first looks.
#[tokio::test]
async fn old_worker_left_running_after_reload_or_sign_in_gets_no_prompt() -> Result<()> {
    for change in [
        "UPDATE core_session_bindings SET revision=revision+1, provider_version='next'",
        "UPDATE core_session_bindings SET revision=revision+1, provider_generation_digest='new'",
        "UPDATE core_session_bindings SET revision=revision+1, cwd='/new'",
        "UPDATE core_session_bindings SET revision=revision+1, provider_auth_generation=2",
        "UPDATE core_session_bindings SET revision=revision+1, agent_no=2",
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path();
        let mut home = seed(path, false)?;
        home.core::<rows::SessionTables, _>(|tx| {
            if change.contains("provider_auth_generation") {
                tx.execute("UPDATE core_session_workers SET login_counts=1", [])?;
            }
            tx.execute(change, [])?;
            let workers = binding::workers(tx, "s")?;
            assert_eq!(workers.get("worker"), Some(Epoch::Outdated));
            assert_eq!(workers.current(), None);
            Ok(())
        })?;
        let d = handler(home, path, Mode::Normal).await;
        assert_unstarted(&send(&d).await?);
        assert_eq!(d.transport.admissions.load(Ordering::SeqCst), 0);
        assert_eq!(d.transport.starts.load(Ordering::SeqCst), 0);
        assert!(!path.join("frames").exists());
    }
    Ok(())
}

#[tokio::test]
async fn only_codex_of_all_provider_manifests_reaches_admission_and_handoff() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    let mut providers = std::collections::BTreeSet::new();
    for plugin in fs::read_dir(root)? {
        let path = plugin?.path();
        if !fs::metadata(&path)?.is_dir() {
            continue;
        }
        let manifest = path.join("provider.json");
        if !manifest.try_exists()? {
            continue;
        }
        let document: Value = serde_json::from_slice(&fs::read(&manifest)?)?;
        let id = document["id"].as_str().unwrap();
        assert!(providers.insert(id.to_owned()), "duplicate provider {id}");
        let dir = tempfile::tempdir()?;
        let path = dir.path();
        let mut d = handler(seed(path, false)?, path, Mode::Normal).await;
        Arc::get_mut(&mut d.transport).unwrap().provider = id.to_owned();
        let reply = send(&d).await?;
        let allowed = id == "codex";
        let expected = if allowed {
            EffectOutcome::Applied
        } else {
            EffectOutcome::NotApplied
        };
        assert_eq!(reply.outcome, expected, "{id}");
        assert_eq!(
            d.transport.admissions.load(Ordering::SeqCst),
            usize::from(allowed),
            "{id}"
        );
        assert_eq!(
            d.transport.starts.load(Ordering::SeqCst),
            usize::from(allowed),
            "{id}"
        );
        assert_eq!(path.join("frames").exists(), allowed, "{id}");
    }
    for id in [
        "codex",
        "claude-code",
        "claude-deepseek",
        "matrix-pi-anthropic",
    ] {
        assert!(providers.contains(id), "missing manifest for {id}");
    }
    assert_eq!(handoff::PROVIDERS, &["codex"]);
    Ok(())
}

#[tokio::test]
async fn default_worker_ignores_login_generation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut home = seed(dir.path(), false)?;
    home.core::<rows::SessionTables, _>(|tx| {
        tx.execute(
            "UPDATE core_session_bindings SET provider_auth_generation=2",
            [],
        )?;
        assert_eq!(binding::workers(tx, "s")?.current(), Some("worker"));
        Ok(())
    })?;
    let d = handler(home, dir.path(), Mode::Normal).await;
    assert_eq!(send(&d).await?.outcome, EffectOutcome::Applied);
    Ok(())
}

fn assert_unstarted(reply: &EffectReply) {
    assert_eq!(reply.outcome, EffectOutcome::NotApplied);
    assert_eq!(reply.result[UNSTARTED], true);
    assert_eq!(reply.result[PASSES], true);
}

#[tokio::test]
async fn only_a_person_with_a_fresh_message_can_send_a_parked_item_again() -> Result<()> {
    for (requested, stage, old_message, allowed) in [
        (true, "parked", "old", true),
        (false, "parked", "old", false),
        (true, "unconfirmed", "old", false),
        (true, "parked", "m", false),
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path();
        let mut home = seed_prompt(path, false, requested)?;
        home.core::<rows::SessionTables, _>(|tx| {
            tx.execute(
                "INSERT INTO core_session_prompts SELECT session_id,generation,0,item_id,?,
                 origin,sender,'old-effect',?,NULL,0,0 FROM core_session_prompts WHERE effect_id=?",
                (old_message, stage, ID),
            )?;
            Ok(())
        })?;
        home.core::<Sends, _>(|tx| {
            tx.execute(
                "INSERT INTO core_delivery_sends VALUES
                 ('old-effect','handoff:old-effect','s',1,0,'item',?,1,1,'worker','unknown',NULL)",
                [old_message],
            )?;
            Ok(())
        })?;
        let d = handler(home, path, Mode::Normal).await;
        for _ in 0..2 {
            let result = d
                .dispatch_from(
                    prompt_request(requested),
                    d.transport.places().acquire_owned().await?,
                )
                .await;
            if allowed {
                assert_eq!(result?.outcome, EffectOutcome::Applied);
            } else {
                assert!(result.is_err());
            }
        }
        assert_eq!(
            d.transport.starts.load(Ordering::SeqCst),
            usize::from(allowed)
        );
        d.ledger.read(|db| {
            let outcome: String = db.query_row(
                "SELECT outcome FROM core_delivery_sends WHERE effect='old-effect'",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(outcome, "unknown");
            Ok(())
        })?;
    }
    Ok(())
}

const NEW_ID: &str = "session/s/prompt/1/2";

#[tokio::test]
async fn unknown_then_no_trace_then_owner_send_draft_writes_one_new_frame() -> Result<()> {
    async fn dispatch(d: &Direct<Fake>, request: EffectRequest) -> Result<EffectReply> {
        d.dispatch_from(request, d.transport.places().try_acquire_owned()?)
            .await
    }
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let mut d = handler(seed_prompt(path, false, true)?, path, Mode::Lost).await;
    assert!(dispatch(&d, prompt_request(true)).await.is_err());
    use super::super::super::{SessionActor, Turn, load, sought};
    let actor = SessionActor::new(d.ledger.cas().clone());
    let mut before = submitted();
    before.sent.as_mut().unwrap().requested = true;
    let mut fresh = None;
    for revision in 1..=3 {
        let turn = Turn {
            actor: &actor,
            id: "s",
            generation: 1,
            now_ms: revision,
            before,
            supervision: None,
            asked: None,
            by_message: false,
            unstarted: false,
        };
        let command = match revision {
            1 => Command::Unconfirmed { epoch: 1 },
            2 => {
                let ids = sought("s", 1, turn.before.sent.as_ref().unwrap());
                Command::NoTrace {
                    epoch: 1,
                    absent: ids.clone(),
                    own: ids,
                }
            }
            _ => {
                assert_eq!(turn.before.drafts[0].kind, Kind::Recovery);
                Command::SendDraft {
                    id: "item".into(),
                    cmid: Some("fresh".into()),
                    front: false,
                    by: Origin::Owner,
                }
            }
        };
        turn.may_be(&command)?;
        let message = (revision == 3).then(|| "fresh".to_owned());
        let decision = turn.decide(
            Input {
                facts: facts(),
                command,
            },
            None,
            message,
            None,
        )?;
        before = load(decision.state)?;
        let write = decision.rows.unwrap();
        let next = before.clone();
        let request = if revision == 3 {
            let [effect] = decision.effects.as_slice() else {
                panic!("expected exactly one new send")
            };
            assert_eq!(effect.effect_id, NEW_ID);
            let sent = next.sent.as_ref().unwrap();
            assert!(sent.requested);
            assert_eq!(sent.item.id, "item");
            assert_eq!(sent.item.cmid.as_deref(), Some("fresh"));
            fresh = Some(EffectRequest {
                effect_id: effect.effect_id.clone(),
                payload: effect.payload.clone(),
                ..prompt_request(true)
            });
            fresh.clone()
        } else {
            assert!(decision.effects.is_empty());
            None
        };
        d.ledger
            .write_async(WriteClass::Control, move |home| {
                let receipt = if let Some(request) = request {
                    commit_prompt(home, &next, &request, revision)?
                } else {
                    commit_state(home, &next, &format!("decision-{revision}"), revision, &[])?
                };
                write(home, &receipt)?;
                if revision == 2 {
                    home.core::<rows::SessionTables, _>(|tx| {
                        tx.execute("UPDATE core_session_parts SET place='main'", [])?;
                        assert!(bridge_allowed(
                            tx,
                            "s",
                            "item",
                            Some("fresh"),
                            NEW_ID,
                            true
                        )?);
                        assert!(!bridge_allowed(tx, "s", "item", Some("fresh"), ID, true)?);
                        assert!(!bridge_allowed(tx, "s", "item", Some("m"), NEW_ID, true)?);
                        assert!(!bridge_allowed(
                            tx,
                            "s",
                            "item",
                            Some("fresh"),
                            NEW_ID,
                            false
                        )?);
                        tx.execute("UPDATE core_session_parts SET place='actor'", [])?;
                        Ok(())
                    })?;
                }
                Ok(())
            })
            .await?;
    }
    let fresh = fresh.unwrap();
    Arc::get_mut(&mut d.transport).unwrap().mode = Mode::Recovery;
    for _ in 0..2 {
        assert!(dispatch(&d, prompt_request(true)).await.is_err());
        assert_eq!(
            dispatch(&d, fresh.clone()).await?.outcome,
            EffectOutcome::Applied
        );
    }
    assert_eq!(
        fs::read_to_string(path.join("frames"))?,
        format!("handoff:{ID}\nhandoff:{NEW_ID}\n")
    );
    Ok(())
}

#[tokio::test]
async fn delivery_hold_returns_only_the_verified_unsent_prompt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let mut state = submitted();
    state.delivery_hold = Some("waiting".into());
    let d = handler(seed_state(path, &state)?, path, Mode::Normal).await;
    // A foreign payload cannot use the hold to claim a definitive refusal.
    assert!(send(&d).await.is_err());
    let reply = d
        .dispatch_from(
            prompt_request(true),
            d.transport.places().acquire_owned().await?,
        )
        .await?;
    assert_unstarted(&reply);
    assert_eq!(reply.result["reason"], "session held");
    assert_eq!(d.transport.admissions.load(Ordering::SeqCst), 0);
    assert!(!path.join("frames").exists());
    d.ledger.read(|db| {
        let count: i64 = db.query_row("SELECT count(*) FROM core_delivery_sends", [], |row| {
            row.get(0)
        })?;
        assert_eq!(count, 0);
        Ok(())
    })
}

const RESTORE: &str = "CREATE TABLE file_restores AS SELECT 1 AS epoch";

async fn restore(ledger: &Ledger) {
    ledger
        .core::<rows::SessionTables, _>(WriteClass::Control, |tx| {
            tx.execute(RESTORE, [])?;
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_replaced_ledger_cannot_authorize_or_settle_a_send() -> Result<()> {
    for mode in [
        Mode::Normal,
        Mode::ChangeDuringAdmission(RESTORE),
        Mode::RestoreAtGate,
        Mode::RestoreAfterWrite,
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path();
        let d = handler(seed(path, false)?, path, mode).await;
        if mode == Mode::Normal {
            restore(&d.ledger).await;
        }
        for _ in 0..2 {
            assert!(send(&d).await.is_err());
        }
        let marked = matches!(mode, Mode::RestoreAtGate | Mode::RestoreAfterWrite);
        let access = PromptAccess::acquire(Some(&d.store), &d.ledger, "s", 1, true).await;
        assert!(access.here.rows(|_, _| Ok(())).await.is_err());
        let written = mode == Mode::RestoreAfterWrite;
        assert_eq!(
            d.transport.starts.load(Ordering::SeqCst),
            usize::from(written)
        );
        assert_eq!(path.join("frames").exists(), written);
        d.ledger.read(|db| {
            let rows: (i64, i64) = db.query_row(
                "SELECT count(*), count(*) FILTER (WHERE outcome='unknown') FROM core_delivery_sends",
                [], |row| Ok((row.get(0)?, row.get(1)?)))?;
            let count = i64::from(marked);
            assert_eq!(rows, (count, count));
            Ok(())
        })?;
    }
    Ok(())
}

#[tokio::test]
async fn a_snapshot_cannot_answer_even_a_remembered_receipt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let d = handler(seed(path, false)?, path, Mode::Normal).await;
    assert_eq!(send(&d).await?.outcome, EffectOutcome::Applied);
    let file = Connection::open(path.join("home.sqlite3"))?;
    file.pragma_update(None, "application_id", crate::file_origin::SNAPSHOT_ID)?;
    assert!(send(&d).await.is_err());
    assert_eq!(
        fs::read_to_string(path.join("frames"))?,
        format!("handoff:{ID}\n")
    );
    Ok(())
}

#[tokio::test]
async fn retained_handle_rejects_a_restore_even_after_another_start_observes_it() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let d = handler(seed(path, false)?, path, Mode::Normal).await;
    let access = PromptAccess::acquire(Some(&d.store), &d.ledger, "s", 1, true).await;
    let here = &access.here;
    here.rows(|_, _| Ok(())).await?;
    restore(&d.ledger).await;
    d.store
        .origins()
        .suppose(crate::file_origin::DataFile::Ledger, Some(1));
    assert!(here.rows(|_, _| Ok(())).await.is_err());
    assert!(here.rows_now(|_, _| Ok(())).is_err());
    assert!(here.change(|_, _| Ok(())).await.is_err());
    assert!(!path.join("frames").exists());
    Ok(())
}

#[tokio::test]
async fn a_gate_checks_committed_stop_cancel_hold_and_owner_before_any_write() -> Result<()> {
    for mode in [
        Mode::StopAtGate,
        Mode::CancelAtGate,
        Mode::HoldAtGate,
        Mode::OwnerAtGate,
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path();
        let d = handler(seed(path, false)?, path, mode).await;
        let result = send(&d).await;
        if mode == Mode::OwnerAtGate {
            assert!(result.is_err());
        } else {
            let reply = result?;
            assert_eq!(reply.outcome, EffectOutcome::NotApplied);
            assert_eq!(reply.result[UNSTARTED], true);
        }
        assert_eq!(d.transport.admissions.load(Ordering::SeqCst), 1);
        assert_eq!(d.transport.starts.load(Ordering::SeqCst), 0);
        assert!(!path.join("frames").exists());
    }
    Ok(())
}

#[tokio::test]
async fn unknown_command_holds_the_session_after_reconnect_and_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let d = handler(seed(path, false)?, path, Mode::Lost).await;
    assert!(send(&d).await.is_err());
    let mut reconnected = Some(connected(d.ledger.clone(), path, Mode::Normal).await);
    drop(d);
    for restart in [false, true] {
        let d = if restart {
            handler(open(path)?, path, Mode::Normal).await
        } else {
            reconnected.take().unwrap()
        };
        assert!(send(&d).await.is_err());
        let access = PromptAccess::acquire(Some(&d.store), &d.ledger, "s", 1, true).await;
        access
            .here
            .rows(|db, session| {
                assert!(!Sends::available(
                    db,
                    session,
                    "different",
                    Some("new"),
                    NEW_ID,
                    true
                )?);
                Ok(())
            })
            .await?;
        assert_eq!(d.transport.admissions.load(Ordering::SeqCst), 0);
        assert_eq!(
            fs::read_to_string(path.join("frames"))?,
            format!("handoff:{ID}\n")
        );
    }
    Ok(())
}

#[tokio::test]
async fn stop_committed_after_gate_follows_the_prompt_even_without_an_answer() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let d = handler(seed(path, false)?, path, Mode::StopAfterGate).await;
    assert!(send(&d).await.is_err());
    assert!(send(&d).await.is_err());
    assert_eq!(
        fs::read_to_string(path.join("frames"))?,
        format!("handoff:{ID}\ncancel worker {ID}\n")
    );
    Ok(())
}

#[tokio::test]
async fn written_refusal_returns_the_full_prompt_to_the_visible_queue() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let d = handler(seed(path, false)?, path, Mode::Refused).await;
    record_refusal(&d, send(&d).await?).await?;
    visible_prompt(&d).await?;
    assert_eq!(
        fs::read_to_string(path.join("frames"))?,
        format!("handoff:{ID}\n")
    );
    Ok(())
}

async fn record_refusal(d: &Direct<Fake>, reply: EffectReply) -> Result<()> {
    use super::super::super::{Known, SessionActor, inbox, load, shown, transfers};
    use crate::actor_runtime::Delivered;

    assert_eq!(reply.outcome, EffectOutcome::NotApplied);
    assert_eq!(reply.result[UNSTARTED], false);
    let actor = SessionActor::new(d.ledger.cas().clone());
    let state = serde_json::from_slice(&snapshot::encode::<Session>(&submitted())?)?;
    let decision = actor.delivered(
        "s",
        1,
        Some(state),
        Delivered::Effect {
            payload: json!({"effectId":ID, "outcome":"not_applied", "result":reply.result}),
        },
        Known {
            generation: Some(1),
            messages: Vec::new(),
            request: None,
            texts: shown::Texts::new(),
            prompts_held: false,
            brings_hold: false,
            ended: false,
            work: inbox::Rows::default(),
            transfer: transfers::Known::default(),
        },
    )?;
    assert!(decision.effects.is_empty());
    let after = load(decision.state)?;
    assert!(after.sent.is_none());
    let write = decision.rows.unwrap();
    hit("before-return")?;
    d.ledger
        .write_async(WriteClass::Control, move |home| {
            let receipt = commit_state(home, &after, "refusal", 1, &[])?;
            write(home, &receipt)?;
            Ok(())
        })
        .await?;
    hit("returned")
}

async fn visible_prompt(d: &Direct<Fake>) -> Result<()> {
    use super::super::super::{load, shown};

    let access = PromptAccess::acquire(Some(&d.store), &d.ledger, "s", 1, true).await;
    let cas = d.ledger.cas().clone();
    let queue = access
        .here
        .rows(move |db, session| {
            let state: Vec<u8> = db.query_row(
                "SELECT state FROM actors WHERE actor='session:s'",
                [],
                |row| row.get(0),
            )?;
            let snapshot: Value = serde_json::from_slice(&state)?;
            let state = load(Some(snapshot["state"].clone()))?;
            Ok(shown::rows(&state, shown::texts(db, &cas, session)?).queue)
        })
        .await?;
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].item, "item");
    assert!(queue[0].text);
    assert_eq!(queue[0].row.text, "hello");
    Ok(())
}
