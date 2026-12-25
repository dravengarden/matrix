//! What the host does with approvals that are in the Home ledger.
use anyhow::{Result, bail};

use super::{
    ApprovalNoticeInput, DecideApprovalOutcome, DeferredSettlement, RecordApprovalOutcome,
    steps::{Command, Reply, Step},
};
use crate::store::{
    StorageBackend, Store,
    managed_calls::ledger::{CallTables, approval_reads as rows},
};

/// The commit of a withdrawal says so when it finds a call for the same request.
pub(in crate::store::managed_calls) const CALL_WAS_FASTER: &str = "the call was recorded meanwhile";

/// The answer of the actor. `None`: the parent does not take it.
type Answer = Option<Reply>;

fn changed(answer: Answer) -> Result<bool> {
    match answer {
        Some(Reply::Done { changed }) => Ok(changed),
        None => Ok(false),
        Some(other) => bail!("the approvals answered {other:?}"),
    }
}

impl Store {
    /// The approvals have moved. They are then asked about here only.
    pub(super) async fn approvals_moved(&self) -> Result<bool> {
        Ok(self.stay::<CallTables>().await?.home().is_some())
    }

    /// `new_work`: only a parent that takes new work, as [`super`] says. Its row is not
    /// locked: a parent that goes to the Trash meanwhile went there afterwards.
    async fn tell_approvals(
        &self,
        parent: &str,
        new_work: bool,
        at_ms: i64,
        step: Step,
    ) -> Result<Answer> {
        let takes = match &self.backend {
            StorageBackend::Postgres(db) => db.parent_takes(parent, new_work).await?,
            StorageBackend::Sqlite(db) => db.parent_takes(parent, new_work).await?,
        };
        if !takes {
            return Ok(None);
        }
        let actors = self.moved.calls.commands()?;
        let command = Command { at_ms, step };
        actors.approvals(parent, command).await.map(Some)
    }

    pub(super) async fn ask_moved(
        &self,
        new: &super::NewApproval,
    ) -> Result<RecordApprovalOutcome> {
        let step = Step::Ask {
            new: Box::new(new.clone()),
        };
        let parent = &new.parent_session_id;
        let answer = self.tell_approvals(parent, true, new.now_ms, step).await?;
        Ok(match answer {
            None => RecordApprovalOutcome::ParentUnavailable,
            Some(Reply::Recorded { approval, revision }) => RecordApprovalOutcome::Recorded {
                approval: *approval,
                prompt_revision: revision,
            },
            Some(Reply::Existing { approval }) => RecordApprovalOutcome::Existing(*approval),
            Some(Reply::Conflict { approval }) => RecordApprovalOutcome::Conflict(*approval),
            Some(other) => bail!("the approvals answered {other:?}"),
        })
    }

    pub(super) async fn decide_moved(
        &self,
        parent: &str,
        decisions: &[super::ApprovalDecisionInput],
        ttl_ms: i64,
        now_ms: i64,
    ) -> Result<DecideApprovalOutcome> {
        let step = Step::Decide {
            decisions: decisions.to_vec(),
            ttl_ms,
        };
        Ok(
            match self.tell_approvals(parent, true, now_ms, step).await? {
                None => DecideApprovalOutcome::ParentUnavailable,
                Some(Reply::Decided { decided, revision }) => DecideApprovalOutcome::Decided {
                    decided,
                    prompt_revision: revision,
                },
                Some(Reply::NoticeMissing) => {
                    bail!("declining a deferred call requires its outcome notice")
                }
                Some(other) => bail!("the approvals answered {other:?}"),
            },
        )
    }

    /// Whether the step changed this approval.
    pub(super) async fn change_moved(
        &self,
        parent: &str,
        new_work: bool,
        now_ms: i64,
        step: Step,
    ) -> Result<bool> {
        changed(self.tell_approvals(parent, new_work, now_ms, step).await?)
    }

    pub(super) async fn fail_moved(
        &self,
        parent: &str,
        approval: &str,
        notice: &ApprovalNoticeInput,
        now_ms: i64,
    ) -> Result<DeferredSettlement> {
        let step = Step::Failed {
            approval: approval.into(),
            notice: notice.clone(),
        };
        Ok(
            match self.tell_approvals(parent, true, now_ms, step).await? {
                None => DeferredSettlement::ParentUnavailable,
                Some(Reply::Done { changed: true }) => DeferredSettlement::Settled,
                Some(Reply::Done { changed: false }) => DeferredSettlement::NotPending,
                Some(other) => bail!("the approvals answered {other:?}"),
            },
        )
    }

    /// A call that was recorded at the same moment makes the actor look again.
    pub(super) async fn withdraw_moved(
        &self,
        parent: &str,
        approval: &str,
        notice: &ApprovalNoticeInput,
        now_ms: i64,
    ) -> Result<DeferredSettlement> {
        let step = || Step::Withdraw {
            approval: approval.into(),
            notice: notice.clone(),
        };
        let answer = match self.tell_approvals(parent, true, now_ms, step()).await {
            Err(error) if format!("{error:#}").contains(CALL_WAS_FASTER) => {
                self.tell_approvals(parent, true, now_ms, step()).await?
            }
            answer => answer?,
        };
        Ok(match answer {
            None => DeferredSettlement::ParentUnavailable,
            Some(Reply::Done { changed: true }) => DeferredSettlement::Settled,
            Some(Reply::Done { changed: false }) => DeferredSettlement::NotPending,
            Some(other) => bail!("the approvals answered {other:?}"),
        })
    }

    pub(super) async fn withdraw_all_moved(
        &self,
        parent: &str,
        now_ms: i64,
    ) -> Result<Vec<String>> {
        let step = Step::WithdrawAll;
        match self.tell_approvals(parent, false, now_ms, step).await? {
            None => Ok(Vec::new()),
            Some(Reply::Withdrawn { approvals }) => Ok(approvals),
            Some(other) => bail!("the approvals answered {other:?}"),
        }
    }

    pub(super) async fn expire_moved(&self, now_ms: i64) -> Result<Vec<String>> {
        let mut expired = Vec::new();
        for parent in self.parents_of_moved(rows::Which::Elapsed(now_ms)).await? {
            let actors = self.moved.calls.commands()?;
            let command = Command {
                at_ms: now_ms,
                step: Step::Expire,
            };
            // Also those of a parent that is gone.
            if changed(Some(actors.approvals(&parent, command).await?))? {
                expired.push(parent);
            }
        }
        Ok(expired)
    }

    pub(super) async fn prune_moved(&self, before_ms: i64) -> Result<u64> {
        let mut pruned = 0;
        for parent in self.parents_of_moved(rows::Which::Over(before_ms)).await? {
            let step = Step::Prune { before_ms };
            match self.tell_approvals(&parent, false, before_ms, step).await? {
                Some(Reply::Pruned { count }) => pruned += count,
                None => {}
                Some(other) => bail!("the approvals answered {other:?}"),
            }
        }
        Ok(pruned)
    }

    async fn parents_of_moved(&self, which: rows::Which) -> Result<Vec<String>> {
        let stay = self.stay::<CallTables>().await?;
        match stay.home() {
            Some(home) => {
                home.read::<CallTables, _>(move |db| rows::parents(db, which))
                    .await
            }
            None => Ok(Vec::new()),
        }
    }
}
