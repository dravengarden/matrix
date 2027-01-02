//! One process has one clock, so this is one test.
use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_test_moves_all_time_of_the_process() {
    by_hand();
    let (start, day) = (Instant::now(), wall());
    let hour = Duration::from_secs(3600);
    let work = tokio::spawn(async move {
        let over = timeout(hour, std::future::pending::<()>()).await;
        (over, start.elapsed())
    });
    let mut beat = interval(hour);
    beat.set_missed_tick_behavior(MissedTickBehavior::Skip);
    beat.tick().await;
    while next_timer() != Some(hour) {
        tokio::task::yield_now().await;
    }
    advance(hour - Duration::from_millis(1));
    assert_eq!(next_timer(), Some(Duration::from_millis(1)));
    assert!(!work.is_finished());
    advance(Duration::from_millis(1));
    let (over, took) = work.await.unwrap();
    assert!(over.is_err() && took == hour);
    assert_eq!(wall().duration_since(day).unwrap(), hour);
    assert_eq!(beat.tick().await, start + hour);
    assert_eq!(next_timer(), None);
    let thread = std::thread::spawn(move || block(hour));
    while !thread.is_finished() {
        advance(hour);
        tokio::task::yield_now().await;
    }
}
