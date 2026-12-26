//! `workflow:<id>` beside the notices and made-up sessions, compared with what the
//! main Store does with the same steps, from the start or from an import on.
use super::{moved::import, new_work::NothingNew, *};
use crate::server::task_actor;
use crate::server::workflow_actor::{self, Command as Say, Reply as Said, Step, WorkflowActor};
use crate::store::{
    Store,
    background_commands::BackgroundCommandRecord as Record,
    fixtures::{workflow, workflow_agent},
    notices::moving::WorkCommands,
    subagents::{AdmitSubagentStart, AdmitSubagentStartOutcome, SubagentWorkspaceMode},
    tasks::{TaskCommands, steps},
    workflows::{
        ledger::{self as rows, Entry as Row, Touches, WorkflowCommands, WorkflowTables},
        rules::{Gone, Load},
        types::{
            AdmitWorkflowAgentOutcome as Added, AdmitWorkflowAgentTurn,
            AdmitWorkflowOutcome as Admission, RecordWorkflowAgentFinish,
            RecordWorkflowAgentFinishOutcome as Finished, RecordWorkflowEvent,
            RecordWorkflowEventOutcome as Told, RpcReserveOutcome as Reserved,
            SettleWorkflowAgentTurnEnd, SettleWorkflowTerminal,
            WorkflowAgentCloseOutcome as Closed, WorkflowAgentRecord, WorkflowEventKind,
            WorkflowHandoffState as Handoff, WorkflowRecord, WorkflowRpcKind, WorkflowState,
            completion_id_for_workflow,
        },
    },
};

const PARENTS: [&str; 2] = ["a", "b"];

async fn open_home(path: &Path) -> Result<Host> {
    let host = home(path).await?.with_rust_actor(WorkflowActor);
    host.ledger().install_core::<WorkflowTables>()?;
    Ok(host)
}

async fn main_store(dir: &Path) -> Result<Store> {
    let url = format!("sqlite://{}?mode=rwc", dir.join("main.sqlite").display());
    let store = Store::connect(&url, dir.join("artifacts")).await?;
    store.migrate().await?;
    for id in PARENTS {
        let session = crate::store::fixtures::session(id);
        store.insert_session(&session).await?;
    }
    Ok(store)
}

async fn say(host: &Host, op: &str, id: &str, at_ms: i64, step: &Step) -> Result<Said> {
    let reply = give_step(host, op, id, at_ms, step).await?;
    let reply = anyhow::Context::context(reply, "no reply")?;
    Ok(serde_json::from_value(reply)?)
}

/// `None`: the operation came before.
async fn give_step(
    host: &Host,
    op: &str,
    id: &str,
    at_ms: i64,
    step: &Step,
) -> Result<Option<serde_json::Value>> {
    let actor = format!("workflow:{id}");
    let input = json!(Say {
        at_ms,
        step: step.clone()
    });
    let turn = Turn {
        component: Some("workflows"),
        input,
        ..request(host.ledger().epoch(), &actor, op, 0)
    };
    Ok(host.turn_reply(&turn, None).await?.reply)
}

fn row(host: &Host, id: &str) -> Option<Row> {
    let read = |db: &Connection| rows::one(db, id, Touches::All);
    host.ledger().read(read).unwrap()
}

/// A clear takes the clock of the main Store and not the one of this test. The rules
/// are compared with their times in `the_rules_do_what_the_statements_do`.
fn timeless(mut record: WorkflowRecord) -> WorkflowRecord {
    record.updated_at_ms = 0;
    record
}

fn agents(mut agents: Vec<WorkflowAgentRecord>) -> Vec<WorkflowAgentRecord> {
    for agent in &mut agents {
        agent.updated_at_ms = 0;
    }
    agents
}

fn no(code: &str) -> Said {
    refused(code, false)
}

fn refused(code: &str, again: bool) -> Said {
    let code = code.into();
    Said::Refused { code, again }
}

const fn yes(done: bool) -> Said {
    if done { Said::Yes } else { Said::No }
}

