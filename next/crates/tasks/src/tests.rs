//! The same expectations of real and of simulated work.
use crate::*;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::mpsc::unbounded_channel;

fn both<F: Future<Output = ()>>(test: impl Fn() -> F) {
    run(|_| test());
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap()
        .block_on(test());
}

#[test]
fn work_gives_its_result() {
    both(|| async {
        assert_eq!(spawn(async { 1 }).await.unwrap(), 1);
        assert_eq!(blocking(|| 2).await.unwrap(), 2);
        // A job goes on when nobody waits for it.
        let (tell, mut told) = unbounded_channel();
        drop(blocking(move || tell.send(3)));
        assert_eq!(told.recv().await, Some(3));
        assert_eq!(thread(|| 4).join().unwrap(), 4);
        let name = || thread::current().name().map(str::to_owned);
        let named = named("one", name).unwrap();
        assert_eq!(named.join().unwrap().as_deref(), Some("one"));
    });
}

/// Named in .config/nextest.toml: development builds do not unwind.
#[test]
fn work_gives_its_panic() {
    both(|| async {
        assert!(blocking(|| panic!("planned")).await.unwrap_err().is_panic());
    });
}

#[test]
fn a_watch_works_when_it_rings_or_is_due_and_ends_with_its_signal() {
    both(|| async {
        let (tell, mut told) = unbounded_channel();
        let mut times = 0;
        let signal = watch("watch", Next::Ring, move || {
            times += 1;
            tell.send(times).unwrap();
            // The second time follows by itself.
            if times == 1 {
                Next::After(Duration::ZERO)
            } else {
                Next::Ring
            }
        })
        .unwrap();
        assert!(told.try_recv().is_err());
        signal.ring().unwrap();
        assert_eq!((told.recv().await, told.recv().await), (Some(1), Some(2)));
        let other = signal.clone();
        drop(signal);
        other.ring().unwrap();
        assert_eq!(told.recv().await, Some(3));
        drop(other);
        assert_eq!(told.recv().await, None);

        let (tell, mut told) = unbounded_channel();
        let signal = watch("once", Next::After(Duration::ZERO), move || {
            tell.send(()).unwrap();
            Next::Never
        })
        .unwrap();
        assert_eq!(told.recv().await, Some(()));
        assert_eq!(told.recv().await, None);
        assert_eq!(signal.ring(), Err(Ended));
    });
}

#[test]
fn a_simulated_run_is_the_same_every_time() {
    let once = || {
        run(|sim| async move {
            let seen = Arc::new(Mutex::new(vec![]));
            for name in 0..8 {
                let seen = seen.clone();
                spawn(async move {
                    for _ in 0..3 {
                        let id = blocking(|| ids::u64().unwrap()).await.unwrap();
                        seen.lock().unwrap().push((name, id, clock::wall()));
                        clock::sleep(Duration::from_millis(id % 1000)).await;
                    }
                });
            }
            sim.advance(Duration::from_secs(3)).await;
            Arc::into_inner(seen).unwrap().into_inner().unwrap()
        })
    };
    let first = once();
    assert_eq!(first.len(), 24);
    for _ in 0..20 {
        assert_eq!(once(), first);
    }
}

#[test]
fn time_passes_while_a_test_waits_and_a_killed_program_says_nothing() {
    simulated(async {
        let begin = clock::Instant::now();
        let (tell, mut told) = unbounded_channel();
        let group = Group::default();
        let all = group.spawn(async move {
            let here = Runtime::current();
            thread(move || {
                here.spawn(async move {
                    for n in 0..u64::MAX {
                        clock::sleep(Duration::from_secs(60)).await;
                        tell.send(n).unwrap();
                    }
                })
            })
            .join()
            .unwrap();
            std::future::pending::<()>().await;
        });
        assert_eq!((told.recv().await, told.recv().await), (Some(0), Some(1)));
        assert_eq!(begin.elapsed(), Duration::from_secs(120));
        group.kill().await;
        assert!(all.await.unwrap_err().is_cancelled());
        assert_eq!(told.recv().await, None);
    });
}
