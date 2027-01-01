//! The vault is the sole launch authority. Only the live transition from
//! preparing to claimed sends Start. Reopening a claim can only read a file.
use super::*;
use account_vault::{Phase, Renewal};
use std::sync::atomic::AtomicU64;
const DAY: u64 = 86_400_000;
#[derive(Default)]
pub(super) struct Coordinator {
    enabled: bool,
    sleep: Arc<AtomicBool>,
    next: AtomicU64,
    votes: Mutex<BTreeSet<String>>,
}
fn id(op: &Renewal, phase: &str) -> String {
    format!("idle-{}-{phase}", op.operation)
}
fn allowed(route: &Route) -> bool {
    authority_state(route).is_ok_and(|s| {
        s.owner == ac::Owner::New
            && s.admitted == Some(true)
            && s.holds.is_empty()
            && !s.brake_unseen
            && !s.looping
    })
}
impl Login {
    pub(in crate::host) fn idle_ready(&self, r: &Route) -> bool {
        allowed(r) && self.delivered_replica().is_some() && !self.exchanging()
    }
}
impl Shared {
    pub(in crate::host) fn enable_idle(&mut self, on: bool) {
        self.idle.enabled = on && self.binding.provider == "codex";
    }
    pub(in crate::host) fn sleep_flag(&self) -> Option<Arc<AtomicBool>> {
        self.idle.enabled.then(|| self.idle.sleep.clone())
    }
    pub(in crate::host) fn request_sleep(&self, yes: bool) {
        self.idle.sleep.store(yes, Ordering::Release);
    }
    pub(in crate::host) fn all_places(&self, count: usize) -> bool {
        count == self.places.len() && count > 0
    }
    pub(in crate::host) fn place(&self, machine: &str) -> bool {
        self.places.contains(machine)
    }
    fn op(&self) -> Option<Renewal> {
        if self.binding.provider != "codex" {
            return None;
        }
        self.vault.as_ref()?.renewal()
    }
    pub(in crate::host) fn frozen(&self) -> bool {
        self.binding.provider == "codex" && self.op().is_some()
    }
    pub(in crate::host) fn blocked(&self) -> bool {
        self.frozen()
            || (self.idle.enabled && self.status().is_none_or(|s| s.state == State::Expired))
    }
    pub(in crate::host) fn blocks_work(&self, action: &machine_link::Action) -> bool {
        matches!(
            action,
            machine_link::Action::Start | machine_link::Action::Prompt(_)
        ) && self.blocked()
    }
    // Called under sign_in_gate. Never wait for a disconnected participant
    // when no launch command could have been issued.
    pub(super) fn withdraw_preparation(&self) -> Result<()> {
        if let Some(op) = self.op()
            && matches!(op.phase, Phase::Preparing | Phase::Releasing)
        {
            self.vault()?.abort_preparation(&op)?;
            self.idle.next.store(now() + 60_000, Ordering::Relaxed);
            self.changed.notify_one();
        }
        Ok(())
    }
    pub(in crate::host) fn renewal_message(&self) -> Option<&'static str> {
        if self.binding.provider != "codex" {
            return None;
        }
        if let Some(op) = self.op() {
            return Some(
                if op.phase == Phase::Uncertain
                    || (op.phase == Phase::Claimed && now().saturating_sub(op.since_ms) > 120_000)
                {
                    "Codex refresh unconfirmed. Sign in again."
                } else {
                    "Updating the shared Codex sign-in. New work will wait."
                },
            );
        }
        if !self.idle.enabled {
            return None;
        }
        if self.status()?.state == State::Expired {
            return Some("Codex refused the shared sign-in. Sign in again.");
        }
        (self.vault.as_ref()?.expiry_ms()?<=now()+DAY).then_some("Codex sign-in expires within a day. Leave all Machines connected and finish work to allow renewal.")
    }
    pub(in crate::host) fn idle_due(&self) -> bool {
        self.idle.enabled
            && now() >= self.idle.next.load(Ordering::Relaxed)
            && !self.frozen()
            && self
                .vault
                .as_ref()
                .and_then(|v| v.expiry_ms())
                .is_some_and(|e| e <= now() + 3 * DAY && e > now() + 300_000)
    }
    pub(in crate::host) fn prepare_idle(&self) -> Result<()> {
        let _gate = self.sign_in_gate.lock().unwrap();
        if !self.idle_due() || self.sign_ins.read(None)?.is_some_and(|r| r.open()) {
            return Ok(());
        }
        let vault = self.vault()?;
        if !vault.unwiped("codex", &self.places).is_empty() {
            return Ok(());
        }
        self.idle.votes.lock().unwrap().clear();
        vault.reserve_idle(
            &self.binding.machine,
            self.status().context("no account")?.generation,
        )?;
        Ok(())
    }
    pub(in crate::host) fn idle_tick(&self, ready: bool) {
        if !self.frozen() {
            return;
        }
        let _gate = self.sign_in_gate.lock().unwrap();
        let Some(op) = self.op() else { return };
        if !ready
            || !self.idle.enabled
            || now().saturating_sub(op.since_ms) > 30_000
            || op.phase == Phase::Releasing
        {
            let _ = self.withdraw_preparation();
        }
    }
    pub(super) fn idle_reply(
        &self,
        machine: &str,
        request: &str,
        accepted: bool,
        detail: Option<&str>,
    ) -> Result<()> {
        let _gate = self.sign_in_gate.lock().unwrap();
        let Some(op) = self.op() else { return Ok(()) };
        if !self.place(machine) {
            return Ok(());
        }
        let mut votes = self.idle.votes.lock().unwrap();
        match op.phase {
            Phase::Preparing if request == id(&op, "prepare") => {
                if accepted {
                    votes.insert(machine.into());
                } else {
                    votes.clear();
                    self.withdraw_preparation()?;
                }
            }
            Phase::Claimed | Phase::Uncertain
                if machine == op.machine
                    && request == id(&op, "collect")
                    && accepted
                    && detail == Some("idle-unused") =>
            {
                self.vault()?.confirmed_unused(&op)?;
                self.idle.next.store(now() + 60_000, Ordering::Relaxed);
            }
            Phase::Claimed if request == id(&op, "start") && machine == op.machine && !accepted => {
                self.vault()?.transition(&op, Some(Phase::Uncertain))?;
            }
            _ => return Ok(()),
        }
        self.changed.notify_one();
        Ok(())
    }
    pub(super) fn idle_send(&self, machine: &str, route: &Route, send: &SendFrame) -> Result<()> {
        let _gate = self.sign_in_gate.lock().unwrap();
        let Some(op) = self.op() else { return Ok(()) };
        let phase = match op.phase {
            Phase::Preparing => {
                let mut votes = self.idle.votes.lock().unwrap();
                if !self.idle.enabled
                    || !allowed(route)
                    || now() > op.since_ms + 30_000
                    || !self.place(&op.machine)
                    || !self.vault()?.unwiped("codex", &self.places).is_empty()
                {
                    votes.clear();
                    self.withdraw_preparation()?;
                    return Ok(());
                }
                if !votes.contains(machine) {
                    "prepare"
                } else if *votes == self.places && op.machine == machine {
                    self.vault()?.transition(&op, Some(Phase::Claimed))?;
                    votes.clear();
                    "start"
                } else {
                    return Ok(());
                }
            }
            Phase::Claimed | Phase::Uncertain if op.machine == machine => "collect",

            _ => return Ok(()),
        };
        send(Out::IdleRenewal {
            request_id: id(&op, phase),
            account_id: self.account.clone(),
            generation: op.generation,
            operation: op.operation,
            phase: phase.into(),
            expires_ms: now() + 15_000,
        });
        Ok(())
    }
    pub(super) fn store_renewal(
        &self,
        machine: &str,
        request: &str,
        generation: Option<u64>,
        bundle: &Bundle,
    ) -> Result<bool> {
        let Some(op) = self.op() else {
            return Ok(self.binding.provider == "codex" && request.starts_with("idle-"));
        };
        ensure!(
            machine == op.machine
                && request == id(&op, "result")
                && generation == Some(op.generation),
            "unexpected refresh during renewal"
        );
        self.vault()?.settle_idle(&self.contract, bundle, &op)?;
        self.deliver_again(machine);
        Ok(true)
    }
}

#[cfg(test)]
impl Shared {
    pub(in crate::host) fn recover_test(&self, raw: &str) -> Result<()> {
        let candidate = offer(raw, &self.contract.method).unwrap();
        self.vault()?
            .commit(&self.contract, &candidate.bundle, Some(2), 0)?;
        Ok(())
    }
}
