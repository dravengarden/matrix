//! The actor `call:<id>` (Stage 9 of `chg-n24pzc-hub-sunset`). It keeps one
//! managed call. It owns the call only after WORK moves.
//!
//! The host runs the call, as it does today, and says here what happened. The
//! only wake retains a finished result while its outbox is unavailable. It
//! cannot run a call. Its end goes to `notices:<parent>`, which hands it to the parent once.
use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::actor_ledger::Connection;
use crate::actor_runtime::{ActorCall, ActorInput, Decision, Delivered, RustActor};
use crate::managed_calls::{
    Request,
    lifecycle::Record,
    notice::{call_notice, wants_notice},
};
use crate::matrix_session_rules::work::{Command as ToSession, NoticeSource, Work, WorkKind};
use crate::server::notice_actor::{self, Because, Message};
use crate::store::{
    NoticeDeliveryState, completion_id_for_call,
    managed_calls::{
        ledger::{self as rows, CallTables, Entry, Source, reads},
        rules,
    },
    notices::ledger as notice_rows,
};

pub mod approvals;

pub const PREFIX: &str = "call:";

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// Record it. Parent and child have granted a lease. Nothing starts.
    Admit(Box<Admit>),
    /// Take these steps, all or none, if the call is still as the caller saw it.
    Advance {
        revision: u64,
        digest: String,
        steps: Vec<Record>,
    },
    /// Decide once which call gives this review its result.
    Reserve { identity: String },
    /// The parent has read the result.
    Read,
    /// A person takes the call off the list, or puts it back.
    Dismiss { dismissed: bool },
    /// The parent's conversation was cleared, and has this generation now.
    Cleared {
        before_ms: i64,
        clear_generation: u64,
    },
    /// The parent was purged.
    Forget,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Admit {
    pub record: Record,
    pub request: Request,
    /// The turn of the owner whose budget it counts against.
    pub owner_turn: Option<i64>,
    /// Who gets a push about its end. `None` for a system session.
    pub owner: Option<String>,
    /// As the parent's lease says.
    pub clear_generation: u64,
    /// The approval that allows it, if a person was asked.
    pub approval: Option<String>,
}

/// Only IDs: the caller reads the call itself from its row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    Call {
        /// The first call of the same request, if there was one.
        call: String,
        revision: u64,
    },
    /// Nothing was changed: the call is not as the caller saw it.
    Stale,
    Source {
        call: String,
    },
    Refused {
        code: String,
    },
    /// There is no such call.
    Unknown,
}

#[derive(Clone, Default)]
pub struct CallActor(pub crate::store::task_notifications::outbox::CallOutbox);

#[derive(Serialize, Deserialize)]
struct HeldEnd {
    revision: u64,
    digest: String,
    steps: Vec<Record>,
    now_ms: i64,
}

pub enum Facts {
    Admit {
        same: Option<Box<Entry>>,
        /// The ID or the child belongs to another call.
        busy: bool,
    },
    Reserve(Option<(Box<Entry>, Source)>),
    One {
        ready: bool,
        entry: Option<Box<Entry>>,
        /// Its notice was told, and is not consumed.
        untold: bool,
    },
}

type Decided = Decision<bool, Reply>;

impl RustActor for CallActor {
    const COMPONENT: &'static str = "calls";
    const PREFIX: &'static str = PREFIX;
    /// A pending wake owns the next revision. Its full input stays in the ledger.
    type State = bool;
    type Command = Command;
    type Facts = Facts;
    type Reply = Reply;

    fn facts(
        &self,
        db: &Connection,
        call: ActorCall<'_>,
        input: &ActorInput<Command>,
    ) -> Result<Facts> {
        let id = id(call)?;
        if let ActorInput::Command(Command::Admit(new)) = input {
            let record = &new.record;
            let parent = &record.placement.parent_session_id;
            let same = reads::by_request(db, parent, &record.request_id)?;
            let busy = reads::one(db, id)?.is_some()
                || reads::running_in(db, &record.child_session_id)?.is_some();
            return Ok(Facts::Admit {
                same: same.map(Box::new),
                busy,
            });
        }
        let entry = reads::one(db, id)?.map(Box::new);
        if let ActorInput::Command(Command::Reserve { identity }) = input {
            let source = entry.map(|entry| {
                let source = rows::source(db, &entry.record, identity)?;
                Ok::<_, anyhow::Error>((entry, source))
            });
            return Ok(Facts::Reserve(source.transpose()?));
        }
        let mut untold = false;
        if let (Some(entry), ActorInput::Command(Command::Cleared { .. })) = (&entry, input)
            && entry.told
            && !entry.read
        {
            let parent = &entry.record.placement.parent_session_id;
            let notice = notice_rows::one(db, parent, &completion_id_for_call(id))?;
            // Without a row it is still on its way there.
            untold =
                notice.is_none_or(|notice| notice.notice.state != NoticeDeliveryState::Consumed);
        }
        let ready = matches!(
            input,
            ActorInput::Command(Command::Advance { .. })
                | ActorInput::Delivered(Delivered::Wake { .. })
        ) && self.0.ready(db);
        Ok(Facts::One {
            entry,
            untold,
            ready,
        })
    }

