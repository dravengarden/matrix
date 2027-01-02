//! Where a program starts work beside the one it is doing: tasks, blocking jobs
//! and threads. In a simulated program (`run`) all of it happens on one thread,
//! in the order in which it was started, so each run of a test is the same.
//! Product code starts work nowhere else, see `next/clippy.toml`.
#![allow(clippy::disallowed_methods)]

#[cfg(feature = "simulated")]
mod group;
mod watch;
#[cfg(feature = "simulated")]
pub use group::Group;
pub use watch::{Ended, Next, Signal, watch};

use std::{future::Future, io, thread};
use tokio::{runtime::Handle, task::JoinHandle};

/// A task of the runtime.
pub fn spawn<F>(work: F) -> JoinHandle<F::Output>
where
    F: Future<Output: Send> + Send + 'static,
{
    Runtime::current().spawn(work)
}

/// Where the present task runs, for work that another thread starts later.
#[derive(Clone, Debug)]
pub struct Runtime {
    handle: Handle,
    #[cfg(feature = "simulated")]
    group: Option<Group>,
}

impl Runtime {
    pub fn current() -> Self {
        Self::of(Handle::current())
    }
    /// None on a thread without a runtime.
    pub fn try_current() -> Option<Self> {
        Handle::try_current().ok().map(Self::of)
    }
    fn of(handle: Handle) -> Self {
        Self {
            handle,
            #[cfg(feature = "simulated")]
            group: Group::current(),
        }
    }
    pub fn spawn<F>(&self, work: F) -> JoinHandle<F::Output>
    where
        F: Future<Output: Send> + Send + 'static,
    {
        #[cfg(feature = "simulated")]
        if let Some(group) = &self.group {
            let _entered = self.handle.enter();
            return group.spawn(work);
        }
        self.handle.spawn(work)
    }
}

/// A job that may keep its thread: files and the ledger. It waits for no task.
pub fn blocking<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static) -> JoinHandle<T> {
    if clock::Clock::current().is_simulated() {
        // No task runs beside it, as if each job were done at once.
        return spawn(async move { job() });
    }
    tokio::task::spawn_blocking(job)
}

/// A thread of its own, with the clock and the IDs of the program.
pub fn thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> thread::JoinHandle<T> {
    thread::spawn(inherit(work))
}
pub fn named<T: Send + 'static>(
    name: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> io::Result<thread::JoinHandle<T>> {
    thread::Builder::new()
        .name(name.into())
        .spawn(inherit(work))
}

fn inherit<T>(work: impl FnOnce() -> T + Send) -> impl FnOnce() -> T + Send {
    let (clock, ids) = (clock::Clock::current(), ids::Ids::current());
    move || {
        let _entered = (clock.enter(), ids.enter());
        work()
    }
}

/// Runs a program with a simulated clock, simulated IDs and its work in order.
#[cfg(feature = "simulated")]
pub fn run<F: Future>(test: impl FnOnce(clock::sim::Sim) -> F) -> F::Output {
    let _entered = ids::Ids::simulated(1).enter();
    clock::sim::run(test)
}

/// Runs a test that only waits. Time passes when nothing else can happen.
#[cfg(feature = "simulated")]
pub fn simulated<F: Future>(test: F) -> F::Output {
    run(|sim| async move { sim.drive(test).await })
}

#[cfg(test)]
mod tests;
