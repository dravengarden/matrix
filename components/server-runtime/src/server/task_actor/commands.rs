//! A background command. The host asks the Machine, as it does today: one
//! request every 30 s for all commands of a Machine, and the stop that a caller
//! waits for. It says here what the Machine answered. Only the start is an
//! effect of the actor, because it must not happen twice.
use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Decided, PREFIX, Reply};
use crate::actor_ledger::{Connection, EffectClass};
use crate::actor_runtime::{ActorInput, Decision, Delivered, NewEffect};
use crate::machine_protocol::background_command::TerminalReport;
use crate::matrix_session_rules::work::{Command as ToSession, NoticeSource, Work, WorkKind};
use crate::server::{
    background_commands::rules,
    notice_actor::{self, Because, Message},
};
use crate::store::{
    background_commands::{
        AdmitBackgroundCommand, BackgroundCommandRecord as Record, BackgroundCommandState as State,
        NOTICE_TEXT_MAX_BYTES, SettleBackgroundCommand, completion_id_for_bg_command,
        rules::{Counts, admitted, over_limit},
        sanitize_store_text,
    },
    tasks::{
        TaskTables,
        commands::{self as rows, Entry},
        steps::Step,
    },
};

/// The kind of the effect that starts a command. It names the command only. Its
/// handler takes the whole start from [`super::starts::Starts`].
pub const START: &str = "command.start";
/// For the caller to say that it heard of the refused start.
const HEAR_MS: i64 = 5_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// Record it. The session has granted a lease.
    Begin(Box<Begin>),
    /// The session keeps the lease. Repeating it starts nothing again.
    Start,
    /// The caller knows that the start was refused.
    Heard,
    /// The Machine says that it runs.
    Running {
        machine: String,
        started_at_ms: i64,
        deadline_ms: i64,
    },
    /// The Machine says how it ended.
    Ended {
        machine: String,
        report: Box<TerminalReport>,
        /// Nobody is waiting for this answer, so the session has to be told.
        tell: bool,
    },
    /// The Machine does not have it, and refuses it from now on.
    Missing { machine: String },
    /// The host knows how it ended, by the rules that this actor has too.
    Settle { end: Box<SettleBackgroundCommand> },
    /// Everything of the session or account was stopped, this one too.
    Stopped { reason: String },
    /// Somebody wants it to stop, or the conversation was cleared.
    Stop,
    /// Nothing of it is left on the Machine.
    Clean,
    /// The caller knows the end.
    Known { because: Because },
    /// The session was purged.
    Forget,
}