/// What the main Store does with the step, in the words of the actor.
async fn in_main(store: &Store, id: &str, at_ms: i64, step: &Step) -> Result<Said> {
    Ok(match step.clone() {
        Step::Begin { new, .. } => match store.admit_workflow(*new).await? {
            Admission::Admitted(one) => Said::Workflow {
                workflow: one.workflow_id,
                first: true,
            },
            Admission::IdempotentReplay(one) => Said::Workflow {
                workflow: one.workflow_id,
                first: false,
            },
            Admission::OperationConflict => no("operation_conflict"),
            Admission::SessionConcurrencyLimit => refused("session_workflow_limit", true),
            Admission::MachineConcurrencyLimit => refused("machine_workflow_limit", true),
            other => anyhow::bail!("{other:?}"),
        },
        Step::Runs { incarnation } => {
            let run = store.mark_workflow_running(id, &incarnation, at_ms);
            yes(run.await?.is_some())
        }
        Step::Event { new } => match store.record_workflow_event(*new).await? {
            Told::Recorded(event) => Said::Event { seq: event.seq },
            Told::Replay(_) => Said::Replay,
            Told::BudgetExceeded => no("budget_exceeded"),
            Told::Cancelled => no("cancelled"),
            Told::Conflict => no("conflict"),
            Told::WorkflowNotRunning => no("workflow_not_running"),
        },
        Step::End { end } => match store.settle_workflow_terminal(*end).await? {
            Some(end) => {
                let stopped = end.stopped_agents.into_iter();
                let mut stopped: Vec<_> = stopped.map(|agent| agent.agent_id).collect();
                stopped.sort();
                Said::Ended { stopped }
            }
            None => Said::No,
        },
        Step::Take { boot, payload } => {
            let taken = store.try_consume_sync_wait_notice(id, &boot, &payload, at_ms);
            yes(taken.await?.is_some())
        }
        Step::Release { boot } => {
            let told = store.release_sync_wait_and_enqueue(id, &boot, at_ms);
            yes(told.await?)
        }
        Step::Cancel { plan } => {
            let stops = store.mark_workflow_cancelling(id, plan, at_ms);
            yes(stops.await?.is_some())
        }
        Step::TargetClean => {
            store
                .mark_workflow_target_cleanup_confirmed(id, at_ms)
                .await?;
            Said::Yes
        }
        Step::Purged => {
            store.mark_workflow_target_purged(id, at_ms).await?;
            Said::Yes
        }
        Step::FailRpc { rpc, code, message } => {
            let failed = store.settle_workflow_rpc_failure(id, &rpc, &code, &message, at_ms);
            yes(failed.await?)
        }
        step => agent_in_main(store, id, at_ms, step).await?,
    })
}

fn added(answer: Added) -> Said {
    match answer {
        Added::Admitted(agent) => Said::Agent {
            agent: agent.agent_id,
        },
        Added::ReceiptSettled(_) => Said::Replay,
        Added::AgentNotFound => Said::Unknown,
        Added::RetryableCapacity { reason } => refused(reason, true),
        Added::WorkflowNotRunning => no("workflow_not_running"),
        Added::ReceiptCancelled => no("cancelled"),
        Added::AccountStopped => no("account_stopped"),
        Added::AgentNotWaiting => no("agent_not_waiting"),
        Added::AgentSingleShot => no("agent_single_shot"),
        Added::TurnLimitExceeded => no("turn_limit"),
        Added::TotalAgentsLimitExceeded => no("total_agents_limit"),
        Added::RetainedHandleLimitExceeded => no("retained_handle_limit"),
        Added::PermanentCapacityExhausted => no("machine_total_child_limit"),
    }
}

async fn agent_in_main(store: &Store, id: &str, at_ms: i64, step: Step) -> Result<Said> {
    Ok(match step {
        Step::Reserve {
            rpc,
            kind,
            args_hash,
        } => {
            let reserved = store.check_or_reserve_workflow_rpc(id, &rpc, kind, &args_hash, at_ms);
            match reserved.await? {
                Reserved::Reserved => Said::Yes,
                Reserved::Replay(_) => Said::Replay,
                Reserved::BudgetExceeded => no("budget_exceeded"),
                Reserved::Cancelled => no("cancelled"),
                Reserved::Conflict => no("conflict"),
                Reserved::WorkflowNotRunning => no("workflow_not_running"),
            }
        }
        Step::AddAgent { new, .. } => added(store.admit_workflow_agent_run(*new).await?),
        Step::AddTurn { new, .. } => added(store.admit_workflow_agent_turn(*new).await?),
        Step::AgentRuns {
            agent,
            turn,
            workspace,
            branch,
        } => {
            let (workspace, branch) = (workspace.as_deref(), branch.as_deref());
            let runs = store.mark_workflow_agent_running(&agent, turn, workspace, branch, at_ms);
            yes(runs.await?.is_some())
        }
        Step::Dispatch {
            agent,
            turn,
            command,
            epoch,
            floor,
        } => {
            let child = format!("child-{agent}");
            let sent = store.record_workflow_agent_dispatch(
                (&agent, &child),
                turn,
                &command,
                epoch.as_deref(),
                Some(u64::try_from(floor)?),
                at_ms,
            );
            yes(sent.await?)
        }
        Step::Echo { session, seq } => {
            let stamped = store.stamp_workflow_agent_prompt_echo(&session, seq, at_ms);
            yes(stamped.await?)
        }
        Step::Finish { finish } => match store.record_workflow_agent_finish(*finish).await? {
            Finished::Recorded(_) => Said::Yes,
            Finished::AlreadyFinished => no("already_finished"),
            Finished::InvalidTurnOrToken => no("invalid_turn_or_token"),
            Finished::AgentNotRunning => no("agent_not_running"),
        },
        Step::TurnEnd { end } => {
            let ended = store.settle_workflow_agent_turn_end(*end).await?;
            ended.map_or(Said::No, |ended| Said::TurnEnd {
                rpc: ended.rpc_id,
                state: ended.receipt_state,
            })
        }
        Step::CancelRpc { rpc } => {
            let out = store.cancel_workflow_rpc(id, &rpc, at_ms).await?;
            Said::Cancelled {
                cancelled: out.cancelled,
                settled: out.already_settled,
                agent: out.affected_agent.map(|agent| agent.agent_id),
            }
        }
        Step::CloseAgent {
            agent,
            rpc,
            args_hash,
        } => {
            let closed = store.request_workflow_agent_close(id, &agent, &rpc, &args_hash, at_ms);
            match closed.await? {
                Closed::Closed(_) => Said::Yes,
                Closed::Replay(_) => Said::Replay,
                Closed::Conflict => no("conflict"),
                Closed::AgentNotFound => Said::Unknown,
            }
        }
        Step::AgentClean { agent, gone, error } => {
            let clean = store.update_workflow_agent_cleanup_flags(
                &agent,
                gone.runtime,
                gone.target,
                gone.session,
                error.as_deref(),
                at_ms,
            );
            clean.await?.map_or(Said::Unknown, |clean| Said::Clean {
                last: clean.workflow_confirmed,
            })
        }
        other => anyhow::bail!("{other:?}"),
    })
}

