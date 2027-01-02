//! One local monotonic deadline per socket. The timer also runs while the
//! caller is blocked reading a silent socket, outside any async runtime.
use super::{Error, Inner, Ledger, Link, Phase};
use clock::Instant;
use std::{
    sync::{
        Arc,
        mpsc::{self, RecvTimeoutError, TrySendError},
    },
    time::Duration,
};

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
        if let Some(tx) = &i.alarm {
            return match tx.try_send(()) {
                Ok(()) | Err(TrySendError::Full(())) => Ok(()),
                Err(TrySendError::Disconnected(())) => Err(Error::Closed),
            };
        }
        // The weak reference and channel let the timer exit with its link.
        // No task is created per heartbeat or reconnect.
        let weak = Arc::downgrade(&self.0);
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("machine-idle".into())
            .spawn(move || {
                loop {
                    let remaining = {
                        let Some(state) = weak.upgrade() else { return };
                        let Ok(next) = state.with(|inner| Ok(inner.remaining())) else {
                            // A recovery failure still retires the socket.
                            if state.inner.is_poisoned() || state.waiter.is_poisoned() {
                                return;
                            }
                            continue;
                        };
                        next
                    };
                    match remaining {
                        Some(wait) => {
                            if clock::recv_timeout(&rx, wait) == Err(RecvTimeoutError::Disconnected)
                            {
                                return;
                            }
                        }
                        None => {
                            if rx.recv().is_err() {
                                return;
                            }
                        }
                    }
                }
            })
            .map_err(|_| Error::Closed)?;
        i.alarm = Some(tx);
        Ok(())
    }
}
