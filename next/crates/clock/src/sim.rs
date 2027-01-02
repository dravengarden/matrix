//! Simulated time. Nothing here sleeps, polls or guesses when a program is at
//! rest. Its runtime has one thread, and says when that has nothing left to
//! run. Jobs on other threads are counted (`Busy`).
use std::{
    cell::RefCell,
    collections::BTreeMap,
    future::{Future, poll_fn},
    pin::pin,
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant, SystemTime},
};

thread_local! {
    static CURRENT: RefCell<Option<Sim>> = const { RefCell::new(None) };
}

pub(crate) fn current() -> Option<Sim> {
    CURRENT.with_borrow(Clone::clone)
}
pub(crate) fn replace(sim: Option<Sim>) -> Option<Sim> {
    CURRENT.replace(sim)
}
pub(crate) fn now() -> Option<Instant> {
    Some(current()?.now())
}
pub(crate) fn wall() -> Option<SystemTime> {
    Some(current()?.wall())
}

#[derive(Clone)]
pub struct Sim(Arc<Inner>);

struct Inner {
    start: Instant,
    wall: SystemTime,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    since: Duration,
    /// Timers of the same moment fire in the order in which they were set.
    next: u64,
    timers: BTreeMap<(Instant, u64), Waker>,
    busy: usize,
    /// Counts the jobs that ended. Each may have woken a task just before.
    ended: u64,
    /// `ended` when the runtime last had nothing to run and no job was open.
    quiet: Option<u64>,
    rest: bool,
    waits: Option<Waker>,
}

impl std::fmt::Debug for Sim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Sim(+{:?})", self.state().since)
    }
}

/// Runs a test with a simulated clock. The day begins at a fixed moment.
pub fn run<F: Future>(test: impl FnOnce(Sim) -> F) -> F::Output {
    let sim = Sim::new(SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000));
    let mut runtime = tokio::runtime::Builder::new_current_thread();
    sim.attach(&mut runtime);
    let clock = crate::Clock {
        sim: Some(sim.clone()),
    };
    let _entered = clock.enter();
    runtime.enable_io().build().unwrap().block_on(test(sim))
}

