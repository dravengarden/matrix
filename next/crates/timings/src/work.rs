//! What one request costs, also in the tasks it starts.
use crate::Clock;
use clock::Instant;
use std::{
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    task::{Context, Poll},
};

/// Nanoseconds.
#[derive(Default)]
pub(crate) struct Work {
    /// Waiting for the database, which one caller holds at a time.
    pub wait: AtomicU64,
    pub held: AtomicU64,
    /// Computing. On the one thread that serves everybody, others wait.
    pub busy: AtomicU64,
    /// Blocking work that waited for a thread.
    pub pool: AtomicU64,
}

tokio::task_local! {
    static CURRENT: (Arc<Work>, Clock);
}

impl Work {
    fn during<T>(&self, clock: Clock, run: impl FnOnce() -> T) -> T {
        let (start, before) = (Instant::now(), clock());
        let value = run();
        let after = clock();
        self.wait
            .fetch_add((after.0 - before.0).as_nanos() as u64, Relaxed);
        self.held
            .fetch_add((after.1 - before.1).as_nanos() as u64, Relaxed);
        self.busy
            .fetch_add(start.elapsed().as_nanos() as u64, Relaxed);
        value
    }
}

struct Measured<F> {
    work: Arc<Work>,
    clock: Clock,
    inner: Pin<Box<F>>,
}

impl<F: Future> Future for Measured<F> {
    type Output = F::Output;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let (work, clock) = (self.work.clone(), self.clock);
        work.during(clock, || self.inner.as_mut().poll(cx))
    }
}

pub(crate) fn measured<F: Future>(
    work: Arc<Work>,
    clock: Clock,
    inner: F,
) -> impl Future<Output = F::Output> {
    let scope = (work.clone(), clock);
    Measured {
        work,
        clock,
        inner: Box::pin(CURRENT.scope(scope, inner)),
    }
}

/// For a task that a request starts and awaits: count its work to the request.
pub fn carry<F: Future>(inner: F) -> impl Future<Output = F::Output> {
    let current = CURRENT.try_with(Clone::clone).ok();
    let trace = crate::runtime::current_trace();
    async move {
        match current {
            Some((work, clock)) => {
                crate::runtime::TRACE
                    .scope(trace, measured(work, clock, inner))
                    .await
            }
            None => inner.await,
        }
    }
}

/// The same for blocking work, which can also wait for a thread.
pub fn carry_call<T>(run: impl FnOnce() -> T) -> impl FnOnce() -> T {
    let current = CURRENT.try_with(Clone::clone).ok();
    let trace = crate::runtime::current_trace();
    let asked = Instant::now();
    move || match current {
        Some((work, clock)) => {
            work.pool
                .fetch_add(asked.elapsed().as_nanos() as u64, Relaxed);
            crate::runtime::TRACE.sync_scope(trace, || work.during(clock, run))
        }
        None => run(),
    }
}