/// Who does it besides the main Store: a second one until it moves, then the
/// actors.
enum Other {
    Store(Box<Store>),
    Host(Arc<Host>),
}

/// The way from the Store to the actors.
struct Actors(Arc<Host>, AtomicUsize);

type Sent<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

impl WorkflowCommands for Actors {
    fn step<'a>(&'a self, workflow: &'a str, command: Say) -> Sent<'a, Said> {
        let op = format!("store/{}", self.1.fetch_add(1, Ordering::Relaxed));
        Box::pin(async move { say(&self.0, &op, workflow, command.at_ms, &command.step).await })
    }
}

impl TaskCommands for Actors {
    fn step<'a>(&'a self, id: &'a str, step: steps::Step) -> Sent<'a, Option<(Record, bool)>> {
        let op = format!("task/{}", self.1.fetch_add(1, Ordering::Relaxed));
        Box::pin(async move {
            match super::tasks::say(&self.0, &op, id, step.into()).await? {
                task_actor::Reply::Command(seen) => Ok(Some((seen.record, seen.changed))),
                task_actor::Reply::Unknown => Ok(None),
                other => anyhow::bail!("{other:?}"),
            }
        })
    }

    fn browser<'a>(&'a self, id: &'a str, command: steps::Command) -> Sent<'a, steps::Answer> {
        let op = format!("browser/{}", self.1.fetch_add(1, Ordering::Relaxed));
        Box::pin(async move { super::tasks::browsers::ask(&self.0, &op, id, command).await })
    }
}

/// The Store whose work is in this ledger, as after a start.
pub(super) async fn located(dir: &Path, home: &Path, host: &Arc<Host>) -> Result<Store> {
    let url = format!("sqlite://{}", dir.join("main.sqlite").display());
    let store = Store::connect(&url, dir.join("artifacts")).await?;
    let floor = home.join("floor.json");
    store.locate_notices(Some(home), Some(&floor)).await?;
    // After a restart the operations of this process are new ones.
    let first = usize::from_str_radix(&uuid::Uuid::new_v4().simple().to_string()[..8], 16)?;
    let commands = WorkCommands {
        calls: Arc::new(calls::Commands::new(Arc::clone(host))),
        tasks: Arc::new(Actors(Arc::clone(host), AtomicUsize::new(first))),
        workflows: Arc::new(Actors(Arc::clone(host), AtomicUsize::new(first))),
        notices: Arc::new(Decides(Arc::clone(host), AtomicUsize::new(first))),
        new: Arc::new(NothingNew),
    };
    store.connect_work(host.ledger(), commands).await?;
    Ok(store)
}

struct Pair {
    store: Store,
    other: Other,
    /// The steps go through this Store, whose workflows have moved. Otherwise they go
    /// to the actors at once.
    through: Option<Store>,
    /// Workflow and parent.
    all: Vec<(String, &'static str)>,
    rng: StdRng,
    turns: usize,
    at_ms: i64,
    /// How often the conversation of each parent was cleared.
    clears: BTreeMap<&'static str, u64>,
    /// These were told, or over, before the move.
    told: BTreeSet<String>,
    over: BTreeSet<String>,
    seen: BTreeSet<String>,
}

impl Pair {
    async fn both(&mut self, id: &str, step: Step) -> Result<Said> {
        self.turns += 1;
        let main = in_main(&self.store, id, self.at_ms, &step).await?;
        let begins = matches!(step, Step::Begin { .. });
        let through = self.through.as_ref().filter(|_| !begins);
        let other = match &self.other {
            Other::Host(_) if let Some(store) = through => {
                in_main(store, id, self.at_ms, &step).await?
            }
            Other::Store(store) => in_main(store, id, self.at_ms, &step).await?,
            Other::Host(host) => {
                let op = format!("op/{}", self.turns);
                let first = say(host, &op, id, self.at_ms, &step).await?;
                // The answer was lost, and the host asks again. Nothing is done or
                // allowed twice, and the rows say what became of it.
                let again = give_step(host, &op, id, self.at_ms, &step).await?;
                assert!(again.is_none(), "{op}: {again:?}");
                first
            }
        };
        assert_eq!(other, main, "{}: {step:?}", self.turns);
        self.seen.insert(match &main {
            Said::Refused { code, .. } => code.clone(),
            said => {
                let said = format!("{said:?}");
                let end = said.find([' ', '{']).unwrap_or(said.len());
                format!("{} {}", self.what(&step), &said[..end])
            }
        });
        Ok(main)
    }

