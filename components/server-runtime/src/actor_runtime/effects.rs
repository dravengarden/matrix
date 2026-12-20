//! K2 is a trusted local scheduler boundary. Packs have no attempt, evidence
//! or settlement capability. The Provider must verify proofs before submission.
use super::{ActorRuntimeHost, CrashPoint, envelope::amount};
use crate::actor_ledger::{Attempt, Authority, Effect, EffectClass, EffectOutcome};
use anyhow::{Result, ensure};

#[derive(Clone, Copy, Debug)]
pub struct DispatchReceipt {
    pub outcome: EffectOutcome,
    pub actual_minor: i64,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetSettlement {
    pub reserved_minor: i64,
    pub actual_minor: i64,
    pub refund_minor: i64,
    pub overrun_minor: i64,
}

#[derive(Clone, Copy, Debug)]
pub enum RetryProof {
    Idempotent,
    NotApplied,
}

struct Running<'a, B, E> {
    host: &'a ActorRuntimeHost<B, E>,
    attempt: Attempt,
    settled: bool,
}

impl<B, E> Drop for Running<'_, B, E> {
    fn drop(&mut self) {
        if !self.settled
            && let Err(error) = self.host.home.lock().writer.worker_lost(&self.attempt)
        {
            tracing::warn!(%error, "could not mark lost effect worker");
        }
    }
}

impl super::Home {
    fn effect(&self, auth: Authority<'_>, id: &str) -> Result<Effect> {
        self.admission.check_device(auth)?;
        self.writer.effect(auth, id)
    }
}

impl<B, E> ActorRuntimeHost<B, E> {
    pub fn effect(&self, auth: Authority<'_>, id: &str) -> Result<Effect> {
        self.home.lock().effect(auth, id)
    }

    /// Project the SDK settlement from durable accounting, including after
    /// reopening. An unsettled hold has no settlement, even at zero cost.
    pub fn settlement(&self, auth: Authority<'_>, id: &str) -> Result<Option<BudgetSettlement>> {
        let home = self.home.lock();
        let Some(actual_minor) = home.effect(auth, id)?.charged else {
            return Ok(None);
        };
        let reserved_minor: i64 = home.writer.checkpoints().with_reader(|db| {
            Ok(
                db.query_row("SELECT cost FROM effects WHERE effect_id=?", [id], |r| {
                    r.get(0)
                })?,
            )
        })?;
        Ok(Some(BudgetSettlement {
            reserved_minor,
            actual_minor,
            refund_minor: (reserved_minor - actual_minor).max(0),
            overrun_minor: (actual_minor - reserved_minor).max(0),
        }))
    }

    /// Compare the scheduler's observed epoch and generation, then claim one
    /// dispatch. The closure receives the persisted identity and payload.
    /// Cancellation or an inconclusive result fences the running worker.
    pub async fn dispatch<F: Future<Output = Result<DispatchReceipt>>>(
        &self,
        auth: Authority<'_>,
        previous: &Attempt,
        send: impl FnOnce(Effect) -> F,
    ) -> Result<Effect> {
        let attempt = {
            let mut home = self.home.lock();
            ensure!(!home.resources_fenced, "reopen Home after K3 failure");
            let effect = home.effect(auth, &previous.effect_id)?;
            if effect.charged.is_some() {
                return Ok(effect);
            }
            home.writer.start_attempt(previous)?
        };
        let mut running = Running {
            host: self,
            attempt,
            settled: false,
        };
        let claimed = {
            let mut home = self.home.lock();
            home.effect(auth, &previous.effect_id)?;
            home.writer.mark_may_have_sent(&running.attempt)?;
            home.effect(auth, &previous.effect_id)?
        };
        CrashPoint::BeforeSend.hit();
        let response = send(claimed).await;
        CrashPoint::AfterSend.hit();
        let receipt = response?;
        amount(receipt.actual_minor)?;
        CrashPoint::BeforeSettle.hit();
        self.home.lock().writer.complete(
            &running.attempt,
            receipt.outcome,
            receipt.actual_minor,
        )?;
        running.settled = true;
        CrashPoint::AfterSettle.hit();
        self.effect(auth, &previous.effect_id)
    }

    /// Cancel only an observed, provably unsent attempt. The writer fences a racing dispatch.
    pub fn cancel_never_sent(&self, attempt: &Attempt) -> Result<()> {
        self.home.lock().writer.cancel_never_sent(attempt)
    }

    pub fn worker_lost(&self, attempt: &Attempt) -> Result<()> {
        self.home.lock().writer.worker_lost(attempt)
    }

    pub fn reconcile_retry(
        &self,
        auth: Authority<'_>,
        attempt: &Attempt,
        proof: RetryProof,
    ) -> Result<()> {
        let mut home = self.home.lock();
        let effect = home.effect(auth, &attempt.effect_id)?;
        ensure!(
            matches!(
                (effect.class, proof),
                (EffectClass::Idempotent, RetryProof::Idempotent)
                    | (EffectClass::Authoritative, RetryProof::NotApplied)
            ),
            "incompatible retry proof"
        );
        home.writer.reconcile_retry(attempt)
    }

    pub fn reconcile_receipt(&self, attempt: &Attempt, receipt: DispatchReceipt) -> Result<()> {
        amount(receipt.actual_minor)?;
        self.home
            .lock()
            .writer
            .reconcile_receipt(attempt, receipt.outcome, receipt.actual_minor)
    }

    pub fn settle_with_evidence(
        &self,
        attempt: &Attempt,
        receipt: DispatchReceipt,
        evidence_ref: &str,
    ) -> Result<()> {
        amount(receipt.actual_minor)?;
        self.home.lock().writer.settle_with_evidence(
            attempt,
            receipt.outcome,
            receipt.actual_minor,
            evidence_ref,
        )
    }
}
