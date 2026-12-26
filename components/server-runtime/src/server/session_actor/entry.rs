//! What brings new work to a session. Whoever limits that is asked before anything is
//! accepted, reserved or taken from a sender. Evidence, a stop and whatever takes work
//! away always come through.
use std::sync::Arc;

use anyhow::Result;

use super::{Rule, Text, ToSession};
use crate::{
    agent_model::NoticeKind,
    matrix_session_rules::{
        session::{Kind, New, Origin},
        work::{NoticeSource, WorkKind},
    },
    server::delivery_trial::{NotInTrial, Route},
};

/// Whether this way is open for a session. Without one every way is.
/// It is asked inside the decision of the actor, so it must not wait or read anything.
pub type Entry = Arc<dyn for<'a> Fn(&str, Route<'a>) -> Result<(), NotInTrial> + Send + Sync>;

/// None: no new work.
pub(super) fn of_rule<'a>(
    rule: &'a Rule,
    text: Option<&'a Text>,
    again: bool,
) -> Option<Route<'a>> {
    let name = match rule {
        Rule::Submit {
            new:
                New {
                    cmid: Some(cmid),
                    kind: Kind::Prompt,
                    ..
                },
            origin: Some(Origin::Owner),
            by: Origin::Owner,
            front: false,
            managed: false,
        } if !again && let Some(text) = text => {
            return Some(Route::OwnerPrompt {
                cmid,
                text: &text.text,
                content: &text.content,
            });
        }
        Rule::Submit { .. } => "submit",
        Rule::SubmitFirst { .. } => "submit first",
        Rule::EditQueued { .. } => "edit a queued prompt",
        Rule::SendNow { .. } => "send now",
        Rule::AddDraft { .. } => "add a draft",
        Rule::EditDraft { .. } => "edit a draft",
        Rule::ScheduleDraft { .. } => "schedule a draft",
        Rule::DraftDue { .. } => "a draft is due",
        Rule::SendDraft { .. } | Rule::SendAllDrafts { .. } => "send a draft",
        Rule::WrapUp { .. } => "wrap up",
        Rule::HoldDelivery { .. } | Rule::ReplaceTurn { .. } => "replace the turn",
        Rule::Steer { .. } => "steer",
        Rule::Transfer { .. } | Rule::OfferDraft { .. } => "move a draft",
        Rule::HandOver { .. } | Rule::TakeOver { .. } => "change the agent",
        Rule::Configure { .. } => "configure",
        Rule::Clear { .. } => "clear",
        Rule::Supervise { .. } => "supervise",
        Rule::Reserve { .. } => "move the session",
        Rule::Lease { .. } | Rule::Tell { .. } | Rule::Round { .. } => "work",
        Rule::ArmWakeup { .. } | Rule::WakeupDue { .. } => "wakeup",
        Rule::RemoveQueued { .. }
        | Rule::CancelQueued { .. }
        | Rule::ClearQueue
        | Rule::ReorderQueue { .. }
        | Rule::QueuedToDraft { .. }
        | Rule::RemoveDraft { .. }
        | Rule::ClearDrafts
        | Rule::ReorderDrafts { .. }
        | Rule::UnscheduleDraft { .. }
        | Rule::Edit { .. }
        | Rule::AbandonEdit { .. }
        | Rule::Pause { .. }
        | Rule::PersonResumes
        | Rule::AfterHold
        | Rule::ReleaseDelivery { .. }
        | Rule::Steered { .. }
        | Rule::OfferEnded { .. }
        | Rule::HandedOver { .. }
        | Rule::Rename { .. }
        | Rule::Corrected { .. }
        | Rule::ClearOver { .. }
        | Rule::Drain { .. }
        | Rule::Delivered { .. }
        | Rule::Returned { .. }
        | Rule::Dropped { .. }
        | Rule::Unconfirmed { .. }
        | Rule::NoTrace { .. }
        | Rule::CameBack { .. }
        | Rule::Inherited { .. }
        | Rule::Shown { .. }
        | Rule::TurnStarted { .. }
        | Rule::TurnEnded { .. }
        | Rule::StatusChanged { .. }
        | Rule::AskStop { .. }
        | Rule::LiftHold
        | Rule::StopOver
        | Rule::WorkerIdle { .. }
        | Rule::TurnObserved { .. }
        | Rule::Over { .. }
        | Rule::WorkerHoldsPrompt
        | Rule::Reloading
        | Rule::Release { .. }
        | Rule::Untell { .. }
        | Rule::Drop { .. }
        | Rule::Cleared { .. }
        | Rule::RetireWakeup { .. }
        | Rule::HumanTurn
        | Rule::KeepMissed
        | Rule::Close { .. } => return None,
    };
    Some(Route::Other(name))
}

/// The same for what work asks of the session.
pub(super) fn of_work(command: &ToSession) -> Option<Route<'_>> {
    Some(match command {
        ToSession::Tell {
            notice,
            text,
            source: NoticeSource::BackgroundCommand,
            clear_generation,
            ends,
        } if NoticeKind::from_cmid(notice) == Some(NoticeKind::BackgroundCommand)
            && ends
                .as_ref()
                .is_none_or(|work| work.kind == WorkKind::Command) =>
        {
            Route::CommandNotice {
                notice,
                text,
                clear_generation: *clear_generation,
                ends: ends.as_ref().map(|work| work.id.as_str()),
            }
        }
        ToSession::Tell { .. } => Route::Other("notice"),
        ToSession::Lease { work, .. } if work.kind == WorkKind::Command => {
            Route::CommandLease { command: &work.id }
        }
        ToSession::Lease { .. } => Route::Other("lease"),
        ToSession::Round { .. } => Route::Other("call"),
        ToSession::Keep { .. }
        | ToSession::Cleanup { .. }
        | ToSession::End { .. }
        | ToSession::Untell { .. }
        | ToSession::Drop { .. } => return None,
    })
}
