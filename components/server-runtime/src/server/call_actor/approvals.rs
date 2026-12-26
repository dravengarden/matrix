//! The actor `approvals:<parent>`: what a person is asked before there is a call. One
//! actor has all questions of a parent, because a person answers them together.
//!
//! It launches nothing. The host starts an allowed call and says so here. The notice
//! about a declined one goes to `notices:<parent>` in the same commit.
use anyhow::{Context as _, Result, bail, ensure};

use crate::actor_ledger::Connection;
use crate::actor_runtime::{ActorCall, ActorInput, Decision, Delivered, RustActor};
use crate::matrix_session_rules::work::NoticeSource;
use crate::server::notice_actor;
use crate::store::{
    ApprovalNoticeOutcome, approval_notice_completion_id,
    managed_calls::{
        approvals::steps::{Around, Asked, Command, Reply, Step, over},
        ledger::{self as rows, CallTables, approval_reads, reads},
    },
    notices::ledger as notice_rows,
};

pub const PREFIX: &str = "approvals:";

pub struct ApprovalActor;

const OUTCOMES: [ApprovalNoticeOutcome; 2] = [
    ApprovalNoticeOutcome::Declined,
    ApprovalNoticeOutcome::Failed,
];

fn parent(call: ActorCall<'_>) -> Result<&str> {
    let id = call.actor.strip_prefix(PREFIX);
    id.filter(|id| !id.is_empty()).context("no parent")
}

fn request_of<'a>(asked: &'a Asked, approval: &str) -> Option<&'a str> {
    let mut all = asked.approvals.iter();
    let found = all.find(|one| one.approval_id == approval);
    found.map(|one| one.request_id.as_str())
}

impl RustActor for ApprovalActor {
    const COMPONENT: &'static str = "approvals";
    const PREFIX: &'static str = PREFIX;
    /// All of it is in the rows.
    type State = ();
    type Command = Command;
    type Facts = (Asked, Around);
    type Reply = Reply;

    fn facts(
        &self,
        db: &Connection,
        call: ActorCall<'_>,
        input: &ActorInput<Command>,
    ) -> Result<(Asked, Around)> {
        let parent = parent(call)?;
        let asked = approval_reads::of_parent(db, parent)?;
        let mut around = Around::default();
        match input {
            ActorInput::Command(Command {
                step: Step::Dispatched { call, .. },
                ..
            }) => {
                let call = reads::one(db, call)?.map(|entry| entry.record);
                let call = call.filter(|call| call.placement.parent_session_id == parent);
                around.request = call.map(|call| call.request_id);
            }
            ActorInput::Command(Command {
                step: Step::Withdraw { approval, .. },
                ..
            }) => {
                if let Some(request) = request_of(&asked, approval) {
                    around.called = reads::by_request(db, parent, request)?.is_some();
                }
            }
            ActorInput::Command(Command {
                step: Step::Prune { before_ms },
                ..
            }) => {
                for one in asked.approvals.iter().filter(|one| over(one, *before_ms)) {
                    for outcome in OUTCOMES {
                        let notice = approval_notice_completion_id(&one.approval_id, outcome);
                        let notice = notice_rows::one(db, parent, &notice)?;
                        if notice.is_some_and(|entry| entry.notice.unsettled()) {
                            around.told.insert(one.approval_id.clone());
                        }
                    }
                }
            }
            _ => {}
        }
        Ok((asked, around))
    }

    fn apply(
        &self,
        call: ActorCall<'_>,
        _: Option<()>,
        input: ActorInput<Command>,
        (before, around): (Asked, Around),
    ) -> Result<Decision<(), Reply>> {
        let parent = parent(call)?.to_owned();
        let Command { at_ms, step } = match input {
            ActorInput::Command(command) => command,
            // The session is gone, and so is whoever wanted to know.
            ActorInput::Delivered(Delivered::Undelivered { .. }) => {
                return Ok(Decision::keep(Reply::Done { changed: false }));
            }
            ActorInput::Delivered(_) => bail!("nobody but the host tells the approvals anything"),
        };
        if let Step::Ask { new } = &step {
            ensure!(new.parent_session_id == parent, "asked of another session");
        }
        let withdrawn = match &step {
            Step::Withdraw { approval, .. } => request_of(&before, approval).map(str::to_owned),
            _ => None,
        };
        let mut after = before.clone();
        let (reply, tell) = after.step(at_ms, step, &around);
        let mut out = Decision::keep(reply);
        for tell in tell {
            let tell = notice_actor::Command::Tell {
                notice: approval_notice_completion_id(&tell.approval, tell.outcome),
                subject: tell.approval,
                text: tell.notice.notice_text,
                source: NoticeSource::ApprovalNotice,
                clear_generation: u64::try_from(tell.notice.clear_generation)?,
                ends: None,
            };
            let to = format!("{}{parent}", notice_actor::PREFIX);
            out.messages.push((to, serde_json::to_value(tell)?));
        }
        if after != before {
            out.rows = Some(Box::new(move |home, _| {
                home.core::<CallTables, _>(|tx| {
                    if let Some(request) = &withdrawn {
                        rows::check_no_call(tx, &parent, request)?;
                    }
                    rows::change_approvals(tx, &parent, &before, &after)
                })
            }));
        }
        Ok(out)
    }
}

/// What `approvals:<parent>` may say to the notices of a session: only what became of
/// a question.
pub fn may_say(from: &str, command: &notice_actor::Command) -> bool {
    let notice_actor::Command::Tell {
        notice,
        subject,
        // A question holds no lease.
        ends: None,
        ..
    } = command
    else {
        return false;
    };
    from.starts_with(PREFIX)
        && OUTCOMES.iter().any(|outcome| {
            let expected = approval_notice_completion_id(subject, *outcome);
            *notice == expected
        })
}