    fn what(&self, step: &Step) -> String {
        let moved = match self.other {
            Other::Store(_) => "main",
            Other::Host(_) => "actor",
        };
        let step = json!(step)["do"].as_str().unwrap().to_owned();
        format!("{moved} {step}")
    }

    async fn begin(&mut self) -> Result<()> {
        let parent = PARENTS[self.rng.gen_range(0..2)];
        let id = format!("w{:04}", self.turns);
        let mut new = workflow(&id, parent, self.at_ms);
        if self.rng.gen_bool(0.2) && !self.all.is_empty() {
            let (first, _) = &self.all[self.rng.gen_range(0..self.all.len())];
            new.operation_id = format!("op-{first}");
            new.args_hash = ["hash", "other"][self.rng.gen_range(0..2)].into();
        }
        if self.rng.gen_bool(0.6) {
            new.sync_wait_reserved = true;
            new.sync_wait_owner = Some("boot".into());
            new.sync_wait_lease_until_ms = Some(self.at_ms + 200);
        }
        let begin = Step::Begin {
            new: Box::new(new),
            clear_generation: self.clears.get(parent).copied().unwrap_or(0),
        };
        if let Said::Workflow { first: true, .. } = self.both(&id, begin).await? {
            self.all.push((id.clone(), parent));
            if let Other::Host(host) = &self.other {
                for (n, may) in [(0, Said::Yes), (1, Said::No)] {
                    let op = format!("ask/{id}/{n}");
                    let said = say(host, &op, &id, self.at_ms, &Step::Ask).await?;
                    assert_eq!(said, may, "a start is allowed once");
                }
            }
        }
        Ok(())
    }

    /// Something about the workflow itself.
    async fn run_step(&mut self, id: &str) -> Result<()> {
        let step = match self.rng.gen_range(0..14) {
            0..=4 => Step::Runs {
                incarnation: format!("run-{id}"),
            },
            5 | 6 => Step::Event {
                new: Box::new(RecordWorkflowEvent {
                    workflow_id: id.into(),
                    rpc_id: format!("say-{}", self.turns - self.rng.gen_range(0..2)),
                    args_hash: "h".into(),
                    kind: [WorkflowEventKind::Log, WorkflowEventKind::Phase]
                        [self.rng.gen_range(0..2)],
                    phase_name: None,
                    body: "é".into(),
                    now_ms: self.at_ms,
                }),
            },
            7 | 8 => self.end(id),
            9 => Step::Take {
                boot: "boot".into(),
                payload: "{}".into(),
            },
            10 => Step::Release {
                boot: ["boot", "other"][self.rng.gen_range(0..2)].into(),
            },
            11 => Step::Cancel {
                plan: self.rng.gen_bool(0.3),
            },
            12 => Step::TargetClean,
            _ => Step::Purged,
        };
        self.both(id, step).await?;
        Ok(())
    }

    fn end(&mut self, id: &str) -> Step {
        Step::End {
            end: Box::new(SettleWorkflowTerminal {
                workflow_id: id.into(),
                terminal_state: [WorkflowState::Completed, WorkflowState::Failed]
                    [self.rng.gen_range(0..2)],
                exit_code: Some(0),
                error_line: None,
                error_message: None,
                output_tail: "out".into(),
                output_total_bytes: 3,
                output_truncated: false,
                target_cleanup_confirmed: self.rng.gen_bool(0.6),
                notice_text: format!("{id} is over"),
                current_boot_id: ["boot", "other"][self.rng.gen_range(0..2)].into(),
                suppress_notice: self.rng.gen_bool(0.1),
                now_ms: self.at_ms,
            }),
        }
    }

    async fn new_agent(&mut self, id: &str, parent: &str) -> Result<()> {
        let rpc = format!("ask-{}", self.turns);
        self.reserve(id, &rpc, WorkflowRpcKind::AgentRun).await?;
        let mut of = workflow(id, parent, self.at_ms);
        of.workflow_id = id.into();
        let mut new = workflow_agent(&format!("agent-{:05}", self.turns), &of, &rpc, self.at_ms);
        new.single_shot = self.rng.gen_bool(0.3);
        let step = Step::AddAgent {
            new: Box::new(new),
            others: Load::default(),
        };
        self.both(id, step).await?;
        Ok(())
    }

    async fn reserve(&mut self, id: &str, rpc: &str, kind: WorkflowRpcKind) -> Result<()> {
        // Now and then the request was cancelled before it came.
        if self.rng.gen_bool(0.05) {
            self.both(id, Step::CancelRpc { rpc: rpc.into() }).await?;
        }
        let reserve = Step::Reserve {
            rpc: rpc.into(),
            kind,
            args_hash: "h".into(),
        };
        self.both(id, reserve).await?;
        Ok(())
    }

