//! New calls, commands, workflows and watches, once the actors have them. Each takes a
//! lease of its sessions first, is then recorded, and may start only after the sessions
//! have kept the lease. So the Trash and new work are ordered by the session, and work
//! that a session does not know never starts.
use std::sync::Arc;

use anyhow::{Context as _, Result, bail};

use super::{
    super::{
        actor_commands::{ActorCommands, Source},
        background_commands::rules,
        managed_calls::moved_session::{Admitted, Desk, Recorded, admit, keep},
        task_actor::commands::{Begin, NotStarted, Seen},
    },
    Actors, call_actor, notice_actor, task_actor, workflow_actor,
};
use crate::{
    managed_calls::{Conversation, lifecycle::Record as Call},
    matrix_session_rules::work::{
        Answer, Command as ToSession, LeaseState, Look, Refusal, Role, Seen as Known, Work,
        WorkKind,
    },
    store::{
        agent_api_operations::peer_watches::{PeerWatch, PeerWatchAdmission},
        background_commands::{
            AdmitBackgroundCommand, AdmitBackgroundCommandOutcome as Outcome,
            BackgroundCommandRecord,
        },
        notices::{
            new_work::{NewCall, NewWork},
            start::{NoticeCommands as _, Said},
            watches,
        },
        tasks::{TaskCommands as _, steps::Step as TaskStep},
        workflows::{AdmitWorkflow, SettleWorkflowTerminal, WorkflowState, steps::Step},
    },
};

/// Far longer than it takes to record something. A lease that nobody kept ends then.
pub(in crate::server) const LEASE_MS: i64 = 60_000;

/// The sessions that belong to actors.
#[derive(Clone)]
pub struct Sessions(pub Arc<Source>);

impl Sessions {
    fn actors(&self) -> Result<&Arc<dyn ActorCommands>> {
        self.0.actors().context("no session belongs to an actor")
    }
}

impl Desk for Sessions {
    async fn give(&self, session: &str, command: ToSession) -> Result<Option<Answer>> {
        self.actors()?.work(session, command).await
    }

    async fn look(&self, session: &str, items: Look) -> Result<Known> {
        self.actors()?.look(session, items).await
    }
}

pub(super) struct Admissions<D> {
    pub actors: Arc<Actors>,
    pub desk: D,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

const fn work(kind: WorkKind, id: String) -> Work {
    Work { kind, id }
}

/// Why a command is not started, as today's codes say it.
pub(in crate::server) fn unavailable(reason: Refusal) -> Outcome {
    let message = match reason {
        Refusal::Full | Refusal::Reserved => "session is busy with another operation; try again",
        Refusal::Trashed | Refusal::Deleted | Refusal::Closing | Refusal::NoLease => {
            "session does not exist or is deleted"
        }
    };
    Outcome::Refused {
        code: "session_unavailable",
        message: message.into(),
    }
}

/// The codes of a refusal. The caller knows them by name.
fn known(code: &str) -> &'static str {
    [
        "operation_conflict",
        "session_cleared",
        "account_unavailable",
        "account_suspended",
        "session_capacity",
        "owner_capacity",
        "rate_limited",
    ]
    .into_iter()
    .find(|known| *known == code)
    .unwrap_or("refused")
}

