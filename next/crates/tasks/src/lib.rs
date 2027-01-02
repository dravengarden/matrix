//! Where a program starts work beside the one it is doing: tasks, blocking jobs
//! and threads. In a simulated program (`run`) all of it happens on one thread,
//! in the order in which it was started, so each run of a test is the same.
//! Product code starts work nowhere else, see `next/clippy.toml`.
#![allow(clippy::disallowed_methods)]

// `#[tasks::test]` names it, here as well.
#[cfg(test)]
extern crate self as tasks;

#[cfg(feature = "simulated")]
mod group;
mod watch;
#[cfg(feature = "simulated")]
pub use group::Group;
// Also in a plain program, where the compiler leaves out what it marks.
pub use tasks_test::test;
pub use watch::{Ended, Next, Signal, watch};

#[cfg(feature = "simulated")]
use std::sync::Arc;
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
        // On a thread of its own it would have no budget either.
        return spawn(tokio::task::coop::unconstrained(async move { job() }));
    }
    tokio::task::spawn_blocking(job)
}

/// A thread of its own, with the clock and the IDs of the program.
pub fn thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Thread<T> {
    start(thread::Builder::new(), work).expect("failed to spawn thread")
}
pub fn named<T: Send + 'static>(
    name: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> io::Result<Thread<T>> {
    start(thread::Builder::new().name(name.into()), work)
}

/// Goes on alone when this is dropped.
#[derive(Debug)]
pub struct Thread<T> {
    real: thread::JoinHandle<T>,
    #[cfg(feature = "simulated")]
    over: Arc<Over>,
}
impl<T> Thread<T> {
    pub fn join(self) -> thread::Result<T> {
        #[cfg(feature = "simulated")]
        self.over.wait();
        self.real.join()
    }
}

fn start<T: Send + 'static>(
    builder: thread::Builder,
    work: impl FnOnce() -> T + Send + 'static,
) -> io::Result<Thread<T>> {
    let (worker, ids) = (clock::Clock::current().worker(), ids::Ids::current());
    #[cfg(feature = "simulated")]
    let over = Arc::new(Over::default());
    #[cfg(feature = "simulated")]
    let ends = End(over.clone());
    let real = builder.spawn(move || {
        let _entered = (worker.enter(), ids.enter());
        #[cfg(feature = "simulated")]
        let _ends = ends;
        work()
    })?;
    Ok(Thread {
        real,
        #[cfg(feature = "simulated")]
        over,
    })
}

/// Who waits for the end of a thread lets the time pass for it.
#[cfg(feature = "simulated")]
#[derive(Debug, Default)]
struct Over(std::sync::Mutex<bool>, clock::Condvar);
#[cfg(feature = "simulated")]
impl Over {
    fn wait(&self) {
        let mut over = self.0.lock().unwrap();
        while !*over {
            over = self.1.wait(over);
        }
    }
}
#[cfg(feature = "simulated")]
struct End(Arc<Over>);
#[cfg(feature = "simulated")]
impl Drop for End {
    fn drop(&mut self) {
        *self.0.0.lock().unwrap() = true;
        self.0.1.notify_all();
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
pub fn simulated<'a, T: 'a>(test: impl Future<Output = T> + 'a) -> T {
    boxed(Box::pin(test))
}

/// Behind one type for all tests. Otherwise each test compiles the start of the
/// runtime again, 130 functions, and that was most of a test program.
#[cfg(feature = "simulated")]
fn boxed<T>(test: std::pin::Pin<Box<dyn Future<Output = T> + '_>>) -> T {
    // By hand only: with other programs beside the test, no time can be simulated.
    if std::env::var_os("TESTS_IN_REAL_TIME").is_some() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        return runtime.expect("a runtime").block_on(test);
    }
    run(|sim| async move { sim.drive(test).await })
}

#[cfg(test)]
mod tests;
