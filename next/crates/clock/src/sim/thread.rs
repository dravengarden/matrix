//! Waits of a whole thread in simulated time. One that the program started is
//! counted (`Worker`): it is at rest while it waits, and what ends its wait
//! counts it as busy again, before it goes on. The thread of the runtime runs
//! nothing else while it waits, so there the time passes by itself.
use super::{Place, Sim, current};
use std::{
    cell::Cell,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    task::{Wake, Waker},
    time::{Duration, Instant},
};

thread_local! {
    static WHO: Cell<Who> = const { Cell::new(Who::Other) };
}

/// A wait looks again so often in real time, should it have missed its ring.
const LOOK: Duration = Duration::from_millis(1);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Who {
    Counted,
    Runtime,
    /// A thread that nobody counted, such as one of a test.
    Other,
}
pub(crate) fn is(who: Who) {
    WHO.set(who);
}

/// A thread of the program, from its start to its end.
#[derive(Debug)]
pub(crate) struct Worker(Sim);
impl Worker {
    pub(crate) fn new(sim: &Sim) -> Self {
        sim.more_threads();
        Self(sim.clone())
    }
    /// From now on the present thread is this one.
    pub(crate) fn enter(&self) {
        is(Who::Counted);
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.0.less_threads();
    }
}

/// Waits for somebody who is counted himself.
pub(crate) fn at_rest<T>(wait: impl FnOnce() -> T) -> T {
    let sim = current().filter(|_| WHO.get() == Who::Counted);
    if let Some(sim) = &sim {
        sim.less_threads();
    }
    let result = wait();
    if let Some(sim) = &sim {
        sim.more_threads();
    }
    result
}

/// Ends one wait, once: a ring or its timer.
#[derive(Debug)]
struct Ring {
    sim: Sim,
    counted: bool,
    rung: AtomicBool,
    thread: std::thread::Thread,
}
impl Ring {
    fn new(sim: &Sim, counted: bool) -> Arc<Self> {
        Arc::new(Self {
            sim: sim.clone(),
            counted,
            rung: AtomicBool::new(false),
            thread: std::thread::current(),
        })
    }
    fn rung(&self) -> bool {
        self.rung.load(Ordering::Acquire)
    }
}
impl Wake for Ring {
    fn wake(self: Arc<Self>) {
        if !self.rung.swap(true, Ordering::AcqRel) {
            if self.counted {
                self.sim.more_threads();
            }
            self.thread.unpark();
        }
    }
}

/// Those that wait at one condition variable.
#[derive(Debug, Default)]
pub(crate) struct Waits(Mutex<Vec<Arc<Ring>>>);

impl Waits {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(vec![]))
    }
    /// The caller then notifies the real one.
    pub(crate) fn ring(&self, all: bool) {
        let mut waits = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let count = if all { waits.len() } else { waits.len().min(1) };
        for ring in waits.drain(..count) {
            ring.wake();
        }
    }

    pub(crate) fn wait<'a, T>(
        &self,
        sim: &Sim,
        real: &Condvar,
        mut guard: MutexGuard<'a, T>,
        limit: Option<Duration>,
    ) -> MutexGuard<'a, T> {
        let who = WHO.get();
        let at = limit.and_then(|limit| sim.now().checked_add(limit));
        let ring = Ring::new(sim, who == Who::Counted);
        let mut waits = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        waits.push(ring.clone());
        drop(waits);
        let mut timer = Place::new(sim.clone());
        if ring.counted {
            if let Some(at) = at
                && timer.poll(at, &Waker::from(ring.clone())).is_ready()
            {
                ring.clone().wake();
            }
            // Only now: all that can end the wait is known.
            sim.less_threads();
        }
        while !ring.rung() {
            match who {
                Who::Runtime if sim.threads_rest() => {
                    assert!(
                        sim.fire(at) || at.is_some(),
                        "this thread waits for one that can do nothing"
                    );
                    if !sim.threads_rest() || at.is_some_and(|at| sim.due_before(at)) {
                        continue;
                    }
                    if let Some(at) = at
                        && !ring.rung()
                    {
                        sim.reach(at);
                        break;
                    }
                }
                Who::Other if at.is_some_and(|at| sim.now() >= at) => break,
                _ => {}
            }
            guard = real
                .wait_timeout(guard, LOOK)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        let mut waits = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        waits.retain(|one| !Arc::ptr_eq(one, &ring));
        guard
    }
}

pub(crate) fn block(sim: &Sim, duration: Duration) {
    let Some(at) = sim.now().checked_add(duration) else {
        panic!("a wait without an end");
    };
    match WHO.get() {
        Who::Counted => {
            let ring = Ring::new(sim, true);
            let mut timer = Place::new(sim.clone());
            if timer.poll(at, &Waker::from(ring.clone())).is_ready() {
                ring.clone().wake();
            }
            sim.less_threads();
            while !ring.rung() {
                std::thread::park();
            }
        }
        Who::Runtime => {
            while {
                sim.until_threads_rest();
                sim.fire(Some(at))
            } {}
            sim.reach(at);
        }
        Who::Other => {
            while sim.now() < at {
                std::thread::sleep(LOOK);
            }
        }
    }
}

impl Sim {
    fn threads_rest(&self) -> bool {
        self.state().threads == 0
    }
    fn until_threads_rest(&self) {
        while !self.threads_rest() {
            std::thread::park_timeout(LOOK);
        }
    }
    fn due_before(&self, at: Instant) -> bool {
        let state = self.state();
        state
            .timers
            .first_key_value()
            .is_some_and(|(k, _)| k.0 <= at)
    }
    fn reach(&self, at: Instant) {
        let mut state = self.state();
        state.since = state.since.max(at - self.0.start);
    }
    fn more_threads(&self) {
        self.state().threads += 1;
    }
    fn less_threads(&self) {
        self.ended(|state| state.threads -= 1);
    }
}
