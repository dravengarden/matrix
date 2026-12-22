//! K2 is a trusted local scheduler boundary. Packs have no attempt, evidence
//! or settlement capability. The Provider must verify proofs before submission.
use super::{ActorRuntimeHost, CrashPoint, Home, envelope::amount};
use crate::actor_ledger::{Attempt, Authority, Effect, EffectClass, EffectOutcome};
use anyhow::{Result, ensure};
use parking_lot::Mutex;
use std::sync::Arc;
use tokio::{runtime::Handle, task::spawn_blocking};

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

/// A receipt, and what to tell the actor when it settles.
pub(super) struct Sent {
    pub receipt: DispatchReceipt,
    pub report: Option<Vec<u8>>,
}

struct DispatchAuthority {
    scope: String,
    device: String,
    generation: i64,
}

impl DispatchAuthority {
    fn borrowed(&self) -> Authority<'_> {
        Authority {
            owner_scope: &self.scope,
            device: &self.device,
            generation: self.generation,
        }
    }
}

// Arm the guard on the blocking thread that claims the attempt. If the
// caller disappears before receiving it, the claim still gets fenced.
struct Running {
    home: Arc<Mutex<Home>>,
    runtime: Handle,
    attempt: Attempt,
    auth: DispatchAuthority,
    finished: bool,
}

fn mark_lost(home: &mut Home, attempt: &Attempt) {
    if let Err(error) = home.writer.worker_lost(attempt) {
        tracing::warn!(%error, "could not mark lost effect worker");
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if !self.finished {
            // Cancellation can drop a send future on a Tokio worker.
            let home = self.home.clone();
            let attempt = self.attempt.clone();
            self.runtime
                .spawn_blocking(move || mark_lost(&mut home.lock(), &attempt));
        }
    }
}

impl Running {
    fn finish(mut self, response: Result<Sent>) -> Result<Effect> {
        let mut home = self.home.lock();
        let settled = response.and_then(|Sent { receipt, report }| {
            amount(receipt.actual_minor)?;
            CrashPoint::BeforeSettle.hit();
            let (outcome, charge) = (receipt.outcome, receipt.actual_minor);
            match report {
                None => home.writer.complete(&self.attempt, outcome, charge),
                Some(report) => {
                    home.writer
                        .complete_with_report(&self.attempt, outcome, charge, &report)
                }
            }
        });
        self.finished = true;
        if let Err(error) = settled {
            // Normal failures must be durable before callers can reconcile.
            mark_lost(&mut home, &self.attempt);
            return Err(error);
        }
        CrashPoint::AfterSettle.hit();
        home.effect(self.auth.borrowed(), &self.attempt.effect_id)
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
        self.dispatch_reported(auth, previous, |effect| {
            let response = send(effect);
            async {
                Ok(Sent {
                    receipt: response.await?,
                    report: None,
                })
            }
        })
        .await
    }

    pub(super) async fn dispatch_reported<F: Future<Output = Result<Sent>>>(
        &self,
        auth: Authority<'_>,
        previous: &Attempt,
        send: impl FnOnce(Effect) -> F,
    ) -> Result<Effect> {
        let home = self.home.clone();
        let auth = DispatchAuthority {
            scope: auth.owner_scope.into(),
            device: auth.device.into(),
            generation: auth.generation,
        };
        let previous = previous.clone();
        let (claimed, running) = spawn_blocking(move || -> Result<_> {
            let mut locked = home.lock();
            ensure!(!locked.resources_fenced, "reopen Home after K3 failure");
            let effect = locked.effect(auth.borrowed(), &previous.effect_id)?;
            if effect.charged.is_some() {
                return Ok((effect, None));
            }
            let mut running = Running {
                home: home.clone(),
                runtime: Handle::current(),
                attempt: locked.writer.start_attempt(&previous)?,
                auth,
                finished: false,
            };
            let claim = locked
                .writer
                .mark_may_have_sent(&running.attempt)
                .and_then(|()| locked.effect(running.auth.borrowed(), &previous.effect_id));
            if claim.is_err() {
                mark_lost(&mut locked, &running.attempt);
                running.finished = true;
            }
            Ok((claim?, Some(running)))
        })
        .await??;
        let Some(running) = running else {
            return Ok(claimed);
        };
        CrashPoint::BeforeSend.hit();
        let response = send(claimed).await;
        CrashPoint::AfterSend.hit();
        spawn_blocking(move || running.finish(response)).await?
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