    /// Something about one of its agents.
    async fn agent_step(&mut self, id: &str) -> Result<()> {
        let agents = self.store.list_workflow_agents(id).await?;
        if agents.is_empty() {
            return Ok(());
        }
        let agent = agents[self.rng.gen_range(0..agents.len())].clone();
        let (name, turn) = (agent.agent_id.clone(), agent.active_turn_seq);
        let known = agent.active_rpc_id.clone();
        let rpc = known.unwrap_or_else(|| format!("rpc-{}", self.turns));
        let step = match self.rng.gen_range(0..14) {
            0 | 1 => {
                let rpc = format!("turn-{}", self.turns);
                self.reserve(id, &rpc, WorkflowRpcKind::AgentTurn).await?;
                Step::AddTurn {
                    new: Box::new(AdmitWorkflowAgentTurn {
                        workflow_id: id.into(),
                        agent_id: name,
                        rpc_id: rpc,
                        owner_user_id: String::new(),
                        provider_account_id: String::new(),
                        runtime_machine_id: "host-a".into(),
                        turn_token: format!("token-{}", self.turns),
                        schema_json: None,
                        now_ms: self.at_ms,
                    }),
                    others: Load::default(),
                }
            }
            2 => Step::AgentRuns {
                agent: name,
                turn,
                workspace: Some("/w".into()),
                branch: None,
            },
            3 | 4 if agent.active_dispatch_command_id.is_none() => {
                let step = Step::Dispatch {
                    agent: name,
                    turn,
                    command: format!("turn-{turn}"),
                    epoch: Some("epoch".into()),
                    floor: 7,
                };
                let sent = self.both(id, step.clone()).await?;
                if let (Said::Yes, Other::Host(host)) = (sent, &self.other) {
                    let op = format!("sent/{}", self.turns);
                    let again = say(host, &op, id, self.at_ms, &step).await?;
                    assert_eq!(again, Said::No, "a prompt is allowed once");
                }
                return Ok(());
            }
            3..=5 => Step::Echo {
                session: agent.session_id,
                seq: self.rng.gen_range(6..10),
            },
            6 => Step::Finish {
                finish: Box::new(RecordWorkflowAgentFinish {
                    agent_id: name,
                    turn_seq: turn,
                    turn_token: agent.active_turn_token.unwrap_or_default(),
                    worker_epoch: Some("epoch".into()),
                    finish_json: "{}".into(),
                    head_commit: None,
                    now_ms: self.at_ms,
                }),
            },
            7 | 8 => Step::TurnEnd {
                end: Box::new(SettleWorkflowAgentTurnEnd {
                    agent_id: name,
                    expected_turn_seq: turn,
                    turn_completed: self.rng.gen_bool(0.8),
                    fallback_text: None,
                    error_message: None,
                    now_ms: self.at_ms,
                }),
            },
            9 => Step::CancelRpc { rpc },
            10 => Step::CloseAgent {
                agent: name,
                rpc: format!("close-{}", self.turns),
                args_hash: "h".into(),
            },
            11 => Step::FailRpc {
                rpc,
                code: "code".into(),
                message: "text".into(),
            },
            _ => Step::AgentClean {
                agent: name,
                gone: Gone {
                    runtime: self.rng.gen_bool(0.8),
                    target: self.rng.gen_bool(0.8),
                    session: self.rng.gen_bool(0.8),
                },
                error: self.rng.gen_bool(0.1).then(|| "bad".into()),
            },
        };
        self.both(id, step).await?;
        Ok(())
    }

    async fn clear(&mut self) -> Result<()> {
        let parent = PARENTS[self.rng.gen_range(0..2)];
        *self.clears.entry(parent).or_default() += 1;
        let clear = |store: &Store| {
            let (store, at_ms) = (store.clone(), self.at_ms);
            async move {
                store
                    .clear_conversation(parent, at_ms, None, None, None)
                    .await
            }
        };
        clear(&self.store).await?;
        match &self.other {
            Other::Store(store) => {
                clear(store).await?;
            }
            Other::Host(host) => {
                settle(host).await?;
                let (actor, op) = (format!("session:{parent}"), format!("clear/{}", self.turns));
                let turn = Turn {
                    component: Some("fake-session"),
                    input: json!(Does::Clear),
                    ..request(host.ledger().epoch(), &actor, &op, 0)
                };
                host.turn_reply(&turn, None).await?;
                for (id, _) in self.all.iter().filter(|(_, of)| *of == parent) {
                    let op = format!("cleared/{id}/{}", self.turns);
                    say(host, &op, id, self.at_ms, &Step::Cleared).await?;
                }
            }
        }
        self.turns += 1;
        self.seen.insert("cleared".into());
        Ok(())
    }

