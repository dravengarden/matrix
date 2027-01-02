//! Where a program starts work beside the one it is doing: tasks, blocking jobs
//! and threads. In a simulated program (`run`) all of it happens on one thread,
//! in the order in which it was started, so each run of a test is the same.
//! Product code starts work nowhere else, see `next/clippy.toml`.
#![allow(clippy::disallowed_methods)]

mod watch;
pub use watch::{Ended, Next, Signal, watch};

use std::{future::Future, io, thread};
use tokio::task::JoinHandle;

/// A task of the runtime.
pub fn spawn<F>(work: F) -> JoinHandle<F::Output>
where
    F: Future<Output: Send> + Send + 'static,
{
    tokio::spawn(work)
}

/// A job that may keep its thread: files and the ledger. It waits for no task.
pub fn blocking<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static) -> JoinHandle<T> {
    if clock::Clock::current().is_simulated() {
        // No task runs beside it, as if each job were done at once.
        return tokio::spawn(async move { job() });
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

#[cfg(test)]
mod tests;
