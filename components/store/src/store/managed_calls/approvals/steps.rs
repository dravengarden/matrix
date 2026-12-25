//! What the host may tell the actor `approvals:<parent>`, what it hears, and what each
//! step does to the approvals of one parent. The decisions are those of the statements
//! in `approvals.rs`; the actor is in the server.
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::{
    ApprovalDecision, ApprovalDecisionInput, ApprovalNoticeInput, ApprovalNoticeOutcome,
    ApprovalScopeKind, ApprovalState as State, DeferredDispatchState as Dispatch,
    ManagedCallApproval as Approval, NewApproval, PolicyApplyState,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub at_ms: i64,
    pub step: Step,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    /// An agent asks. The parent takes new work.
    Ask {
        new: Box<NewApproval>,
    },
    /// A person answers. The parent takes new work.
    Decide {
        decisions: Vec<ApprovalDecisionInput>,
        ttl_ms: i64,
    },
    Seen {
        approval: String,
    },
    /// A call was admitted with it.
    Admitted {
        approval: String,
        fingerprint: String,
    },
    /// The settings of the session have what it allows.
    PolicyApplied {
        approval: String,
    },
    /// The allowed call was admitted.
    Dispatched {
        approval: String,
        fingerprint: String,
        call: String,
    },
    /// The allowed call can never start.
    Failed {
        approval: String,
        notice: ApprovalNoticeInput,
    },
    /// The parent is gone, so the allowed call does not start.
    Discard {
        approval: String,
    },
    /// A person takes the allowed call back before there is one. It counts as declined.
    Withdraw {
        approval: String,
        notice: ApprovalNoticeInput,
    },
    /// The parent is about to be deleted for good. Nobody answers any more, and nothing
    /// that was allowed starts.
    WithdrawAll,
    Expire,
    /// Forget what is over and was last changed before this.
    Prune {
        before_ms: i64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    Recorded {
        approval: Box<Approval>,
        revision: i64,
    },
    /// The same question is still open, or answered and not used.
    Existing {
        approval: Box<Approval>,
    },
    /// Another question has its place.
    Conflict {
        approval: Box<Approval>,
    },
    Decided {
        decided: Vec<Approval>,
        /// If the list of questions changed.
        revision: Option<i64>,
    },
    Done {
        changed: bool,
    },
    Pruned {
        count: u64,
    },
    /// These are over.
    Withdrawn {
        approvals: Vec<String>,
    },
    /// Nothing was changed: a declined call needs its notice.
    NoticeMissing,
}

/// The approvals of one parent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    pub approvals: Vec<Approval>,
    /// Counts the changes of what the parent is asked.
    pub revision: i64,
}

/// What a step has to look up besides the approvals.
#[derive(Clone, Debug, Default)]
pub struct Around {
    /// The call of [`Step::Dispatched`] belongs to this request of the parent.
    pub request: Option<String>,
    /// The request of [`Step::Withdraw`] has a call already.
    pub called: bool,
    /// Approvals with a notice that is not settled.
    pub told: BTreeSet<String>,
}

/// A notice that the step sends.
pub struct Tell {
    pub approval: String,
    pub outcome: ApprovalNoticeOutcome,
    pub notice: ApprovalNoticeInput,
}

const fn done(changed: bool) -> Reply {
    Reply::Done { changed }
}

/// Its launch, or the change of the settings that it allows, still has to happen.
/// Such a one does not run out.
#[must_use]
pub fn pinned(approval: &Approval) -> bool {
    waits_for_launch(approval) || approval.policy_apply_state == Some(PolicyApplyState::Pending)
}

fn waits_for_launch(approval: &Approval) -> bool {
    approval.deferred_dispatch_state == Some(Dispatch::Pending)
}

/// A person or a launch still has to do something with it.
#[must_use]
pub fn open(approval: &Approval) -> bool {
    approval.state == State::Waiting || launches(approval)
}

/// The allowed call may be recorded now.
#[must_use]
pub fn launches(approval: &Approval) -> bool {
    approval.state == State::Decided && waits_for_launch(approval)
}

/// It runs out now.
#[must_use]
pub fn elapsed(approval: &Approval, now_ms: i64) -> bool {
    let live = match approval.state {
        State::Waiting => true,
        State::Decided => !pinned(approval),
        State::Admitted | State::Expired | State::Discarded => false,
    };
    live && approval.expires_at_ms <= now_ms
}

/// It is over, and nothing goes on with it.
#[must_use]
pub fn over(approval: &Approval, before_ms: i64) -> bool {
    !matches!(approval.state, State::Waiting | State::Decided)
        && approval.updated_at_ms < before_ms
        && !pinned(approval)
}

