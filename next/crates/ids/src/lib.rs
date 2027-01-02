//! The one source of random bytes: keys, nonces and the names of new things.
//! It is the one of the system. A test hands a program one that gives the same
//! bytes in each run. Product code asks no other, see `next/clippy.toml`.
#![allow(clippy::disallowed_methods)]

#[cfg(all(feature = "simulated", not(debug_assertions)))]
compile_error!("a released program has real random numbers only");

pub use getrandom::Error;

/// Fills all of it, or gives the reason why not. Never a part.
pub fn fill(bytes: &mut [u8]) -> Result<(), Error> {
    #[cfg(feature = "simulated")]
    if let Some(ids) = sim::current() {
        ids.fill(bytes);
        return Ok(());
    }
    getrandom::fill(bytes)
}

pub fn u64() -> Result<u64, Error> {
    let mut bytes = [0; 8];
    fill(&mut bytes)?;
    Ok(u64::from_le_bytes(bytes))
}

/// The source of a program. A new thread gets it from the one that starts it.
#[derive(Clone, Debug, Default)]
pub struct Ids {
    #[cfg(feature = "simulated")]
    sim: Option<sim::Sim>,
}

/// Until this is dropped, its thread has the source that it was handed.
#[must_use]
pub struct Entered {
    #[cfg(feature = "simulated")]
    before: Option<sim::Sim>,
    thread: std::marker::PhantomData<*const ()>,
}

impl Ids {
    /// The source of this thread.
    pub fn current() -> Self {
        Self {
            #[cfg(feature = "simulated")]
            sim: sim::current(),
        }
    }
    /// The same seed gives the same bytes.
    #[cfg(feature = "simulated")]
    pub fn simulated(seed: u64) -> Self {
        Self {
            sim: Some(sim::Sim::new(seed)),
        }
    }
    pub fn enter(&self) -> Entered {
        Entered {
            #[cfg(feature = "simulated")]
            before: sim::replace(self.sim.clone()),
            thread: std::marker::PhantomData,
        }
    }
}

impl Drop for Entered {
    fn drop(&mut self) {
        #[cfg(feature = "simulated")]
        sim::replace(self.before.take());
    }
}

#[cfg(feature = "simulated")]
mod sim {
    use std::{
        cell::RefCell,
        sync::{Arc, Mutex},
    };

    thread_local! {
        static CURRENT: RefCell<Option<Sim>> = const { RefCell::new(None) };
    }
    pub fn current() -> Option<Sim> {
        CURRENT.with_borrow(Clone::clone)
    }
    pub fn replace(sim: Option<Sim>) -> Option<Sim> {
        CURRENT.replace(sim)
    }

    #[derive(Clone, Debug)]
    pub struct Sim(Arc<Mutex<u64>>);

    impl Sim {
        pub fn new(seed: u64) -> Self {
            Self(Arc::new(Mutex::new(seed)))
        }
        /// SplitMix64: each state once, well mixed, and nothing to depend on.
        pub fn fill(&self, bytes: &mut [u8]) {
            let mut state = self.0.lock().unwrap();
            for part in bytes.chunks_mut(8) {
                *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mut z = *state;
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                part.copy_from_slice(&(z ^ (z >> 31)).to_le_bytes()[..part.len()]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// The same expectations of the real and of the simulated source.
    #[test]
    fn bytes_are_all_filled_and_never_the_same_twice() {
        for ids in [Ids::default(), Ids::simulated(0)] {
            let _entered = ids.enter();
            fill(&mut []).unwrap();
            let mut seen = [0u8; 21];
            for _ in 0..64 {
                let mut bytes = [0; 21];
                fill(&mut bytes).unwrap();
                seen.iter_mut().zip(bytes).for_each(|(all, b)| *all |= b);
            }
            assert!(seen.iter().all(|b| *b == 255), "a byte stays empty");
            let names: HashSet<_> = (0..1000).map(|_| u64().unwrap()).collect();
            assert_eq!(names.len(), 1000);
        }
    }

    #[test]
    fn a_simulated_run_is_the_same_every_time() {
        let run = |seed| {
            let _entered = Ids::simulated(seed).enter();
            let ids = Ids::current();
            let first = u64().unwrap();
            let other = std::thread::spawn(move || {
                let _entered = ids.enter();
                u64().unwrap()
            });
            [first, other.join().unwrap(), u64().unwrap()]
        };
        assert_eq!(run(7), run(7));
        assert_ne!(run(7), run(8));
        assert_ne!(u64().unwrap(), u64().unwrap());
    }
}