impl Sim {
    pub fn new(wall: SystemTime) -> Self {
        Self(Arc::new(Inner {
            start: Instant::now(),
            wall,
            state: Mutex::default(),
        }))
    }
    /// The runtime of the program, which must have one thread.
    pub fn attach(&self, runtime: &mut tokio::runtime::Builder) {
        let sim = self.clone();
        runtime.on_thread_park(move || sim.idle());
    }
    pub fn clock(&self) -> crate::Clock {
        crate::Clock {
            sim: Some(self.clone()),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap()
    }
    fn now(&self) -> Instant {
        self.0.start + self.state().since
    }
    fn wall(&self) -> SystemTime {
        self.0.wall + self.state().since
    }

    pub(crate) fn begin(&self) {
        self.state().busy += 1;
    }
    pub(crate) fn end(&self) {
        let mut state = self.state();
        state.busy -= 1;
        state.ended += 1;
        let waits = state.waits.take();
        drop(state);
        if let Some(test) = waits {
            test.wake();
        }
    }

    /// The runtime has nothing to run. A job that ended since the last time may
    /// have woken a task that is not in its queue yet, so it looks once more.
    fn idle(&self) {
        let mut state = self.state();
        if state.waits.is_none() {
            return;
        }
        if state.busy > 0 {
            state.quiet = None;
            return;
        }
        state.rest = state.quiet == Some(state.ended);
        state.quiet = Some(state.ended);
        let waits = state.waits.take();
        drop(state);
        if let Some(test) = waits {
            test.wake();
        }
    }

    /// Ready when the program can do nothing more without a timer or a message
    /// from outside. Only one task may wait for this at a time.
    pub async fn rest(&self) {
        {
            let mut state = self.state();
            (state.rest, state.quiet) = (false, None);
        }
        poll_fn(|cx| {
            let mut state = self.state();
            if std::mem::take(&mut state.rest) {
                return Poll::Ready(());
            }
            state.waits = Some(cx.waker().clone());
            Poll::Pending
        })
        .await;
    }

    /// Moves the time. Each timer on the way fires at its own moment, in order,
    /// and the program comes to rest after each.
    pub async fn advance(&self, by: Duration) {
        self.rest().await;
        let end = self.now() + by;
        while self.fire(Some(end)) {
            self.rest().await;
        }
        self.state().since = end - self.0.start;
    }

    /// Moves the time to the next timer. False: there is none.
    pub async fn next(&self) -> bool {
        self.rest().await;
        let fired = self.fire(None);
        self.rest().await;
        fired
    }

    /// Runs a test that only waits for what the program does. Whenever all is
    /// at rest, the test too, the time moves to the next timer.
    pub async fn drive<F: Future>(&self, test: F) -> F::Output {
        struct Progress {
            made: AtomicBool,
            root: Waker,
        }
        impl Wake for Progress {
            fn wake(self: Arc<Self>) {
                self.made.store(true, Ordering::Release);
                self.root.wake_by_ref();
            }
        }
        let root = poll_fn(|cx| Poll::Ready(cx.waker().clone())).await;
        let made = AtomicBool::new(true);
        let progress = Arc::new(Progress { made, root });
        let waker = Waker::from(progress.clone());
        let mut test = pin!(test);
        poll_fn(|cx| {
            loop {
                // What the test does now can give the program more to do.
                if progress.made.swap(false, Ordering::AcqRel) {
                    let result = test.as_mut().poll(&mut Context::from_waker(&waker));
                    if result.is_ready() {
                        return result;
                    }
                    let mut state = self.state();
                    (state.rest, state.quiet) = (false, None);
                }
                let mut state = self.state();
                if !std::mem::take(&mut state.rest) {
                    state.waits = Some(cx.waker().clone());
                    return Poll::Pending;
                }
                drop(state);
                assert!(self.fire(None), "all is at rest, and nothing is due");
                self.state().quiet = None;
            }
        })
        .await
    }

    fn fire(&self, until: Option<Instant>) -> bool {
        let mut state = self.state();
        let Some(first) = state.timers.first_entry() else {
            return false;
        };
        let at = first.key().0;
        if until.is_some_and(|until| at > until) {
            return false;
        }
        let due = first.remove();
        state.since = state.since.max(at - self.0.start);
        drop(state);
        due.wake();
        true
    }

    /// The thread of the runtime runs nothing else meanwhile, so only the time
    /// passes, and what was due fires later. Any other thread must be counted
    /// (`Busy`). While it waits for the time it is at rest. What wakes it counts
    /// it as busy again, before it does.
    pub(crate) fn block(&self, duration: Duration) {
        if tokio::runtime::Handle::try_current().is_ok() {
            self.state().since += duration;
            return;
        }
        struct Alarm {
            sim: Sim,
            over: Mutex<bool>,
            rings: Condvar,
        }
        impl Wake for Alarm {
            fn wake(self: Arc<Self>) {
                self.sim.begin();
                *self.over.lock().unwrap() = true;
                self.rings.notify_all();
            }
        }
        let alarm = Arc::new(Alarm {
            sim: self.clone(),
            over: Mutex::new(false),
            rings: Condvar::new(),
        });
        let waker = Waker::from(alarm.clone());
        if Place::new(self.clone()).keep(self.now() + duration, &waker) {
            return;
        }
        self.end();
        let over = alarm.over.lock().unwrap();
        drop(alarm.rings.wait_while(over, |over| !*over));
    }
}

/// The place of one timer among the others. It is free again when it is dropped.
#[derive(Debug)]
pub(crate) struct Place {
    sim: Sim,
    key: Option<(Instant, u64)>,
}

impl Place {
    pub(crate) fn new(sim: Sim) -> Self {
        Self { sim, key: None }
    }
    pub(crate) fn poll(&mut self, at: Instant, waker: &Waker) -> Poll<()> {
        let mut state = self.sim.state();
        if at <= self.sim.0.start + state.since {
            self.key.take().and_then(|key| state.timers.remove(&key));
            return Poll::Ready(());
        }
        let key = match self.key {
            Some(key) if key.0 == at => key,
            old => {
                old.and_then(|key| state.timers.remove(&key));
                state.next += 1;
                (at, state.next)
            }
        };
        state.timers.insert(key, waker.clone());
        self.key = Some(key);
        Poll::Pending
    }
    /// For a thread: its timer stays until it fires. True: it is due already.
    fn keep(mut self, at: Instant, waker: &Waker) -> bool {
        let due = self.poll(at, waker).is_ready();
        self.key = None;
        due
    }
}
impl Drop for Place {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            self.sim.state().timers.remove(&key);
        }
    }
}
