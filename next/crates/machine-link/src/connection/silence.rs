//! One local monotonic deadline per socket. The timer also runs while the
//! caller is blocked reading a silent socket, outside any async runtime.
use super::{Error, Inner, Ledger, Link, Phase};
use clock::Instant;
use std::{sync::Arc, time::Duration};
use tasks::Next;

const SILENCE: Duration = Duration::from_secs(30);

impl<L: Ledger> Inner<L> {
    pub(super) fn silent(&self, now: Instant) -> bool {
        self.phase != Phase::Closed && now.saturating_duration_since(self.last_frame) >= SILENCE
    }
    pub(super) fn expire(&mut self) -> Result<(), Error> {
        let now = (self.clock)();
        if self
            .candidate
            .as_ref()
            .is_some_and(|c| now.saturating_duration_since(c.created) >= SILENCE)
        {
            self.candidate = None;
        }
        if self.silent(now) {
            self.close()?;
        }
        Ok(())
    }
    fn remaining(&self) -> Option<Duration> {
        let now = (self.clock)();
        let active = (self.phase != Phase::Closed).then_some(self.last_frame);
        active
            .into_iter()
            .chain(self.candidate.as_ref().map(|c| c.created))
            .min()
            .map(|last| SILENCE.saturating_sub(now.saturating_duration_since(last)))
    }
}

impl<L: Ledger> Link<L> {
    /// Drive the same deadline synchronously after advancing a test clock.
    pub fn check_silence(&self) -> Result<(), Error> {
        self.with(|_| Ok(()))
    }

    pub(super) fn arm(&self, i: &mut Inner<L>) -> Result<(), Error>
    where
        L: 'static,
    {
        if let Some(alarm) = &i.alarm {
            return alarm.ring().map_err(|_| Error::Closed);
        }
        // The weak reference and the signal let the watch end with its link.
        // No task is created per heartbeat or reconnect.
        let weak = Arc::downgrade(&self.0);
        let now = Next::After(Duration::ZERO);
        let alarm = tasks::watch("machine-idle", now, move || {
            let Some(state) = weak.upgrade() else {
                return Next::Never;
            };
            match state.with(|inner| Ok(inner.remaining())) {
                Ok(Some(wait)) => Next::After(wait),
                Ok(None) => Next::Ring,
                // A recovery failure still retires the socket.
                Err(_) if state.inner.is_poisoned() || state.waiter.is_poisoned() => Next::Never,
                Err(_) => now,
            }
        })
        .map_err(|_| Error::Closed)?;
        i.alarm = Some(alarm);
        Ok(())
    }
}