    fn apply(
        &self,
        call: ActorCall<'_>,
        held: Option<bool>,
        input: ActorInput<Command>,
        facts: Facts,
    ) -> Result<Decided> {
        let id = id(call)?;
        let mut now_ms = call.now_ms;
        let waking = matches!(&input, ActorInput::Delivered(Delivered::Wake { .. }));
        let command = match input {
            ActorInput::Command(Command::Advance { .. }) if held == Some(true) => {
                return Ok(refused("awaiting_outbox"));
            }
            ActorInput::Command(command) => command,
            ActorInput::Delivered(Delivered::Wake { payload, .. }) => {
                ensure!(held == Some(true), "no call result is held");
                let end: HeldEnd = serde_json::from_value(payload)?;
                now_ms = end.now_ms;
                Command::Advance {
                    revision: end.revision,
                    digest: end.digest,
                    steps: end.steps,
                }
            }
            // The session is gone, and so is whoever wanted to know.
            ActorInput::Delivered(Delivered::Undelivered { .. }) => {
                return Ok(Decision::keep(Reply::Unknown));
            }
            ActorInput::Delivered(_) => bail!("nobody but the host tells a call anything"),
        };
        let (command, entry, untold, ready) = match (command, facts) {
            (Command::Admit(new), Facts::Admit { same, busy }) => {
                return admit(id, *new, same.as_deref(), busy);
            }
            (Command::Reserve { identity }, Facts::Reserve(found)) => {
                return Ok(reserve(identity, found));
            }
            (_, Facts::One { entry: None, .. }) => return Ok(Decision::keep(Reply::Unknown)),
            (
                command,
                Facts::One {
                    entry,
                    untold,
                    ready,
                },
            ) => (command, *entry.context("no call")?, untold, ready),
            _ => bail!("wrong facts"),
        };
        let mut turn = Turn {
            now_ms,
            before: entry.clone(),
            entry,
            out: Decision::keep(Reply::Unknown),
            occurred: None,
        };
        match command {
            Command::Advance {
                revision,
                digest,
                steps,
            } => {
                if revision != turn.entry.record.revision
                    || digest != rows::digest(&turn.entry.record)?
                {
                    return Ok(Decision::keep(Reply::Stale));
                }
                turn.advance(&steps)?;
                if turn.occurred.is_some() && !ready {
                    if waking {
                        return Err(crate::store::task_notifications::outbox::AwaitingChoice.into());
                    }
                    // Keep only the input. The revision, notices and lease ends
                    // all wait for the same commit as the notification.
                    let mut wait = refused("awaiting_outbox");
                    wait.state = Some(true);
                    let end = HeldEnd {
                        revision,
                        digest,
                        steps,
                        now_ms,
                    };
                    wait.wakes.push((now_ms, serde_json::to_value(end)?));
                    return Ok(wait);
                }
                if waking {
                    turn.out.state = Some(false);
                }
            }
            Command::Read => turn.read()?,
            Command::Dismiss { dismissed } => {
                if !turn.entry.record.state.terminal() {
                    return Ok(refused("not_over"));
                }
                turn.entry.dismissed = dismissed;
            }
            Command::Cleared {
                before_ms,
                clear_generation,
            } => {
                let entry = &mut turn.entry;
                entry.dismissed |= rules::hidden_by_clear(&entry.record, before_ms, untold);
                // The parent hears of a call that outlives the clear, as today.
                if !entry.record.state.terminal() {
                    entry.clear_generation = entry.clear_generation.max(clear_generation);
                }
            }
            Command::Forget => {
                ensure!(turn.entry.record.state.terminal(), "the call is not over");
                let id = id.to_owned();
                let mut out = Decision::keep(Reply::Unknown);
                out.rows = Some(Box::new(move |home, _| {
                    home.core::<CallTables, _>(|tx| rows::forget(tx, &id))
                }));
                return Ok(out);
            }
            Command::Admit(_) | Command::Reserve { .. } => bail!("wrong facts"),
        }
        Ok(turn.end(self.0.clone()))
    }
}

fn id(call: ActorCall<'_>) -> Result<&str> {
    let id = call.actor.strip_prefix(PREFIX);
    id.filter(|id| !id.is_empty()).context("not a call")
}

fn refused(code: &str) -> Decided {
    Decision::keep(Reply::Refused { code: code.into() })
}

fn known(entry: &Entry) -> Reply {
    Reply::Call {
        call: entry.record.call_id.clone(),
        revision: entry.record.revision,
    }
}