impl<D: Desk + Sync> Admissions<D> {
    async fn begin_command(
        &self,
        new: AdmitBackgroundCommand,
        refused: Option<(&'static str, String)>,
    ) -> Result<Outcome> {
        let (id, session) = (new.command_id.clone(), new.session_id.clone());
        let (actors, command) = (&self.actors, id.clone());
        let record = async |clear_generation: u64| {
            let begin = Begin {
                session: new.session_id,
                owner: new.owner_user_id,
                account: new.provider_account_id,
                machine: new.target_machine_id,
                operation: new.operation_id,
                args_hash: new.args_hash,
                clear_generation: i64::try_from(clear_generation)?,
                expected_clear_generation: new.expected_clear_generation,
                refused: refused.map(|(code, message)| NotStarted {
                    code: code.into(),
                    message,
                }),
                preview: new.command_preview,
                cwd: new.cwd,
                deadline_ms: new.deadline_ms,
            };
            let begin = task_actor::commands::Command::Begin(Box::new(begin));
            let begin = task_actor::Command::Command(begin);
            let reply = actors.give::<task_actor::TaskActor>(&command, begin);
            Ok(match reply.await? {
                task_actor::Reply::Command(seen) => match *seen {
                    Seen {
                        record,
                        replayed: false,
                        ..
                    } => Recorded::Yes(Outcome::Admitted(record)),
                    Seen { record, .. } => Recorded::No(Outcome::Replayed(record)),
                },
                task_actor::Reply::Refused { code, message } => Recorded::No(Outcome::Refused {
                    code: known(&code),
                    message,
                }),
                other => bail!("a new command got {other:?}"),
            })
        };
        let holders = [(session.as_str(), Role::Owner)];
        let deadline = now_ms().saturating_add(LEASE_MS);
        let work = work(WorkKind::Command, id);
        let admitted = admit(&self.desk, &work, &holders, deadline, async |grants| {
            record(grants[0].clear_generation).await
        });
        Ok(match admitted.await? {
            Admitted::Ready(outcome) | Admitted::NotRecorded(outcome) => outcome,
            Admitted::Refused { reason, .. } => unavailable(reason),
            Admitted::TooLate(Outcome::Admitted(record)) => {
                self.never_started(&record).await?;
                unavailable(Refusal::Closing)
            }
            Admitted::TooLate(_) => bail!("a command that was not recorded is too late"),
        })
    }

    /// The caller hears of it now, so nobody else has to.
    async fn never_started(&self, record: &BackgroundCommandRecord) -> Result<()> {
        let message = "the session gave the command up before it started";
        let end = rules::refused(record, "session_unavailable", message, false, now_ms());
        let end = TaskStep::Settle(Box::new(end));
        self.actors.step_command(&record.command_id, end).await
    }

    async fn begin_workflow(&self, new: AdmitWorkflow) -> Result<Option<workflow_actor::Reply>> {
        let (id, at_ms) = (new.workflow_id.clone(), new.now_ms);
        let parent = new.parent_session_id.clone();
        let boot = new.sync_wait_owner.clone();
        let say = async |step| {
            let command = workflow_actor::Command { at_ms, step };
            let reply = self
                .actors
                .give::<workflow_actor::WorkflowActor>(&id, command);
            reply.await
        };
        let holders = [(parent.as_str(), Role::Owner)];
        let deadline = now_ms().saturating_add(LEASE_MS);
        let work = work(WorkKind::Workflow, id.clone());
        let admitted = admit(&self.desk, &work, &holders, deadline, async |grants| {
            let begin = Step::Begin {
                new: Box::new(new),
                clear_generation: grants[0].clear_generation,
            };
            let reply = say(begin).await?;
            let first = matches!(&reply, workflow_actor::Reply::Workflow { first: true, .. });
            Ok(if first {
                Recorded::Yes(reply)
            } else {
                Recorded::No(reply)
            })
        });
        Ok(match admitted.await? {
            Admitted::Ready(reply) => match say(Step::Ask).await? {
                workflow_actor::Reply::Yes => Some(reply),
                // Somebody has ended it since it was recorded.
                _ => None,
            },
            Admitted::NotRecorded(reply) => Some(reply),
            Admitted::Refused { .. } => None,
            Admitted::TooLate(_) => {
                let end = SettleWorkflowTerminal {
                    workflow_id: id.clone(),
                    terminal_state: WorkflowState::Failed,
                    exit_code: None,
                    error_line: None,
                    error_message: Some(
                        "the session gave the workflow up before it started".into(),
                    ),
                    output_tail: String::new(),
                    output_total_bytes: 0,
                    output_truncated: false,
                    target_cleanup_confirmed: true,
                    notice_text: String::new(),
                    current_boot_id: boot.unwrap_or_default(),
                    suppress_notice: true,
                    now_ms: at_ms,
                };
                say(Step::End { end: Box::new(end) }).await?;
                None
            }
        })
    }

    async fn begin_call(&self, new: NewCall<'_>) -> Result<String> {
        let call = &new.record.call_id;
        let mut holders = vec![(new.record.placement.parent_session_id.as_str(), Role::Owner)];
        // A fresh child does not exist yet.
        if let Conversation::Continue { child_session_id } = &new.request.conversation {
            holders.push((child_session_id, Role::Participant));
        }
        let mut recorded = None;
        let deadline = now_ms().saturating_add(LEASE_MS);
        let work = work(WorkKind::Call, call.clone());
        let admitted = admit(&self.desk, &work, &holders, deadline, async |grants| {
            let command = call_actor::Command::Admit(Box::new(call_actor::Admit {
                record: new.record.clone(),
                request: new.request.clone(),
                owner_turn: new.owner_turn,
                owner: new.owner,
                clear_generation: grants[0].clear_generation,
                approval: new.approval.map(str::to_owned),
            }));
            Ok(match self.actors.call(call, command).await? {
                call_actor::Reply::Call { call: first, .. } if first == *call => {
                    recorded = Some(first.clone());
                    Recorded::Yes(first)
                }
                call_actor::Reply::Call { call: first, .. } => Recorded::No(first),
                call_actor::Reply::Refused { code } if code == "request_conflict" => {
                    bail!("managed call request conflict")
                }
                other => bail!("a new call got {other:?}"),
            })
        });
        match admitted.await {
            // The runner asks once more before it starts the call, and ends it if a
            // session has given it up.
            Ok(
                Admitted::Ready(first) | Admitted::NotRecorded(first) | Admitted::TooLate(first),
            ) => Ok(first),
            Ok(Admitted::Refused { holder: 0, .. }) => bail!("parent session is in Trash"),
            Ok(Admitted::Refused { .. }) => bail!("managed child unavailable or incompatible"),
            Err(error) => recorded.ok_or(error),
        }
    }

    async fn call_may_start(&self, call: &Call) -> Result<bool> {
        let work = work(WorkKind::Call, call.call_id.clone());
        let child = call.child_session_id.as_str();
        let mut sessions = vec![call.placement.parent_session_id.as_str()];
        let items = Look {
            leases: vec![work.clone()],
            ..Look::default()
        };
        // Only the child of an earlier call was asked for a lease.
        let has = self.desk.look(child, items).await?.leases;
        if has.iter().any(|state| *state != LeaseState::Unknown) {
            sessions.push(child);
        }
        keep(&self.desk, &work, &sessions).await
    }

    async fn begin_watch(&self, new: &PeerWatch) -> Result<PeerWatchAdmission> {
        let (sender, target) = (new.sender.as_str(), new.target.as_str());
        let holders = [(sender, Role::Owner), (target, Role::Participant)];
        let id = uuid::Uuid::new_v4().simple().to_string();
        let deadline = now_ms().saturating_add(LEASE_MS);
        let work = work(WorkKind::Watch, id.clone());
        let admitted = admit(&self.desk, &work, &holders, deadline, async |grants| {
            let begin = watches::Command::Begin {
                target: target.into(),
                prompt: new.prompt.clone(),
                work: id,
                owner: new.owner.clone(),
                kind: new.kind.clone(),
                sender_born_ms: Some(grants[0].born_at_ms),
                target_born_ms: Some(grants[1].born_at_ms),
                clear_generation: grants[0].clear_generation,
            };
            let begin = notice_actor::Command::Watch(begin);
            let reply = self.actors.give::<notice_actor::NoticeActor>(sender, begin);
            Ok(match reply.await? {
                notice_actor::Reply::Done => Recorded::Yes(()),
                notice_actor::Reply::Full => bail!("too many watches"),
                other => bail!("a new watch got {other:?}"),
            })
        });
        Ok(match admitted.await? {
            Admitted::Ready(()) | Admitted::NotRecorded(()) => PeerWatchAdmission::Admitted,
            Admitted::Refused { holder: 0, .. } => PeerWatchAdmission::SenderUnavailable,
            Admitted::Refused { .. } => PeerWatchAdmission::TargetUnavailable,
            Admitted::TooLate(()) => {
                let prompt = new.prompt.clone();
                let target = target.into();
                let gone = watches::Command::Drop { target, prompt };
                self.actors.watch(sender, gone).await?;
                PeerWatchAdmission::TargetUnavailable
            }
        })
    }
}

impl Actors {
    async fn step_command(&self, command: &str, step: TaskStep) -> Result<()> {
        self.step(command, step).await.map(drop)
    }
}

impl<D: Desk + Send + Sync> NewWork for Admissions<D> {
    fn command(
        &self,
        new: AdmitBackgroundCommand,
        refused: Option<(&'static str, String)>,
    ) -> Said<'_, Outcome> {
        Box::pin(self.begin_command(new, refused))
    }

    fn workflow(&self, new: AdmitWorkflow) -> Said<'_, Option<workflow_actor::Reply>> {
        Box::pin(self.begin_workflow(new))
    }

    fn call<'a>(&'a self, new: NewCall<'a>) -> Said<'a, String> {
        Box::pin(self.begin_call(new))
    }

    fn call_may_start<'a>(&'a self, call: &'a Call) -> Said<'a, bool> {
        Box::pin(self.call_may_start(call))
    }

    fn watch<'a>(&'a self, new: &'a PeerWatch) -> Said<'a, PeerWatchAdmission> {
        Box::pin(self.begin_watch(new))
    }
}
