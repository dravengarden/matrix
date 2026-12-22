//! K2 is a trusted local scheduler boundary. Packs have no attempt, evidence
//! or settlement capability. The Provider must verify proofs before submission.
use super::{ActorRuntimeHost, CrashPoint, admission::RevokedDevices, envelope::amount};
use crate::actor_ledger::{
    Attempt, Authority, Effect, EffectClass, EffectOutcome, HomeWriter, Ledger, LedgerReads,
    WriteClass,
};
use anyhow::{Result, ensure};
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

#[derive(Clone)]
struct DispatchAuthority {
    scope: String,
    device: String,
    generation: i64,
}

impl DispatchAuthority {
    fn of(auth: Authority<'_>) -> Self {
        Self {
            scope: auth.owner_scope.into(),
            device: auth.device.into(),
            generation: auth.generation,
        }
    }

    /// The effect, if this device may still see it.
    fn effect(&self, db: &impl LedgerReads, revoked: &RevokedDevices, id: &str) -> Result<Effect> {
        revoked.check(self.borrowed())?;
        db.effect(self.borrowed(), id)
    }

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
    ledger: Ledger,
    revoked: RevokedDevices,
    runtime: Handle,
    attempt: Attempt,
    auth: DispatchAuthority,
    finished: bool,
}

fn mark_lost(ledger: &Ledger, attempt: &Attempt) {
    let attempt = attempt.clone();
    let lost = ledger.write(WriteClass::Control, move |home| home.worker_lost(&attempt));
    if let Err(error) = lost {
        tracing::warn!(%error, "could not mark lost effect worker");
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if !self.finished {
            // Cancellation can drop a send future on a Tokio worker.
            let ledger = self.ledger.clone();
            let attempt = self.attempt.clone();
            self.runtime
                .spawn_blocking(move || mark_lost(&ledger, &attempt));
        }
    }
}

impl Running {
    fn finish(mut self, response: Result<Sent>) -> Result<Effect> {
        let settled = response.and_then(|sent| {
            amount(sent.receipt.actual_minor)?;
            CrashPoint::BeforeSettle.hit();
            let attempt = self.attempt.clone();
            let (auth, revoked) = (self.auth.clone(), self.revoked.clone());
            self.ledger.write(WriteClass::Control, move |home| {
                settle(home, &attempt, &sent)?;
                // The receipt stands even if this caller may not see it.
                Ok(auth.effect(home, &revoked, &attempt.effect_id))
            })
        });
        self.finished = true;
        match settled {
            Err(error) => {
                // Normal failures must be durable before callers can reconcile.
                mark_lost(&self.ledger, &self.attempt);
                Err(error)
            }
            Ok(effect) => {
                CrashPoint::AfterSettle.hit();
                effect
            }
        }
    }
}

fn settle(home: &mut HomeWriter, attempt: &Attempt, sent: &Sent) -> Result<()> {
    let (outcome, charge) = (sent.receipt.outcome, sent.receipt.actual_minor);
    match &sent.report {
        None => home.complete(attempt, outcome, charge),
        Some(report) => home.complete_with_report(attempt, outcome, charge, report),
    }
}

impl<B, E> ActorRuntimeHost<B, E> {
    pub fn effect(&self, auth: Authority<'_>, id: &str) -> Result<Effect> {
        self.revoked.check(auth)?;
        self.ledger.read(|db| db.effect(auth, id))
    }

    /// Project the SDK settlement from durable accounting, including after
    /// reopening. An unsettled hold has no settlement, even at zero cost.
    pub fn settlement(&self, auth: Authority<'_>, id: &str) -> Result<Option<BudgetSettlement>> {
        let Some(actual_minor) = self.effect(auth, id)?.charged else {
            return Ok(None);
        };
        let reserved_minor: i64 = self.ledger.read(|db| {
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
        let (ledger, revoked) = (self.ledger.clone(), self.revoked.clone());
        let (auth, previous) = (DispatchAuthority::of(auth), previous.clone());
        let (claimed, running) = spawn_blocking(move || -> Result<_> {
            let (seen, floors) = (auth.clone(), revoked.clone());
            // The new attempt and its MayHaveSent are one commit. The caller
            // may send as soon as that is durable, and never before.
            let (effect, attempt) = ledger.write(WriteClass::Control, move |home| {
                let effect = seen.effect(home, &floors, &previous.effect_id)?;
                if effect.charged.is_some() {
                    return Ok((effect, None));
                }
                let attempt = home.start_attempt(&previous)?;
                home.mark_may_have_sent(&attempt)?;
                let effect = seen.effect(home, &floors, &previous.effect_id)?;
                Ok((effect, Some(attempt)))
            })?;
            let running = attempt.map(|attempt| Running {
                ledger,
                revoked,
                runtime: Handle::current(),
                attempt,
                auth,
                finished: false,
            });
            Ok((effect, running))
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
        self.settle_with(attempt, HomeWriter::cancel_never_sent)
    }

    pub fn worker_lost(&self, attempt: &Attempt) -> Result<()> {
        self.settle_with(attempt, HomeWriter::worker_lost)
    }

    fn settle_with(
        &self,
        attempt: &Attempt,
        write: impl FnOnce(&mut HomeWriter, &Attempt) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        let attempt = attempt.clone();
        self.ledger
            .write(WriteClass::Control, move |home| write(home, &attempt))
    }

    pub fn reconcile_retry(
        &self,
        auth: Authority<'_>,
        attempt: &Attempt,
        proof: RetryProof,
    ) -> Result<()> {
        let (auth, revoked) = (DispatchAuthority::of(auth), self.revoked.clone());
        self.settle_with(attempt, move |home, attempt| {
            let effect = auth.effect(home, &revoked, &attempt.effect_id)?;
            ensure!(
                matches!(
                    (effect.class, proof),
                    (EffectClass::Idempotent, RetryProof::Idempotent)
                        | (EffectClass::Authoritative, RetryProof::NotApplied)
                ),
                "incompatible retry proof"
            );
            home.reconcile_retry(attempt)
        })
    }

    pub fn reconcile_receipt(&self, attempt: &Attempt, receipt: DispatchReceipt) -> Result<()> {
        amount(receipt.actual_minor)?;
        self.settle_with(attempt, move |home, attempt| {
            home.reconcile_receipt(attempt, receipt.outcome, receipt.actual_minor)
        })
    }

    pub fn settle_with_evidence(
        &self,
        attempt: &Attempt,
        receipt: DispatchReceipt,
        evidence_ref: &str,
    ) -> Result<()> {
        amount(receipt.actual_minor)?;
        let evidence = evidence_ref.to_owned();
        self.settle_with(attempt, move |home, attempt| {
            home.settle_with_evidence(attempt, receipt.outcome, receipt.actual_minor, &evidence)
        })
    }
}