    /// The workflows of the second Store go to the ledger, wherever they are.
    async fn moves(&mut self, home: &Path, through: Option<&Path>) -> Result<()> {
        // A caller that waits keeps everything where it is.
        for (id, _) in self.all.clone() {
            let boot = "boot".into();
            self.both(&id, Step::Release { boot }).await?;
        }
        for (id, parent) in &self.all {
            let notice = completion_id_for_workflow(id);
            if self.store.workflow_notice(parent, &notice).await?.is_some() {
                self.told.insert(id.clone());
            }
            let run = self.store.get_workflow_by_id(id).await?.unwrap();
            if !run.is_held() {
                self.over.insert(id.clone());
            }
        }
        let host = Arc::new(open_home(home).await?);
        let Other::Store(store) = std::mem::replace(&mut self.other, Other::Host(host)) else {
            anyhow::bail!("moved before")
        };
        let Other::Host(host) = &self.other else {
            unreachable!()
        };
        import(&store, host, home).await?;
        if let Some(dir) = through {
            drop(store);
            self.through = Some(located(dir, home, host).await?);
        }
        for (id, _) in &self.all {
            // Nobody knows whether the last Controller asked the Machine.
            let said = say(host, &format!("ask/{id}"), id, self.at_ms, &Step::Ask).await?;
            assert_eq!(said, Said::No, "never started again");
        }
        self.compare("moved").await
    }