impl From<Step> for Command {
    fn from(step: Step) -> Self {
        match step {
            Step::Running {
                machine,
                started_at_ms,
                deadline_ms,
            } => Self::Running {
                machine,
                started_at_ms,
                deadline_ms,
            },
            Step::Start => Self::Start,
            Step::Heard => Self::Heard,
            Step::Stop => Self::Stop,
            Step::Settle(end) => Self::Settle { end },
            Step::Clean => Self::Clean,
            Step::Read => Self::Known {
                because: Because::Read,
            },
            Step::StoppedByCaller => Self::Known {
                because: Because::Stopped,
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Begin {
    pub session: String,
    pub owner: String,
    pub account: String,
    pub machine: String,
    pub operation: String,
    pub args_hash: String,
    /// As the session's lease says.
    pub clear_generation: i64,
    /// Of the conversation that asks, if the caller knows it.
    #[serde(default)]
    pub expected_clear_generation: Option<i64>,
    /// The account may not start one now. An earlier request still gets its answer.
    #[serde(default)]
    pub refused: Option<NotStarted>,
    /// Only to be read. The row keeps its first 512 bytes.
    pub preview: String,
    pub cwd: String,
    pub deadline_ms: i64,
}

/// What the caller may know about a command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    pub record: Record,
    /// The Machine has not answered the start yet.
    pub starting: bool,
    /// It was started by an earlier request of the same operation.
    pub replayed: bool,
    /// This command changed it.
    #[serde(default)]
    pub changed: bool,
}

pub enum Facts {
    Begin { same: Option<Entry>, counts: Counts },
    One(Option<Entry>),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "wake", rename_all = "snake_case")]
enum Wake {
    /// The caller had time to hear of the refusal.
    Unheard,
}

/// The outcome of the start.
#[derive(Debug, Deserialize)]
struct Outcome {
    kind: String,
    outcome: String,
    #[serde(default)]
    result: serde_json::Value,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Started {
    pub started_at_ms: i64,
    pub deadline_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotStarted {
    pub code: String,
    pub message: String,
}

pub(super) fn facts(
    db: &Connection,
    id: &str,
    now_ms: i64,
    input: &ActorInput<super::Command>,
) -> Result<Facts> {
    let ActorInput::Command(super::Command::Command(Command::Begin(new))) = input else {
        return Ok(Facts::One(rows::one(db, id)?));
    };
    Ok(Facts::Begin {
        same: rows::by_operation(db, &new.session, &new.operation)?,
        counts: rows::counts(db, &new.session, &new.owner, now_ms)?,
    })
}

pub(super) fn apply(
    id: &str,
    now_ms: i64,
    input: ActorInput<super::Command>,
    facts: Facts,
) -> Result<Decided> {
    let (input, entry) = match (input, facts) {
        (
            ActorInput::Command(super::Command::Command(Command::Begin(new))),
            Facts::Begin { same, counts },
        ) => return begin(id, now_ms, *new, same, counts),
        (_, Facts::One(None)) => return Ok(Decision::keep(Reply::Unknown)),
        (input, Facts::One(Some(entry))) => (input, entry),
        _ => bail!("wrong facts"),
    };
    let mut turn = Turn {
        now_ms,
        before: entry.clone(),
        entry,
        out: Decision::keep(Reply::Unknown),
    };
    match input {
        ActorInput::Command(super::Command::Command(Command::Forget)) => {
            ensure!(!turn.entry.record.is_held(), "the command is not over");
            let id = id.to_owned();
            let mut out = Decision::keep(Reply::Unknown);
            out.rows = Some(Box::new(move |home, _| {
                home.core::<TaskTables, _>(|tx| rows::forget(tx, &id))
            }));
            return Ok(out);
        }
        ActorInput::Command(super::Command::Command(command)) => turn.command(command)?,
        ActorInput::Command(super::Command::Browser(_)) => bail!("this is a command"),
        ActorInput::Delivered(delivered) => turn.delivered(delivered)?,
    }
    Ok(turn.end())
}

fn begin(
    id: &str,
    now_ms: i64,
    new: Begin,
    same: Option<Entry>,
    counts: Counts,
) -> Result<Decided> {
    let refused = |code: &str, message: String| {
        Ok(Decision::keep(Reply::Refused {
            code: code.into(),
            message,
        }))
    };
    if let Some(entry) = same {
        if entry.record.args_hash == new.args_hash {
            return Ok(Decision::keep(seen(&entry, true)));
        }
        return refused(
            "operation_conflict",
            "operation ID was already used with different arguments".into(),
        );
    }
    // In the order of the main Store.
    if (new.expected_clear_generation).is_some_and(|expected| expected != new.clear_generation) {
        return refused("session_cleared", "session transcript was cleared".into());
    }
    if let Some(NotStarted { code, message }) = new.refused {
        return refused(&code, message);
    }
    if let Some((code, message)) = over_limit(counts) {
        return refused(code, message);
    }
    let clear_generation = new.clear_generation;
    let new = AdmitBackgroundCommand {
        command_id: id.into(),
        session_id: new.session,
        owner_user_id: new.owner,
        provider_account_id: new.account,
        target_machine_id: new.machine,
        operation_id: new.operation,
        args_hash: new.args_hash,
        expected_clear_generation: None,
        command_preview: new.preview,
        cwd: new.cwd,
        deadline_ms: new.deadline_ms,
        now_ms,
    };
    let entry = Entry {
        record: admitted(new, clear_generation),
        asked: false,
        starting: false,
        unheard: None,
        told: false,
    };
    let mut out = Decision::keep(seen(&entry, false));
    out.rows = Some(Box::new(move |home, _| {
        home.core::<TaskTables, _>(|tx| rows::begin(tx, &entry))
    }));
    Ok(out)
}

fn seen(entry: &Entry, replayed: bool) -> Reply {
    Reply::Command(Box::new(Seen {
        record: entry.record.clone(),
        starting: entry.starting,
        replayed,
        changed: false,
    }))
}

struct Turn {
    now_ms: i64,
    before: Entry,
    entry: Entry,
    out: Decided,
}

impl Turn {
    fn end(self) -> Decided {
        let Self {
            before,
            entry,
            mut out,
            ..
        } = self;
        out.reply = Reply::Command(Box::new(Seen {
            record: entry.record.clone(),
            starting: entry.starting,
            replayed: false,
            changed: entry.record != before.record,
        }));
        if entry != before {
            out.rows = Some(Box::new(move |home, _| {
                home.core::<TaskTables, _>(|tx| rows::update(tx, &entry))
            }));
        }
        out
    }

    fn command(&mut self, command: Command) -> Result<()> {
        let now = self.now_ms;
        let (entry, record) = (&self.entry, &self.entry.record);
        match command {
            Command::Start => {
                // It may have been stopped since it was recorded.
                if entry.asked || record.state != State::Starting {
                    return Ok(());
                }
                self.out.effects.push(NewEffect {
                    effect_id: format!("command/{}/start", record.command_id),
                    class: EffectClass::Unverifiable,
                    payload: json!({"kind": START, "command": record.command_id}),
                });
                (self.entry.asked, self.entry.starting) = (true, true);
            }
            Command::Heard => self.entry.unheard = None,
            Command::Running {
                machine,
                started_at_ms,
                deadline_ms,
            } => {
                if self.is_from(&machine) {
                    let record = &mut self.entry.record;
                    record.run(started_at_ms, deadline_ms, now);
                }
            }
            Command::Ended {
                machine,
                report,
                tell,
            } => {
                ensure!(report.command_id == record.command_id, "another command");
                if self.is_from(&machine) {
                    self.settle(&rules::reported(record, *report, tell, now), false)?;
                }
            }
            Command::Missing { machine } => {
                // A start that is on its way will be refused, and says so.
                if self.is_from(&machine) && !entry.starting {
                    self.settle(&rules::missing(record, now), false)?;
                }
            }
            Command::Settle { end } => {
                ensure!(end.command_id == record.command_id, "another command");
                // A start that is on its way says itself what became of it.
                if !entry.starting {
                    self.settle(&end, false)?;
                }
            }
            Command::Stopped { reason } => {
                self.settle(&rules::stopped(record, reason, now), false)?;
            }
            Command::Stop => self.entry.record.stop(now),
            Command::Clean => {
                self.entry.record.clean(now);
                self.let_go()?;
            }
            Command::Known { because } => {
                self.entry.unheard = None;
                if self.entry.told {
                    let (notice, subject) = self.notice();
                    self.tell(notice_actor::Command::Untell {
                        notice,
                        subject,
                        because,
                    })?;
                }
            }
            Command::Begin(_) | Command::Forget => bail!("not about a known command"),
        }
        Ok(())
    }

    fn delivered(&mut self, delivered: Delivered) -> Result<()> {
        match delivered {
            Delivered::Effect { payload } => {
                let Outcome {
                    kind,
                    outcome,
                    result,
                } = Outcome::deserialize(payload)?;
                ensure!(kind == START, "unknown effect");
                self.entry.starting = false;
                match outcome.as_str() {
                    "applied" => {
                        let start = Started::deserialize(result).context("no start")?;
                        let record = &mut self.entry.record;
                        record.run(start.started_at_ms, start.deadline_ms, self.now_ms);
                    }
                    "not_applied" => {
                        let why = NotStarted::deserialize(result).unwrap_or(NotStarted {
                            code: "not_dispatched".into(),
                            message: "background command start not dispatched".into(),
                        });
                        let record = &self.entry.record;
                        let end =
                            rules::refused(record, &why.code, &why.message, true, self.now_ms);
                        self.settle(&end, true)?;
                    }
                    // Nobody knows. The next question to the Machine tells.
                    _ => {}
                }
                Ok(())
            }
            Delivered::Wake { payload, .. } => {
                let Wake::Unheard = Wake::deserialize(payload)?;
                match self.entry.unheard.take() {
                    Some(text) => self.tell_end(text, None),
                    None => Ok(()),
                }
            }
            // The session is gone, and so is whoever wanted to know.
            Delivered::Undelivered { .. } => Ok(()),
            Delivered::Message { from, .. } => bail!("{from} has nothing to say"),
        }
    }

    fn is_from(&self, machine: &str) -> bool {
        let own = self.entry.record.target_machine_id == machine;
        if !own {
            tracing::warn!(
                command_id = %self.entry.record.command_id,
                source_machine = machine,
                "ignoring what another Machine says about a background command"
            );
        }
        own
    }

    fn work(&self) -> Work {
        Work {
            kind: WorkKind::Command,
            id: self.entry.record.command_id.clone(),
        }
    }

    /// The first end counts. `may_hear`: the caller may still be waiting, and
    /// then needs no notice.
    fn settle(&mut self, end: &SettleBackgroundCommand, may_hear: bool) -> Result<()> {
        if !self.entry.record.settle(end) {
            return self.let_go();
        }
        self.entry.starting = false;
        let over = !self.entry.record.is_held();
        let notice = end.notice_text.as_ref().filter(|_| end.enqueue_notice);
        match notice {
            Some(text) if !may_hear => {
                let ends = over.then(|| self.work());
                self.tell_end(text.clone(), ends)?;
                if over {
                    return Ok(());
                }
            }
            Some(text) => {
                self.entry.unheard = Some(text.clone());
                let at_ms = self.now_ms.saturating_add(HEAR_MS);
                self.out
                    .wakes
                    .push((at_ms, serde_json::to_value(Wake::Unheard)?));
            }
            None => {}
        }
        if over {
            self.let_go()
        } else {
            let work = self.work();
            self.say(ToSession::Cleanup { work })
        }
    }

    /// End the lease if this turn was the last to need it.
    fn let_go(&mut self) -> Result<()> {
        if self.before.record.is_held() && !self.entry.record.is_held() {
            let work = self.work();
            self.say(ToSession::End { work })?;
        }
        Ok(())
    }

    fn say(&mut self, command: ToSession) -> Result<()> {
        let session = &self.entry.record.session_id;
        let message = Message {
            operation: command.operation_id(session),
            command,
        };
        let to = format!("session:{session}");
        self.out.messages.push((to, serde_json::to_value(message)?));
        Ok(())
    }

    fn notice(&self) -> (String, String) {
        let id = &self.entry.record.command_id;
        (completion_id_for_bg_command(id), id.clone())
    }

    fn tell_end(&mut self, text: String, ends: Option<Work>) -> Result<()> {
        let (notice, subject) = self.notice();
        self.entry.told = true;
        self.tell(notice_actor::Command::Tell {
            notice,
            subject,
            text: sanitize_store_text(&text, NOTICE_TEXT_MAX_BYTES),
            source: NoticeSource::BackgroundCommand,
            clear_generation: u64::try_from(self.entry.record.clear_generation)?,
            ends,
        })
    }

    fn tell(&mut self, command: notice_actor::Command) -> Result<()> {
        let to = format!("notices:{}", self.entry.record.session_id);
        self.out.messages.push((to, serde_json::to_value(command)?));
        Ok(())
    }
}

/// What `task:<id>` may say to the notices of a session: only about its own end.
pub fn may_say(from: &str, command: &notice_actor::Command) -> bool {
    let Some(id) = from.strip_prefix(PREFIX) else {
        return false;
    };
    match command {
        notice_actor::Command::Tell {
            notice,
            subject,
            ends,
            ..
        } => {
            subject == id
                && *notice == completion_id_for_bg_command(id)
                && notice_actor::ends_only(ends.as_ref(), WorkKind::Command, id)
        }
        notice_actor::Command::Untell {
            notice, subject, ..
        } => subject == id && *notice == completion_id_for_bg_command(id),
        _ => false,
    }
}
