//! What recovery does with an unsettled notice. Decisions only: the callers
//! read the evidence and carry out the answer.
use crate::store::{
    CallNoticeDelivery, NoticeDeliveryState, NoticeDispatchProvenance, NoticeEchoEvidence,
};

/// What this Controller knows about a notice now. Asked only when the
/// evidence leaves the question open.
pub(super) trait Live {
    /// The parent's turn runs or starts.
    fn parent_busy(&self) -> bool;
    /// The parent is gone or closing.
    fn parent_gone(&self) -> bool;
    /// The claim stamped `stamp` belongs to a dispatch of this Controller.
    fn owns_claim(&self, stamp: i64) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    /// Someone else settles it, or it is settled.
    Leave,
    /// Settled: only a leftover queue copy goes.
    DropCopy,
    Consume {
        echo_seq: u64,
    },
    Accept {
        echo_seq: u64,
    },
    Unknown {
        reason: &'static str,
        echo_seq: Option<u64>,
        drop_copy: bool,
    },
    /// Never claimed: wake its queue copy, or queue it again.
    Deliver,
}

pub(super) fn settle(
    notice: &CallNoticeDelivery,
    evidence: NoticeEchoEvidence,
    live: &impl Live,
) -> Action {
    let settled = notice.state == NoticeDeliveryState::Unknown;
    let (echo_seq, turn_completed, superseded_by_user_turn) = match evidence {
        NoticeEchoEvidence::Echoed {
            echo_seq,
            turn_completed,
            superseded_by_user_turn,
        } => (echo_seq, turn_completed, superseded_by_user_turn),
        // It may have arrived, so it is never sent again.
        NoticeEchoEvidence::Unclear if notice.state == NoticeDeliveryState::Enqueued => {
            return Action::Unknown {
                reason: "dispatch_unconfirmed",
                echo_seq: None,
                drop_copy: true,
            };
        }
        NoticeEchoEvidence::Unclear => return Action::Leave,
        NoticeEchoEvidence::Absent => return settle_absent(notice, live),
    };
    let unknown = |reason| Action::Unknown {
        reason,
        echo_seq: Some(echo_seq),
        drop_copy: true,
    };
    match (turn_completed, superseded_by_user_turn) {
        (Some(true), _) => Action::Consume { echo_seq },
        (Some(false), _) | (None, true) if settled => Action::DropCopy,
        (Some(false), _) => unknown("turn_not_completed"),
        (None, true) => unknown("superseded_by_user_turn"),
        (None, false) if settled => Action::Leave,
        (None, false) if live.parent_busy() => Action::Accept { echo_seq },
        (None, false) => unknown("turn_unconfirmed"),
    }
}

/// No echo in the transcript.
fn settle_absent(notice: &CallNoticeDelivery, live: &impl Live) -> Action {
    let unknown = |reason, echo_seq, drop_copy| Action::Unknown {
        reason,
        echo_seq,
        drop_copy,
    };
    match notice.state {
        NoticeDeliveryState::Unknown => return Action::Leave,
        NoticeDeliveryState::Accepted => {
            return unknown("transcript_cleared", notice.echo_seq, false);
        }
        _ => {}
    }
    match notice.dispatch_started_at_ms {
        Some(stamp) if live.owns_claim(stamp) => Action::Leave,
        // Handed to a worker before a restart: it may have been delivered, so
        // it is never sent again.
        Some(_) => unknown("dispatch_unconfirmed", None, true),
        None if live.parent_gone() => unknown("parent_unavailable", None, false),
        None => Action::Deliver,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Unclaimed {
    /// The in-flight prompt settles it.
    Leave,
    /// A client's message has its delivery ID: bind a fresh one.
    Rebind,
    /// Queue it (again), under the same delivery ID.
    Enqueue,
    Unknown(&'static str),
}

/// A never claimed peer or approval notice whose queue answers already.
/// `None`: it left the queue, see [`missing`].
pub(super) fn queued(
    trusted_queued: bool,
    foreign_queued: bool,
    provenance: NoticeDispatchProvenance,
) -> Option<Unclaimed> {
    if foreign_queued || provenance == NoticeDispatchProvenance::Foreign {
        Some(Unclaimed::Rebind)
    } else {
        trusted_queued.then_some(Unclaimed::Enqueue)
    }
}

/// The notice left the queue without an echo while an earlier release ran.
pub(super) fn missing(
    provenance: NoticeDispatchProvenance,
    in_flight: bool,
    reminder: bool,
) -> Unclaimed {
    if in_flight {
        return Unclaimed::Leave;
    }
    match provenance {
        // That release dropped the reminder on purpose.
        NoticeDispatchProvenance::Absent if reminder => Unclaimed::Unknown("withdrawn"),
        NoticeDispatchProvenance::Absent => Unclaimed::Enqueue,
        NoticeDispatchProvenance::Foreign => Unclaimed::Rebind,
        NoticeDispatchProvenance::Trusted {
            undelivered_retired: true,
        } => Unclaimed::Unknown("undelivered_retired"),
        NoticeDispatchProvenance::Trusted {
            undelivered_retired: false,
        } => Unclaimed::Unknown("dispatch_unconfirmed"),
    }
}
