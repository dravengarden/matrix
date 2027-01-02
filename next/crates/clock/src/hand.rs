//! The clock that a test moves. One for the process, as the real one is.
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    sync::{Condvar, Mutex, MutexGuard, OnceLock},
    task::Waker,
    time::{Duration, Instant, SystemTime},
};

struct Hand {
    start: Instant,
    wall: SystemTime,
    state: Mutex<State>,
    moved: Condvar,
}
#[derive(Default)]
struct State {
    since: Duration,
    next: u64,
    timers: BTreeMap<(Instant, u64), Waker>,
}
static HAND: OnceLock<Hand> = OnceLock::new();

impl Hand {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }
}

/// From now on the clock of this process stands still. Once is enough.
pub fn by_hand() {
    HAND.get_or_init(|| Hand {
        start: Instant::now(),
        wall: SystemTime::now(),
        state: Mutex::default(),
        moved: Condvar::new(),
    });
}

/// Moves the clock and wakes each timer that is due then. Nothing ran yet when
/// this returns: the test awaits the event that it expects.
pub fn advance(by: Duration) {
    let hand = HAND.get().expect("the clock is not in the hand of a test");
    let due = {
        let mut state = hand.state();
        state.since += by;
        let now = hand.start + state.since;
        let later = state.timers.split_off(&(now, u64::MAX));
        std::mem::replace(&mut state.timers, later)
    };
    hand.moved.notify_all();
    due.into_values().for_each(Waker::wake);
}

/// How long until the next timer is due.
pub fn next_timer() -> Option<Duration> {
    let hand = HAND.get()?;
    let state = hand.state();
    let (at, _) = state.timers.keys().next()?;
    Some(at.saturating_duration_since(hand.start + state.since))
}

pub(crate) fn now() -> Option<Instant> {
    HAND.get().map(|hand| hand.start + hand.state().since)
}
pub(crate) fn wall() -> Option<SystemTime> {
    HAND.get().map(|hand| hand.wall + hand.state().since)
}

pub(crate) fn block(duration: Duration) -> bool {
    let Some(hand) = HAND.get() else {
        return false;
    };
    let state = hand.state();
    let end = state.since.saturating_add(duration);
    drop(hand.moved.wait_while(state, |s| s.since < end));
    true
}

/// The place of one timer. It is free again when the timer is dropped.
#[derive(Default, Debug)]
pub(crate) struct Place(Option<(Instant, u64)>);

impl Place {
    /// None: the real clock counts. Some(true): the time has come.
    pub(crate) fn poll(&mut self, at: Instant, waker: &Waker) -> Option<bool> {
        let hand = HAND.get()?;
        let mut state = hand.state();
        if let Some(old) = self.0.take() {
            state.timers.remove(&old);
        }
        if at <= hand.start + state.since {
            return Some(true);
        }
        state.next += 1;
        let key = (at, state.next);
        state.timers.insert(key, waker.clone());
        self.0 = Some(key);
        Some(false)
    }
}
impl Drop for Place {
    fn drop(&mut self) {
        if let (Some(key), Some(hand)) = (self.0.take(), HAND.get()) {
            hand.state().timers.remove(&key);
        }
    }
}

pub(crate) fn line() {
    let Some(path) = std::env::var_os("CLOCK_LINE") else {
        return;
    };
    by_hand();
    let mut line = UnixStream::connect(path).expect("the test that moves this clock is gone");
    let from = BufReader::new(line.try_clone().expect("the line of the clock"));
    std::thread::spawn(move || {
        for moved in from.lines() {
            let Ok(by) = moved.unwrap_or_default().parse() else {
                return;
            };
            advance(Duration::from_millis(by));
            if line.write_all(b"\n").is_err() {
                return;
            }
        }
    });
}
