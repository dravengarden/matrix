//! The one clock of every program here: wall time, elapsed time and timers.
//! It is the real one, until a test takes it into its hand (`by_hand`). Then it
//! stands still until the test moves it, for all threads and timers together.
//! Product code reads no other clock. Clippy refuses it, see `next/clippy.toml`.
#![allow(clippy::disallowed_methods, clippy::disallowed_types)]

#[cfg(all(feature = "by-hand", not(debug_assertions)))]
compile_error!("a released program has the real clock only");

#[cfg(feature = "by-hand")]
mod hand;
mod timer;
#[cfg(feature = "by-hand")]
pub use hand::{advance, by_hand, next_timer};
pub use timer::{
    Elapsed, Interval, MissedTickBehavior, Sleep, interval, interval_at, sleep, sleep_until,
    timeout, timeout_at,
};

use std::{
    ops::{Add, AddAssign, Sub, SubAssign},
    sync::{
        Condvar, MutexGuard, PoisonError,
        mpsc::{Receiver, RecvTimeoutError},
    },
    time::{Duration, SystemTime},
};

/// The time of day.
pub fn wall() -> SystemTime {
    #[cfg(feature = "by-hand")]
    if let Some(now) = hand::wall() {
        return now;
    }
    SystemTime::now()
}

/// A moment of this process, like that of `std` and `tokio`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Instant(std::time::Instant);

impl Instant {
    pub fn now() -> Self {
        #[cfg(feature = "by-hand")]
        if let Some(now) = hand::now() {
            return Self(now);
        }
        // That of Tokio also follows a runtime that a test has paused.
        Self(tokio::time::Instant::now().into_std())
    }
    pub fn elapsed(&self) -> Duration {
        Self::now().duration_since(*self)
    }
    /// Zero, if the other one is later.
    pub fn duration_since(&self, earlier: Self) -> Duration {
        self.0.saturating_duration_since(earlier.0)
    }
    pub fn saturating_duration_since(&self, earlier: Self) -> Duration {
        self.duration_since(earlier)
    }
    pub fn checked_duration_since(&self, earlier: Self) -> Option<Duration> {
        self.0.checked_duration_since(earlier.0)
    }
    pub fn checked_add(&self, duration: Duration) -> Option<Self> {
        self.0.checked_add(duration).map(Self)
    }
    pub fn checked_sub(&self, duration: Duration) -> Option<Self> {
        self.0.checked_sub(duration).map(Self)
    }
}

impl Add<Duration> for Instant {
    type Output = Self;
    fn add(self, duration: Duration) -> Self {
        Self(self.0 + duration)
    }
}
impl AddAssign<Duration> for Instant {
    fn add_assign(&mut self, duration: Duration) {
        self.0 += duration;
    }
}
impl Sub<Duration> for Instant {
    type Output = Self;
    fn sub(self, duration: Duration) -> Self {
        Self(self.0 - duration)
    }
}
impl SubAssign<Duration> for Instant {
    fn sub_assign(&mut self, duration: Duration) {
        self.0 -= duration;
    }
}
impl Sub for Instant {
    type Output = Duration;
    fn sub(self, earlier: Self) -> Duration {
        self.duration_since(earlier)
    }
}

/// Keeps this thread, never one that serves the network.
pub fn block(duration: Duration) {
    #[cfg(feature = "by-hand")]
    if hand::block(duration) {
        return;
    }
    std::thread::sleep(duration);
}

/// Waits on this thread for a message.
pub fn recv_timeout<T>(from: &Receiver<T>, limit: Duration) -> Result<T, RecvTimeoutError> {
    #[cfg(feature = "by-hand")]
    if let Some(now) = hand::now() {
        let end = now.checked_add(limit);
        loop {
            // The sender does not wake the clock, nor the clock the sender.
            match from.recv_timeout(Duration::from_millis(1)) {
                Err(RecvTimeoutError::Timeout) if end.is_none_or(|end| hand::now() < Some(end)) => {
                }
                other => return other,
            }
        }
    }
    from.recv_timeout(limit)
}

/// Waits for a notice. It can return early, so the caller looks again.
pub fn wait<'a, T>(on: &Condvar, guard: MutexGuard<'a, T>, limit: Duration) -> MutexGuard<'a, T> {
    #[cfg(feature = "by-hand")]
    let limit = if hand::now().is_some() {
        Duration::from_millis(1)
    } else {
        limit
    };
    on.wait_timeout(guard, limit)
        .unwrap_or_else(PoisonError::into_inner)
        .0
}

/// A program calls this first. In a test build, a test that names a socket in
/// `CLOCK_LINE` takes the clock of this process: each line it writes there
/// moves the clock by that many milliseconds, and is answered when that is done.
pub fn start() {
    #[cfg(feature = "by-hand")]
    hand::line();
}

#[cfg(all(test, feature = "by-hand"))]
mod tests;
