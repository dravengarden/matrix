//! Advance the same monotonic clock as the retry, recovery and crash timers.
//! A Controller also waits on real SQLite threads and a Unix socket. Leaving
//! Tokio paused would let an idle executor jump over those replies straight
//! to a timeout. Drive just one scenario per current-thread runtime, yielding
//! to real I/O between steps shorter than a retry or a start gap.

use std::future::Future;
use tokio::time::{Duration, advance, pause, resume, sleep};

pub(super) async fn drive<T>(work: impl Future<Output = T>) -> T {
    tokio::pin!(work);
    loop {
        tokio::select! {
            biased;
            result = &mut work => return result,
            () = sleep(Duration::from_millis(10)) => {}
        }
        pause();
        advance(Duration::from_millis(150)).await;
        resume();
    }
}
