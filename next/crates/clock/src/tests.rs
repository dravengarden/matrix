//! The same expectations of the real and of the simulated clock. Under the real
//! one lies the paused time of Tokio, so that nobody waits for it either.
use crate::{sim::Sim, *};
use std::{
    future::Future,
    sync::{Arc, Mutex},
};

const SECOND: Duration = Duration::from_secs(1);

/// Both clocks give `test` a way to let time pass.
fn both<F: Future<Output = ()>>(test: impl Fn(Option<Sim>) -> F) {
    sim::run(|sim| test(Some(sim)));
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap()
        .block_on(test(None));
}
async fn pass(sim: &Option<Sim>, by: Duration) {
    match sim {
        Some(sim) => sim.advance(by).await,
        None => tokio::time::sleep(by).await,
    }
}

#[test]
fn timers_fire_in_order_at_their_moment() {
    both(|sim| async move {
        let (start, seen) = (Instant::now(), Arc::new(Mutex::new(vec![])));
        for (name, after) in [("c", 3), ("a", 1), ("b", 2)] {
            let seen = seen.clone();
            tokio::spawn(async move {
                sleep(after * SECOND).await;
                seen.lock().unwrap().push((name, start.elapsed()));
                // Set on the way, it still fires before the later ones.
                sleep(SECOND / 2).await;
                seen.lock().unwrap().push((name, start.elapsed()));
            });
        }
        pass(&sim, 10 * SECOND).await;
        let half = SECOND / 2;
        assert_eq!(
            *seen.lock().unwrap(),
            [("a", 2), ("a", 3), ("b", 4), ("b", 5), ("c", 6), ("c", 7)]
                .map(|(name, halves)| (name, halves * half))
        );
        assert_eq!(start.elapsed(), 10 * SECOND);
    });
}

#[test]
fn a_limit_ends_only_what_is_late() {
    both(|sim| async move {
        let late = tokio::spawn(timeout(SECOND, sleep(2 * SECOND)));
        let same = tokio::spawn(timeout(SECOND, sleep(SECOND)));
        let early = tokio::spawn(timeout(2 * SECOND, sleep(SECOND)));
        let now = timeout(Duration::ZERO, std::future::ready(7)).await;
        pass(&sim, 3 * SECOND).await;
        assert_eq!(now, Ok(7));
        assert!(late.await.unwrap().is_err());
        assert!(same.await.unwrap().is_ok(), "the work is asked first");
        assert!(early.await.unwrap().is_ok());
    });
}

#[test]
fn a_beat_keeps_its_rule_for_missed_ones() {
    use MissedTickBehavior::*;
    for (rule, rest) in [(Burst, [1, 2, 3]), (Skip, [1, 4, 5]), (Delay, [1, 4, 5])] {
        both(|sim| async move {
            let start = Instant::now();
            let mut beat = interval(SECOND);
            beat.set_missed_tick_behavior(rule);
            assert_eq!(beat.tick().await, start);
            pass(&sim, 3 * SECOND).await;
            let seen = tokio::spawn(async move {
                let mut seen = vec![];
                for _ in 0..3 {
                    seen.push(beat.tick().await - start);
                }
                seen
            });
            pass(&sim, 3 * SECOND).await;
            assert_eq!(seen.await.unwrap(), rest.map(|n| n * SECOND), "{rule:?}");
        });
    }
}

#[test]
fn a_timer_can_be_moved_and_dropped() {
    both(|sim| async move {
        let start = Instant::now();
        let moved = tokio::spawn(async move {
            let mut timer = Box::pin(sleep(SECOND));
            assert!(timeout(SECOND / 2, &mut timer).await.is_err());
            timer.as_mut().reset(start + 4 * SECOND);
            timer.await;
            start.elapsed()
        });
        pass(&sim, 5 * SECOND).await;
        assert_eq!(moved.await.unwrap(), 4 * SECOND);
    });
}

/// Only the simulated clock: the day goes along, a job beside the runtime is
/// waited for with what follows from it, and `next` goes to the next timer.
#[test]
fn a_program_comes_to_rest() {
    for _ in 0..200 {
        sim::run(|sim| async move {
            let (day, start) = (wall(), Instant::now());
            let (ask, mut asked) = tokio::sync::mpsc::unbounded_channel::<Duration>();
            let (tell, mut told) = tokio::sync::mpsc::unbounded_channel();
            tokio::spawn(async move {
                while let Some(long) = asked.recv().await {
                    let (clock, tell) = (Clock::current(), tell.clone());
                    let busy = clock.busy();
                    std::thread::spawn(move || {
                        let _entered = clock.enter();
                        block(long);
                        tell.send(start.elapsed()).unwrap();
                        drop(busy);
                    });
                }
            });
            let log = Arc::new(Mutex::new(vec![]));
            let seen = log.clone();
            tokio::spawn(async move {
                while let Some(at) = told.recv().await {
                    tokio::task::yield_now().await;
                    seen.lock().unwrap().push(at);
                }
            });
            ask.send(Duration::ZERO).unwrap();
            sim.rest().await;
            assert_eq!(*log.lock().unwrap(), [Duration::ZERO]);
            ask.send(5 * SECOND).unwrap();
            ask.send(3 * SECOND).unwrap();
            assert!(sim.next().await);
            assert_eq!(log.lock().unwrap()[1..], [3 * SECOND]);
            sim.advance(3 * SECOND).await;
            assert_eq!(log.lock().unwrap()[1..], [3 * SECOND, 5 * SECOND]);
            assert!(!sim.next().await);
            assert_eq!(wall().duration_since(day).unwrap(), 6 * SECOND);
        });
    }
}