fn touch(approval: &mut Approval, now_ms: i64) {
    approval.updated_at_ms = now_ms.max(approval.updated_at_ms.saturating_add(1));
}

fn asked(new: NewApproval) -> Approval {
    Approval {
        approval_id: new.approval_id,
        parent_session_id: new.parent_session_id,
        request_id: new.request_id,
        scope_kind: new.scope_kind,
        scope_value: new.scope_value,
        request_fingerprint: new.request_fingerprint,
        agent: new.agent,
        purpose_json: new.purpose_json,
        summary: new.summary,
        reason: new.reason,
        preset: new.preset,
        state: State::Waiting,
        decision: None,
        policy_apply_state: None,
        deferred_call_json: new.deferred_call_json,
        deferred_dispatch_state: None,
        deferred_call_id: None,
        seen_at_ms: None,
        expires_at_ms: new.expires_at_ms,
        decided_at_ms: None,
        created_at_ms: new.now_ms,
        updated_at_ms: new.now_ms,
    }
}

fn decide(approval: &mut Approval, decision: ApprovalDecision, until_ms: i64, now_ms: i64) {
    let widens =
        decision == ApprovalDecision::Session && approval.scope_kind == ApprovalScopeKind::Policy;
    let dispatch = match decision {
        ApprovalDecision::Decline => Dispatch::Notified,
        ApprovalDecision::Once | ApprovalDecision::Session => Dispatch::Pending,
    };
    approval.state = State::Decided;
    approval.decision = Some(decision);
    approval.decided_at_ms = Some(now_ms);
    approval.expires_at_ms = until_ms;
    approval.policy_apply_state = widens.then_some(PolicyApplyState::Pending);
    let deferred = approval.deferred_call_json.is_some();
    approval.deferred_dispatch_state = deferred.then_some(dispatch);
    touch(approval, now_ms);
}

impl Asked {
    fn expire(&mut self, now_ms: i64) -> bool {
        let mut changed = false;
        for approval in &mut self.approvals {
            if elapsed(approval, now_ms) {
                approval.state = State::Expired;
                touch(approval, now_ms);
                changed = true;
            }
        }
        self.revision += i64::from(changed);
        changed
    }

    /// Change this one if it is as `fits` wants it. `asks`: the parent is asked
    /// something else then.
    fn change(
        &mut self,
        id: &str,
        asks: bool,
        fits: impl FnOnce(&Approval) -> bool,
        change: impl FnOnce(&mut Approval),
    ) -> bool {
        let mut all = self.approvals.iter_mut();
        let found = all.find(|approval| approval.approval_id == id);
        let Some(approval) = found.filter(|approval| fits(approval)) else {
            return false;
        };
        change(approval);
        self.revision += i64::from(asks);
        true
    }

    fn ask(&mut self, new: NewApproval, now_ms: i64) -> Reply {
        self.expire(now_ms);
        let live = self.approvals.iter().find(|one| {
            matches!(one.state, State::Waiting | State::Decided)
                && one.request_id == new.request_id
                && one.scope_kind == new.scope_kind
                && one.scope_value == new.scope_value
        });
        if let Some(live) = live {
            let approval = Box::new(live.clone());
            return if live.request_fingerprint == new.request_fingerprint {
                Reply::Existing { approval }
            } else {
                Reply::Conflict { approval }
            };
        }
        let approval = asked(new);
        self.approvals.push(approval.clone());
        self.revision += 1;
        Reply::Recorded {
            approval: Box::new(approval),
            revision: self.revision,
        }
    }

    fn decide(
        &mut self,
        decisions: Vec<ApprovalDecisionInput>,
        until_ms: i64,
        now_ms: i64,
        tell: &mut Vec<Tell>,
    ) -> Reply {
        let before = self.clone();
        let mut changed = self.expire(now_ms);
        let mut decided = Vec::new();
        for input in decisions {
            let waits = |one: &&mut Approval| {
                one.approval_id == input.approval_id && one.state == State::Waiting
            };
            let Some(approval) = self.approvals.iter_mut().find(waits) else {
                continue;
            };
            decide(approval, input.decision, until_ms, now_ms);
            if approval.deferred_dispatch_state == Some(Dispatch::Notified) {
                let Some(notice) = input.decline_notice else {
                    *self = before;
                    tell.clear();
                    return Reply::NoticeMissing;
                };
                tell.push(Tell {
                    approval: input.approval_id,
                    outcome: ApprovalNoticeOutcome::Declined,
                    notice,
                });
            }
            decided.push(approval.clone());
        }
        changed |= !decided.is_empty();
        self.revision += i64::from(changed);
        Reply::Decided {
            decided,
            revision: changed.then_some(self.revision),
        }
    }