    async fn compare(&self, case: &str) -> Result<()> {
        let Other::Host(host) = &self.other else {
            return Ok(());
        };
        settle(host).await?;
        assert!(host.parked_deliveries(10)?.is_empty(), "{case}");
        for (id, parent) in &self.all {
            let case = format!("{case} {id}");
            let run = row(host, id).unwrap().run;
            let main = self.store.get_workflow_by_id(id).await?.unwrap();
            assert_eq!(timeless(main), timeless(run.record.clone()), "{case}");
            let main = self.store.list_workflow_agents(id).await?;
            assert_eq!(agents(main), agents(run.agents.clone()), "{case}");
            for (rpc, receipt) in &run.receipts {
                let main = self.store.workflow_rpc_receipt(id, rpc).await?;
                assert_eq!(main.as_ref(), Some(receipt), "{case}");
            }
            let main = self.store.list_workflow_events(id, 99).await?;
            let own = host.ledger().read(|db| rows::events(db, id, 99))?;
            assert_eq!(own, main, "{case}");

            let session = session(host, &format!("session:{parent}"));
            let over = !run.record.is_held() && !self.over.contains(id);
            assert_eq!(session.ended.contains(id), over, "{case}");
            let notice = completion_id_for_workflow(id);
            let told = session.told.iter().filter(|(told, _)| *told == notice);
            let told: Vec<_> = told.map(|(_, text)| text.clone()).collect();
            // Otherwise a caller took it, or nobody was to hear of it.
            let tells = run.record.handoff_state == Handoff::AsyncEnqueued;
            let main = self.store.workflow_notice(parent, &notice).await?;
            let main = main.filter(|_| tells && !self.told.contains(id));
            let main: Vec<_> = main.into_iter().map(|main| main.notice_text).collect();
            assert_eq!(told, main, "{case}");
        }
        assert_eq!(host.scalar("SELECT count(*) FROM effects"), 0);
        Ok(())
    }
}

/// Any order of steps, with an import at any time and restarts. The parent hears of
/// each end as today, and at most once.
#[tokio::test]
async fn a_workflow_does_what_it_does_today() -> Result<()> {
    let mut seen = BTreeSet::new();
    for seed in 0..16 {
        let (main, second, home) = (tempdir()?, tempdir()?, tempdir()?);
        let mut pair = Pair {
            store: main_store(main.path()).await?,
            other: Other::Store(Box::new(main_store(second.path()).await?)),
            through: None,
            all: Vec::new(),
            rng: StdRng::seed_from_u64(seed),
            turns: 1,
            at_ms: 1_000,
            clears: BTreeMap::new(),
            told: BTreeSet::new(),
            over: BTreeSet::new(),
            seen: BTreeSet::new(),
        };
        // Every other one begins with the actors.
        let moves_at = seed % 2 * pair.rng.gen_range(20..160);
        let through = (seed % 4 < 2).then(|| second.path());
        for n in 0..300 {
            if n == moves_at {
                pair.moves(home.path(), through).await?;
            }
            pair.at_ms += pair.rng.gen_range(0..4);
            let held: Vec<_> = (0..pair.all.len()).rev().take(3).collect();
            let kind = pair.rng.gen_range(0..100);
            if kind < 8 || held.is_empty() {
                pair.begin().await?;
                continue;
            }
            let (id, parent) = pair.all[held[pair.rng.gen_range(0..held.len())]].clone();
            match kind {
                8 => pair.clear().await?,
                9 if n > moves_at => {
                    let closed = Arc::new(open_home(tempdir()?.path()).await?);
                    pair.through = None;
                    if let Other::Host(host) =
                        std::mem::replace(&mut pair.other, Other::Host(closed))
                    {
                        host.shutdown().await?;
                    }
                    let host = Arc::new(open_home(home.path()).await?);
                    if let Some(dir) = through {
                        pair.through = Some(located(dir, home.path(), &host).await?);
                    }
                    pair.other = Other::Host(host);
                }
                10..30 => pair.run_step(&id).await?,
                30..45 => pair.new_agent(&id, parent).await?,
                _ => pair.agent_step(&id).await?,
            }
            if n % 20 == 0 {
                pair.compare(&format!("seed {seed} step {n}")).await?;
            }
        }
        pair.compare(&format!("seed {seed}")).await?;
        seen.append(&mut pair.seen);
        if let Other::Host(host) = &pair.other {
            host.shutdown().await?;
        }
    }
    let expected = [
        "actor add_agent Agent",
        "actor add_turn Agent",
        "actor agent_clean Clean",
        "actor dispatch Yes",
        "actor echo Yes",
        "actor end Ended",
        "actor finish Yes",
        "actor release Yes",
        "actor take Yes",
        "actor turn_end TurnEnd",
        "cancelled",
        "cleared",
        "main dispatch Yes",
        "operation_conflict",
        "session_workflow_limit",
        "machine_active_child_limit",
    ];
    let never: Vec<_> = (expected.iter())
        .filter(|what| !seen.contains(**what))
        .collect();
    assert!(never.is_empty(), "{never:?}: {seen:?}");
    Ok(())
}

/// Children that are not agents of a workflow count too.
#[tokio::test]
async fn others_take_room_too() -> Result<()> {
    let dir = tempdir()?;
    let host = open_home(dir.path()).await?;
    let new = workflow("w", "s", 1);
    let begin = Step::Begin {
        new: Box::new(new.clone()),
        clear_generation: 0,
    };
    say(&host, "begin", "w", 1, &begin).await?;
    let incarnation = new.run_incarnation.clone();
    say(&host, "runs", "w", 1, &Step::Runs { incarnation }).await?;
    let agent = Said::Agent { agent: "x1".into() };
    for (n, (active, total, said)) in [
        (0, 32, refused("machine_total_child_limit", false)),
        (7, 7, agent),
        (7, 7, refused("machine_active_child_limit", true)),
        // The agent works, so there may be room later.
        (0, 31, refused("machine_total_child_limit", true)),
    ]
    .into_iter()
    .enumerate()
    {
        let rpc = format!("r{n}");
        let reserve = Step::Reserve {
            rpc: rpc.clone(),
            kind: WorkflowRpcKind::AgentRun,
            args_hash: "h".into(),
        };
        say(&host, &format!("reserve/{n}"), "w", 1, &reserve).await?;
        let add = Step::AddAgent {
            new: Box::new(workflow_agent(&format!("x{n}"), &new, &rpc, 1)),
            others: Load {
                active,
                total,
                progressing: false,
            },
        };
        let answer = say(&host, &format!("add/{n}"), "w", 1, &add).await?;
        assert_eq!(answer, said, "{n}");
    }
    // The agent still works for its request. Nobody works for the others.
    let lost = Step::FailLost { older_than_ms: 9 };
    let failed = say(&host, "lost", "w", 9, &lost).await?;
    assert_eq!(failed, Said::Failed { requests: 3 });
    host.shutdown().await?;
    Ok(())
}

fn subagent(n: usize) -> AdmitSubagentStart {
    AdmitSubagentStart {
        subagent_id: format!("sub{n}"),
        parent_session_id: PARENTS[n % 2].into(),
        child_session_id: format!("k{n}"),
        operation_id: format!("start{n}"),
        args_hash: "h".into(),
        owner_user_id: String::new(),
        provider_account_id: String::new(),
        runtime_machine_id: "host-a".into(),
        target_machine_id: "host-a".into(),
        type_name: "t".into(),
        role: String::new(),
        workspace_mode: SubagentWorkspaceMode::Share,
        model: None,
        enable_write_tools: false,
        enable_mcp_tools: false,
        clear_generation: 0,
        prompt_preview: "look".into(),
        now_ms: 5,
    }
}

/// Agents of workflows are in the ledger and subagents in the main Store. However
/// many ask at once, a Machine gets as many as today, and no more.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn children_in_both_places_share_the_room() -> Result<()> {
    for _ in 0..8 {
        let (main, home) = (tempdir()?, tempdir()?);
        let store = main_store(main.path()).await?;
        for n in 0..8 {
            let child = crate::store::fixtures::session(&format!("k{n}"));
            store.insert_session(&child).await?;
        }
        let run = workflow("w", "a", 1);
        store.admit_workflow(run.clone()).await?;
        store
            .mark_workflow_running("w", &run.run_incarnation, 2)
            .await?;
        // The old row of this one says for ever that it works.
        let kind = WorkflowRpcKind::AgentRun;
        store
            .check_or_reserve_workflow_rpc("w", "old", kind, "h", 2)
            .await?;
        let old = workflow_agent("old", &run, "old", 2);
        store.admit_workflow_agent_run(old).await?;
        let host = Arc::new(open_home(home.path()).await?);
        import(&store, &host, home.path()).await?;
        drop(store);
        let store = located(main.path(), home.path(), &host).await?;
        store
            .request_workflow_agent_close("w", "old", "close", "h", 3)
            .await?;
        let clean = store
            .update_workflow_agent_cleanup_flags("old", true, true, true, None, 3)
            .await?;
        assert!(clean.is_some());
        let mut tries = tokio::task::JoinSet::new();
        for n in 0..8 {
            let (store, subagent) = (store.clone(), subagent(n));
            tries.spawn(async move {
                let answer = store.admit_subagent_start(subagent).await?;
                anyhow::Ok(matches!(answer, AdmitSubagentStartOutcome::Admitted(_)))
            });
        }
        for n in 0..4 {
            let (store, rpc) = (store.clone(), format!("r{n}"));
            let new = workflow_agent(&format!("x{n}"), &run, &rpc, 5);
            tries.spawn(async move {
                store
                    .check_or_reserve_workflow_rpc("w", &rpc, kind, "h", 5)
                    .await?;
                let answer = store.admit_workflow_agent_run(new).await?;
                anyhow::Ok(matches!(answer, Added::Admitted(_)))
            });
        }
        let mut admitted = 0;
        while let Some(one) = tries.join_next().await {
            admitted += usize::from(one??);
        }
        assert_eq!(admitted, 8, "all the room is used, and no more");
        drop(store);
        host.shutdown().await?;
    }
    Ok(())
}

