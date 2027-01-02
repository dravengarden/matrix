//! Timers with the names and rules of `tokio::time`.
use crate::Instant;
use std::{
    fmt,
    future::{Future, IntoFuture, poll_fn},
    pin::Pin,
    task::{Context, Poll, ready},
    time::Duration,
};
pub use tokio::time::MissedTickBehavior;

/// A limit beyond the life of any program.
const NEVER: Duration = Duration::from_secs(30 * 365 * 24 * 3600);

fn after(duration: Duration) -> Instant {
    let now = Instant::now();
    now.checked_add(duration).unwrap_or_else(|| now + NEVER)
}

#[derive(Debug)]
pub struct Sleep {
    at: Instant,
    /// Made at the first poll, so it belongs to the runtime that waits.
    real: Option<Pin<Box<tokio::time::Sleep>>>,
    #[cfg(feature = "simulated")]
    place: Option<crate::sim::Place>,
}

impl Sleep {
    pub fn deadline(&self) -> Instant {
        self.at
    }
    pub fn is_elapsed(&self) -> bool {
        self.at <= Instant::now()
    }
    pub fn reset(mut self: Pin<&mut Self>, at: Instant) {
        self.at = at;
        if let Some(real) = &mut self.real {
            real.as_mut().reset(at.0.into());
        }
    }
}

impl Future for Sleep {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = &mut *self;
        #[cfg(feature = "simulated")]
        if let Some(place) = &mut this.place {
            return place.poll(this.at.0, cx.waker());
        }
        let at = this.at.0.into();
        this.real
            .get_or_insert_with(|| Box::pin(tokio::time::sleep_until(at)))
            .as_mut()
            .poll(cx)
    }
}

pub fn sleep(duration: Duration) -> Sleep {
    sleep_until(after(duration))
}

pub fn sleep_until(at: Instant) -> Sleep {
    Sleep {
        at,
        real: None,
        #[cfg(feature = "simulated")]
        place: crate::sim::current().map(crate::sim::Place::new),
    }
}

/// The time was over before the work.
#[derive(Debug, PartialEq, Eq)]
pub struct Elapsed(());

impl fmt::Display for Elapsed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        "deadline has elapsed".fmt(f)
    }
}
impl std::error::Error for Elapsed {}
impl From<Elapsed> for std::io::Error {
    fn from(_: Elapsed) -> Self {
        std::io::ErrorKind::TimedOut.into()
    }
}

pub fn timeout<F: IntoFuture>(
    limit: Duration,
    work: F,
) -> impl Future<Output = Result<F::Output, Elapsed>> {
    timeout_at(after(limit), work)
}

pub fn timeout_at<F: IntoFuture>(
    at: Instant,
    work: F,
) -> impl Future<Output = Result<F::Output, Elapsed>> {
    let work = work.into_future();
    async move {
        let end = tokio::task::unconstrained(sleep_until(at));
        tokio::select! {
            biased;
            done = work => Ok(done),
            () = end => Err(Elapsed(())),
        }
    }
}

/// A beat. The first one is at once.
#[derive(Debug)]
pub struct Interval {
    next: Pin<Box<Sleep>>,
    period: Duration,
    missed: MissedTickBehavior,
}

pub fn interval(period: Duration) -> Interval {
    interval_at(Instant::now(), period)
}

pub fn interval_at(start: Instant, period: Duration) -> Interval {
    assert!(!period.is_zero(), "a beat needs a period");
    Interval {
        next: Box::pin(sleep_until(start)),
        period,
        missed: MissedTickBehavior::default(),
    }
}

impl Interval {
    pub fn set_missed_tick_behavior(&mut self, behavior: MissedTickBehavior) {
        self.missed = behavior;
    }
    pub async fn tick(&mut self) -> Instant {
        poll_fn(|cx| self.poll_tick(cx)).await
    }
    pub fn poll_tick(&mut self, cx: &mut Context<'_>) -> Poll<Instant> {
        ready!(self.next.as_mut().poll(cx));
        let due = self.next.deadline();
        let now = Instant::now();
        // As in Tokio, which also allows for the grain of its timer.
        let next = if now > due + Duration::from_millis(5) {
            match self.missed {
                MissedTickBehavior::Burst => due + self.period,
                MissedTickBehavior::Delay => now + self.period,
                MissedTickBehavior::Skip => {
                    let late = (now - due).as_nanos() % self.period.as_nanos();
                    now + self.period - Duration::from_nanos(late as u64)
                }
            }
        } else {
            due + self.period
        };
        self.next.as_mut().reset(next);
        Poll::Ready(due)
    }
}