    fn take_all_back(&mut self, now_ms: i64) -> Vec<String> {
        let mut withdrawn = Vec::new();
        for one in self.approvals.iter_mut().filter(|one| open(one)) {
            one.state = State::Discarded;
            let deferred = one.deferred_call_json.is_some();
            one.deferred_dispatch_state = deferred.then_some(Dispatch::Discarded);
            touch(one, now_ms);
            withdrawn.push(one.approval_id.clone());
        }
        self.revision += i64::from(!withdrawn.is_empty());
        withdrawn
    }

    /// One whose notice is not settled stays. Returns how many went.
    fn prune(&mut self, before_ms: i64, told: &BTreeSet<String>) -> u64 {
        let before = self.approvals.len();
        self.approvals
            .retain(|one| !over(one, before_ms) || told.contains(&one.approval_id));
        (before - self.approvals.len()) as u64
    }

    fn withdraw(&mut self, approval: &str, now_ms: i64) -> bool {
        self.change(approval, true, launches, |one| {
            one.decision = Some(ApprovalDecision::Decline);
            one.deferred_dispatch_state = Some(Dispatch::Notified);
            touch(one, now_ms);
        })
    }

    /// Take the step. What it returns is to be told with the same commit.
    pub fn step(&mut self, now_ms: i64, step: Step, around: &Around) -> (Reply, Vec<Tell>) {
        let mut tell = Vec::new();
        let reply = match step {
            Step::Ask { new } => self.ask(*new, now_ms),
            Step::Decide { decisions, ttl_ms } => {
                let until_ms = now_ms.saturating_add(ttl_ms);
                self.decide(decisions, until_ms, now_ms, &mut tell)
            }
            Step::Seen { approval } => done(self.change(
                &approval,
                false,
                |one| one.state == State::Waiting,
                |one| one.seen_at_ms = one.seen_at_ms.or(Some(now_ms)),
            )),
            Step::Admitted {
                approval,
                fingerprint,
            } => done(self.change(
                &approval,
                true,
                |one| {
                    use ApprovalDecision::{Once, Session};
                    one.request_fingerprint == fingerprint
                        && one.state == State::Decided
                        && matches!(one.decision, Some(Once | Session))
                        && one.deferred_dispatch_state.is_none()
                        && one.expires_at_ms > now_ms
                },
                |one| {
                    one.state = State::Admitted;
                    touch(one, now_ms);
                },
            )),
            Step::PolicyApplied { approval } => done(self.change(
                &approval,
                false,
                |one| one.policy_apply_state == Some(PolicyApplyState::Pending),
                |one| {
                    one.policy_apply_state = Some(PolicyApplyState::Applied);
                    touch(one, now_ms);
                },
            )),
            Step::Dispatched {
                approval,
                fingerprint,
                call,
            } => done(self.change(
                &approval,
                true,
                |one| {
                    one.request_fingerprint == fingerprint
                        && launches(one)
                        && around.request.as_ref() == Some(&one.request_id)
                },
                |one| {
                    one.state = State::Admitted;
                    one.deferred_dispatch_state = Some(Dispatch::Dispatched);
                    one.deferred_call_id = Some(call);
                    touch(one, now_ms);
                },
            )),
            Step::Failed { approval, notice } => {
                let failed = self.change(&approval, true, launches, |one| {
                    one.state = State::Admitted;
                    one.deferred_dispatch_state = Some(Dispatch::Notified);
                    touch(one, now_ms);
                });
                if failed {
                    tell.push(Tell {
                        approval,
                        outcome: ApprovalNoticeOutcome::Failed,
                        notice,
                    });
                }
                done(failed)
            }
            Step::Discard { approval } => done(self.change(&approval, true, launches, |one| {
                one.state = State::Discarded;
                one.deferred_dispatch_state = Some(Dispatch::Discarded);
                touch(one, now_ms);
            })),
            Step::Withdraw { approval, notice } => {
                let withdrawn = !around.called && self.withdraw(&approval, now_ms);
                tell.extend(withdrawn.then_some(Tell {
                    approval,
                    outcome: ApprovalNoticeOutcome::Declined,
                    notice,
                }));
                done(withdrawn)
            }
            Step::WithdrawAll => Reply::Withdrawn {
                approvals: self.take_all_back(now_ms),
            },
            Step::Expire => done(self.expire(now_ms)),
            Step::Prune { before_ms } => Reply::Pruned {
                count: self.prune(before_ms, &around.told),
            },
        };
        (reply, tell)
    }
}
