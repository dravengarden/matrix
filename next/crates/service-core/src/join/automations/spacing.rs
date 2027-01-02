use super::*;
use account_authority::{Reason, Refusal};
use clock::Instant;
pub(in crate::join) use cron::wait::StartWait;

impl Joined {
    pub(in crate::join) fn observe_automation_wait(&self, s: &str, refusal: Option<&Refusal>) {
        if !self.offers.automations
            || !s.starts_with("n-auto-")
            || !self.automation_session(s).unwrap_or(false)
        {
            return;
        }
        let waiting =
            refusal.is_some_and(|r| matches!(r.why, Reason::Pace | Reason::SessionsAtOnce));
        let mut rt = self.runtime.lock().unwrap();
        if waiting || rt.automation_wait.contains_key(s) {
            let delay = rt.automation_wait.entry(s.into()).or_default();
            delay.observe(Instant::now(), waiting);
            delay.pacing = refusal.is_some_and(|r| matches!(r.why, Reason::Pace));
        }
    }

    pub(super) fn automation_wait_ms(&self, s: &str) -> u64 {
        self.runtime
            .lock()
            .unwrap()
            .automation_wait
            .get(s)
            .map_or(0, |delay| delay.elapsed(Instant::now()).as_millis() as u64)
    }
}