/// A workflow speaks only about its own end, nobody tells it anything, and only one
/// that is over is forgotten.
#[tokio::test]
async fn a_workflow_speaks_for_itself() -> Result<()> {
    let tell = |id: &str, subject: &str| Command::Tell {
        notice: completion_id_for_workflow(id),
        subject: subject.into(),
        text: "x".into(),
        source: NoticeSource::Workflow,
        clear_generation: 0,
        ends: None,
    };
    let may = workflow_actor::may_say;
    assert!(may("workflow:w", &tell("w", "w")));
    assert!(!may("workflow:w", &tell("v", "v")));
    assert!(!may("workflow:w", &tell("w", "v")));
    assert!(!may("call:w", &tell("w", "w")));
    assert!(!may("workflow:w", &Command::Forget));
    let ending = |kind, id: &str| Command::Tell {
        notice: completion_id_for_workflow("w"),
        subject: "w".into(),
        text: "x".into(),
        source: NoticeSource::Workflow,
        clear_generation: 0,
        ends: Some(Work {
            kind,
            id: id.into(),
        }),
    };
    assert!(may("workflow:w", &ending(WorkKind::Workflow, "w")));
    assert!(!may("workflow:w", &ending(WorkKind::Workflow, "other")));
    assert!(!may("workflow:w", &ending(WorkKind::Call, "w")));

    let dir = tempdir()?;
    let host = open_home(dir.path()).await?;
    assert_eq!(say(&host, "none", "w", 1, &Step::Ask).await?, Said::Unknown);
    let begin = Step::Begin {
        new: Box::new(workflow("w", "s", 1)),
        clear_generation: 0,
    };
    say(&host, "begin", "w", 1, &begin).await?;
    assert!(say(&host, "early", "w", 1, &Step::Forget).await.is_err());
    say(&host, "clear", "w", 2, &Step::Cleared).await?;
    // Its Machine may have it, but nobody starts it after a clear.
    assert_eq!(say(&host, "ask", "w", 2, &Step::Ask).await?, Said::No);
    let end = Step::End {
        end: Box::new(over("boot")),
    };
    let stopped = Vec::new();
    let ended = say(&host, "end", "w", 3, &end).await?;
    assert_eq!(ended, Said::Ended { stopped });
    say(&host, "forget", "w", 4, &Step::Forget).await?;
    assert!(row(&host, "w").is_none());
    settle(&host).await?;
    let session = sessions(&host);
    assert!(session.told.is_empty() && session.ended.contains("w"));
    host.shutdown().await?;
    Ok(())
}

/// The process whose caller waited for the end is gone. The parent hears of it once.
#[tokio::test]
async fn a_lost_caller_is_replaced_by_a_notice() -> Result<()> {
    let dir = tempdir()?;
    let host = open_home(dir.path()).await?;
    let mut new = workflow("w", "s", 1);
    new.sync_wait_reserved = true;
    new.sync_wait_owner = Some("old".into());
    new.sync_wait_lease_until_ms = Some(100);
    let begin = Step::Begin {
        new: Box::new(new),
        clear_generation: 0,
    };
    let end = Step::End {
        end: Box::new(over("old")),
    };
    let lost = |boot: &str| Step::ReleaseLost { boot: boot.into() };
    let stopped = Vec::new();
    for (n, (step, said)) in [
        (begin, None),
        (end, Some(Said::Ended { stopped })),
        (lost("old"), Some(Said::No)),
        (lost("new"), Some(Said::Yes)),
        (lost("new"), Some(Said::No)),
    ]
    .into_iter()
    .enumerate()
    {
        let answer = say(&host, &format!("op/{n}"), "w", 2, &step).await?;
        assert!(said.is_none_or(|said| said == answer), "{n}: {answer:?}");
        settle(&host).await?;
        assert_eq!(sessions(&host).told.len(), usize::from(n >= 3), "{n}");
    }
    assert!(sessions(&host).ended.contains("w"));
    host.shutdown().await?;
    Ok(())
}

/// It ended by itself, and `boot` says so.
fn over(boot: &str) -> SettleWorkflowTerminal {
    SettleWorkflowTerminal {
        workflow_id: "w".into(),
        terminal_state: WorkflowState::Completed,
        exit_code: None,
        error_line: None,
        error_message: None,
        output_tail: String::new(),
        output_total_bytes: 0,
        output_truncated: false,
        target_cleanup_confirmed: true,
        notice_text: "x".into(),
        current_boot_id: boot.into(),
        suppress_notice: false,
        now_ms: 3,
    }
}
