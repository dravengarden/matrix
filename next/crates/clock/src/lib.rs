//! The one clock of every program here: wall time, elapsed time and timers.
//!
//! A program is handed its clock at the start (`Clock::enter`), and everything
//! that runs on its threads asks that one. Without one it is the real clock.
//! A test hands in a simulated one (`sim::run`). It stands still until the test
//! moves it. Then the timers fire one by one, in order, and the program comes to
//! rest after each, so each run of a test is the same.
//!
//! Product code reads no other clock. Clippy refuses it, see `next/clippy.toml`.
#![allow(clippy::disallowed_methods)]

#[cfg(all(feature = "simulated", not(debug_assertions)))]
compile_error!("a released program has the real clock only");

#[cfg(feature = "simulated")]
pub mod sim;
mod timer;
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

/// The clock of a program. A new thread gets it from the one that starts it.
#[derive(Clone, Debug, Default)]
pub struct Clock {
    #[cfg(feature = "simulated")]
    sim: Option<sim::Sim>,
}

/// Until this is dropped, its thread has the clock that it was handed.
#[must_use]
pub struct Entered {
    #[cfg(feature = "simulated")]
    before: Option<sim::Sim>,
    thread: std::marker::PhantomData<*const ()>,
}

impl Clock {
    /// The clock of this thread.
    pub fn current() -> Self {
        Self {
            #[cfg(feature = "simulated")]
            sim: sim::current(),
        }
    }
    /// Only for the ports beside this one. Product code never asks.
    pub fn is_simulated(&self) -> bool {
        #[cfg(feature = "simulated")]
        return self.sim.is_some();
        #[cfg(not(feature = "simulated"))]
        false
    }
    pub fn enter(&self) -> Entered {
        Entered {
            #[cfg(feature = "simulated")]
            before: sim::replace(self.sim.clone()),
            thread: std::marker::PhantomData,
        }
    }
    /// Work beside the runtime, such as a job on a thread of its own. While one
    /// of these lives, the program is not at rest. Its owner first hands over
    /// the result, and then drops this.
    pub fn busy(&self) -> Busy {
        Busy {
            #[cfg(feature = "simulated")]
            sim: self.sim.clone().inspect(sim::Sim::begin),
        }
    }
}

impl Drop for Entered {
    fn drop(&mut self) {
        #[cfg(feature = "simulated")]
        sim::replace(self.before.take());
    }
}

#[must_use]
#[derive(Debug)]
pub struct Busy {
    #[cfg(feature = "simulated")]
    sim: Option<sim::Sim>,
}
impl Drop for Busy {
    fn drop(&mut self) {
        #[cfg(feature = "simulated")]
        if let Some(sim) = &self.sim {
            sim.end();
        }
    }
}

/// The time of day.
pub fn wall() -> SystemTime {
    #[cfg(feature = "simulated")]
    if let Some(now) = sim::wall() {
        return now;
    }
    SystemTime::now()
}

/// A moment of this process, like that of `std` and `tokio`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Instant(std::time::Instant);

impl Instant {
    pub fn now() -> Self {
        #[cfg(feature = "simulated")]
        if let Some(now) = sim::now() {
            return Self(now);
        }
        // That of Tokio also follows a runtime that a test has paused.
        Self(tokio::time::Instant::now().into_std())
    }
    /// For a library that is handed this clock, and only compares.
    pub fn from_std(moment: std::time::Instant) -> Self {
        Self(moment)
    }
    pub fn into_std(self) -> std::time::Instant {
        self.0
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
    #[cfg(feature = "simulated")]
    if let Some(sim) = sim::current() {
        return sim.block(duration);
    }
    std::thread::sleep(duration);
}

/// Waits on this thread for a message.
pub fn recv_timeout<T>(from: &Receiver<T>, limit: Duration) -> Result<T, RecvTimeoutError> {
    #[cfg(feature = "simulated")]
    if let Some(now) = sim::now() {
        let end = now.checked_add(limit);
        loop {
            // The sender does not wake the clock, nor the clock the sender.
            match from.recv_timeout(Duration::from_millis(1)) {
                Err(RecvTimeoutError::Timeout) if end.is_none_or(|end| sim::now() < Some(end)) => {}
                other => return other,
            }
        }
    }
    from.recv_timeout(limit)
}

/// Waits for a notice. It can return early, so the caller looks again.
pub fn wait<'a, T>(on: &Condvar, guard: MutexGuard<'a, T>, limit: Duration) -> MutexGuard<'a, T> {
    #[cfg(feature = "simulated")]
    let limit = if sim::now().is_some() {
        Duration::from_millis(1)
    } else {
        limit
    };
    on.wait_timeout(guard, limit)
        .unwrap_or_else(PoisonError::into_inner)
        .0
}

#[cfg(test)]
mod tests;
