//! How long a thread waited for the database and held it, for measurements.
//! The longest of each is kept with the place in the source that asked.
use clock::Instant;
use std::{
    cell::Cell,
    ops::{Deref, DerefMut},
    panic::Location,
    sync::{Mutex, PoisonError},
    time::Duration,
};

/// Nobody may wait longer for a turn, and nobody may take one for longer.
pub const LIMIT: Duration = Duration::from_millis(100);
/// A read keeps the log from being cut, and was asked for without a bound.
pub const LONG_READ: Duration = Duration::from_secs(1);

thread_local! {
    static SPENT: Cell<(Duration, Duration)> = const { Cell::new((Duration::ZERO, Duration::ZERO)) };
}

/// Of this thread since it started: waiting, then holding.
pub fn spent() -> (Duration, Duration) {
    SPENT.get()
}

/// One call of the ledger: where in the source, and how long.
#[derive(Clone, Copy, Debug, Default)]
pub struct Slowest {
    pub place: Option<&'static Location<'static>>,
    pub took: Duration,
}

/// Since the ledger was opened.
#[derive(Clone, Copy, Debug, Default)]
pub struct Strain {
    /// For a turn to write, or for a free connection to read.
    pub wait: Slowest,
    pub write: Slowest,
    pub read: Slowest,
    /// Calls that were over a limit.
    pub over: u64,
}

pub struct Over {
    pub place: &'static Location<'static>,
    pub writes: bool,
    pub waited: Duration,
    pub held: Duration,
}

type Tell = dyn Fn(&Over) + Send + Sync;

#[derive(Default)]
pub(crate) struct Record {
    strain: Mutex<Strain>,
    tell: Mutex<Option<std::sync::Arc<Tell>>>,
}

impl Record {
    fn note(&self, over: &Over) {
        let slow = over.waited > LIMIT || over.held > if over.writes { LIMIT } else { LONG_READ };
        {
            let mut all = self.strain.lock().unwrap_or_else(PoisonError::into_inner);
            let Strain {
                wait, write, read, ..
            } = &mut *all;
            let held = if over.writes { write } else { read };
            for (worst, took) in [(wait, over.waited), (held, over.held)] {
                if took > worst.took {
                    *worst = Slowest {
                        place: Some(over.place),
                        took,
                    };
                }
            }
            all.over += u64::from(slow);
        }
        if slow {
            self.tell(over);
        }
    }

    /// For a turn that is not counted as a `Call`.
    pub(crate) fn waited(&self, place: &'static Location<'static>, waited: Duration) {
        self.note(&Over {
            place,
            writes: true,
            waited,
            held: Duration::ZERO,
        });
    }

    pub(crate) fn tell(&self, over: &Over) {
        let tell = self
            .tell
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(tell) = tell {
            tell(over);
        }
    }
}

/// What keeps the log from starting again.
#[derive(Clone, Copy, Debug, Default)]
pub struct Log {
    pub bytes: u64,
    /// The read that runs longest now, if any.
    pub read: Slowest,
}

impl crate::Journal {
    pub fn log(&self) -> Log {
        let file = crate::upkeep::log_file(self.0.readers.path());
        let read = self.0.readers.oldest();
        Log {
            bytes: file.metadata().map_or(0, |file| file.len()),
            read: read.map_or_else(Slowest::default, |(place, took)| Slowest {
                place: Some(place),
                took,
            }),
        }
    }

    pub fn strain(&self) -> Strain {
        *self
            .0
            .strain
            .strain
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Hears of every call over a limit, after it ended and holds nothing.
    pub fn on_strain(&self, tell: impl Fn(&Over) + Send + Sync + 'static) {
        *self
            .0
            .strain
            .tell
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(std::sync::Arc::new(tell));
    }
}

/// Holds what `lock` gave until it is dropped, and counts both.
pub(crate) struct Call<'a, G> {
    guard: Option<G>,
    record: &'a Record,
    place: &'static Location<'static>,
    writes: bool,
    waited: Duration,
    since: Instant,
}

impl<'a, G> Call<'a, G> {
    pub(crate) fn wait<E>(
        record: &'a Record,
        place: &'static Location<'static>,
        writes: bool,
        lock: impl FnOnce() -> Result<G, E>,
    ) -> Result<Self, E> {
        #[cfg(any(test, feature = "steps"))]
        crate::steps::before(place);
        let asked = Instant::now();
        let guard = Some(lock()?);
        let since = Instant::now();
        Ok(Self {
            guard,
            record,
            place,
            writes,
            waited: since - asked,
            since,
        })
    }
}

impl<G> Drop for Call<'_, G> {
    fn drop(&mut self) {
        drop(self.guard.take());
        let held = self.since.elapsed();
        let (waited, before) = SPENT.get();
        SPENT.set((waited + self.waited, before + held));
        self.record.note(&Over {
            place: self.place,
            writes: self.writes,
            waited: self.waited,
            held,
        });
    }
}

impl<G: Deref> Deref for Call<'_, G> {
    type Target = G::Target;
    fn deref(&self) -> &G::Target {
        self.guard.as_ref().expect("held")
    }
}

impl<G: DerefMut> DerefMut for Call<'_, G> {
    fn deref_mut(&mut self) -> &mut G::Target {
        self.guard.as_mut().expect("held")
    }
}