fn admit(id: &str, new: Admit, same: Option<&Entry>, busy: bool) -> Result<Decided> {
    rows::check_admission(&new.record, &new.request)?;
    ensure!(new.record.call_id == id, "another call");
    if let Some(first) = same {
        return Ok(if rules::same_request(&first.record, &new.record) {
            Decision::keep(known(first))
        } else {
            refused("request_conflict")
        });
    }
    if busy {
        return Ok(refused("child_busy"));
    }
    let entry = Entry {
        record: new.record,
        request: new.request,
        owner_turn: new.owner_turn,
        dismissed: false,
        owner: new.owner,
        clear_generation: new.clear_generation,
        told: false,
        read: false,
    };
    let mut out = Decision::keep(known(&entry));
    out.rows = Some(Box::new(move |home, _| {
        home.core::<CallTables, _>(|tx| {
            if let Some(approval) = &new.approval {
                rows::check_launch(tx, &entry.record, approval)?;
            }
            rows::admit(tx, &entry)
        })
    }));
    Ok(out)
}

fn reserve(identity: String, found: Option<(Box<Entry>, Source)>) -> Decided {
    let Some((entry, source)) = found else {
        return Decision::keep(Reply::Unknown);
    };
    let mut out = Decision::keep(Reply::Source {
        call: source.call.clone(),
    });
    out.rows = Some(Box::new(move |home, _| {
        home.core::<CallTables, _>(|tx| rows::reserve(tx, &entry.record, &identity, &source))
    }));
    out
}

struct Turn {
    now_ms: i64,
    before: Entry,
    entry: Entry,
    out: Decided,
    occurred: Option<(String, crate::task_notifications::Occurrence)>,
}

impl Turn {
    fn end(self, outbox: crate::store::task_notifications::outbox::CallOutbox) -> Decided {
        let Self {
            now_ms,
            before,
            entry,
            mut out,
            occurred,
        } = self;
        out.reply = known(&entry);
        if entry != before {
            let from = before.record.revision;
            out.rows = Some(Box::new(move |home, _| {
                home.core::<CallTables, _>(|tx| {
                    rows::change(tx, from, &entry)?;
                    match &occurred {
                        Some((owner, end)) => outbox.accept(tx, owner, end, now_ms),
                        None => Ok(()),
                    }
                })
            }));
        }
        out
    }

    fn advance(&mut self, steps: &[Record]) -> Result<()> {
        ensure!(!steps.is_empty(), "empty managed call transition");
        for next in steps {
            let current = &self.entry.record;
            ensure!(
                current.accepts(next) || current.accepts_cancel_request(next),
                "invalid managed call transition"
            );
            self.entry.record.clone_from(next);
        }
        // A call that is over accepts nothing, so this is its only end.
        if self.entry.record.state.terminal() {
            self.over()?;
        }
        Ok(())
    }

    /// The notice, the push and the end of both leases, all with the end.
    fn over(&mut self) -> Result<()> {
        let record = &self.entry.record;
        let parent = record.placement.parent_session_id.clone();
        let child = record.child_session_id.clone();
        let work = Work {
            kind: WorkKind::Call,
            id: record.call_id.clone(),
        };
        let occurrence = rules::occurrence(record);
        self.occurred = self.entry.owner.clone().zip(occurrence);
        if wants_notice(record) {
            let tell = notice_actor::Command::Tell {
                notice: completion_id_for_call(&record.call_id),
                subject: record.call_id.clone(),
                text: call_notice(record),
                source: NoticeSource::ManagedCall,
                clear_generation: self.entry.clear_generation,
                ends: Some(work.clone()),
            };
            (self.entry.told, self.entry.dismissed) = (true, false);
            self.tell(&parent, &tell)?;
        } else {
            self.end_lease(&parent, work.clone())?;
        }
        self.end_lease(&child, work)
    }

    fn read(&mut self) -> Result<()> {
        let record = &self.entry.record;
        if self.entry.read || !record.state.terminal() || !wants_notice(record) {
            return Ok(());
        }
        let parent = record.placement.parent_session_id.clone();
        let untell = notice_actor::Command::Untell {
            notice: completion_id_for_call(&record.call_id),
            subject: record.call_id.clone(),
            because: Because::Read,
        };
        self.entry.read = true;
        self.tell(&parent, &untell)
    }

    fn end_lease(&mut self, session: &str, work: Work) -> Result<()> {
        let command = ToSession::End { work };
        let message = Message {
            operation: command.operation_id(session),
            command,
        };
        let to = format!("session:{session}");
        self.out.messages.push((to, serde_json::to_value(message)?));
        Ok(())
    }

    fn tell(&mut self, parent: &str, command: &notice_actor::Command) -> Result<()> {
        let to = format!("{}{parent}", notice_actor::PREFIX);
        self.out.messages.push((to, serde_json::to_value(command)?));
        Ok(())
    }
}

/// What `call:<id>` may say to the notices of a session: only about its own end.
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
                && *notice == completion_id_for_call(id)
                && notice_actor::ends_only(ends.as_ref(), WorkKind::Call, id)
        }
        notice_actor::Command::Untell {
            notice, subject, ..
        } => subject == id && *notice == completion_id_for_call(id),
        _ => false,
    }
}
