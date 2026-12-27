//! Adapted from actor_runtime/lanes.rs at 68e580ad7ad79c634f211474a3e522253b27a265.
//! One turn at a time per actor. Turns on one actor would otherwise read the
//! same revision, and all but one would fail. User commands go first.
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

use anyhow::{Result, ensure};
use std::sync::Mutex;
use tokio::sync::oneshot;

const MAX_WAITING: usize = 128;

#[derive(Clone, Copy)]
pub enum Priority {
    Foreground,
    Background,
}

#[derive(Default)]
struct Waiting {
    foreground: VecDeque<oneshot::Sender<Lane>>,
    background: VecDeque<oneshot::Sender<Lane>>,
}

/// Holds an entry for each actor with a running turn.
#[derive(Clone, Default)]
pub(super) struct Lanes(Arc<Mutex<HashMap<String, Waiting>>>);

/// The right to run a turn of one actor. Dropping it lets the next one run.
pub(super) struct Lane {
    lanes: Lanes,
    actor: String,
}

impl Lanes {
    pub(super) async fn enter(&self, actor: &str, priority: Priority) -> Result<Lane> {
        let turn = {
            let mut lanes = self.0.lock().unwrap();
            match lanes.get_mut(actor) {
                None => {
                    lanes.insert(actor.to_owned(), Waiting::default());
                    None
                }
                Some(waiting) => {
                    waiting.foreground.retain(|sender| !sender.is_closed());
                    waiting.background.retain(|sender| !sender.is_closed());
                    ensure!(
                        waiting.foreground.len() + waiting.background.len() < MAX_WAITING,
                        "actor queue full"
                    );
                    let (next, turn) = oneshot::channel();
                    match priority {
                        Priority::Foreground => waiting.foreground.push_back(next),
                        Priority::Background => waiting.background.push_back(next),
                    }
                    Some(turn)
                }
            }
        };
        if let Some(turn) = turn
            && let Ok(lane) = turn.await
        {
            return Ok(lane);
        }
        Ok(Lane {
            lanes: self.clone(),
            actor: actor.to_owned(),
        })
    }
}

impl Drop for Lane {
    fn drop(&mut self) {
        let next = {
            let mut lanes = self.lanes.0.lock().unwrap();
            let next = lanes.get_mut(&self.actor).and_then(|waiting| {
                let first = waiting.foreground.pop_front();
                first.or_else(|| waiting.background.pop_front())
            });
            let Some(next) = next else {
                lanes.remove(&self.actor);
                return;
            };
            next
        };
        // If that caller has gone, its unused lane passes on in turn.
        drop(next.send(Lane {
            lanes: self.lanes.clone(),
            actor: std::mem::take(&mut self.actor),
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::task::{Context, Poll, Waker};
    fn poll<F: Future + Unpin>(future: &mut F) -> Poll<F::Output> {
        std::pin::Pin::new(future).poll(&mut Context::from_waker(Waker::noop()))
    }

    #[tokio::test]
    async fn commands_pass_background_work_and_abandoned_turns_are_skipped() {
        use Priority::{Background, Foreground};
        let lanes = Lanes::default();
        let running = lanes.enter("a", Background).await.unwrap();
        let order = Arc::new(Mutex::new(Vec::new()));
        let mut tasks = Vec::new();
        for (name, priority) in [
            ("first", Background),
            ("gone", Foreground),
            ("command", Foreground),
            ("second", Background),
        ] {
            let (lanes, order) = (lanes.clone(), order.clone());
            tasks.push(tokio::spawn(async move {
                let _lane = lanes.enter("a", priority).await.unwrap();
                order.lock().unwrap().push(name);
            }));
            tokio::task::yield_now().await;
        }
        // Another actor does not wait.
        drop(lanes.enter("b", Background).await.unwrap());
        tasks.remove(1).abort();
        tokio::task::yield_now().await;
        drop(running);
        for task in tasks {
            task.await.unwrap();
        }
        assert_eq!(*order.lock().unwrap(), ["command", "first", "second"]);
        assert!(lanes.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn full_queue_refuses_and_cancelled_waiters_release_capacity() {
        let lanes = Lanes::default();
        let running = lanes.enter("a", Priority::Foreground).await.unwrap();
        let mut waiters = Vec::new();
        for _ in 0..MAX_WAITING {
            let mut next = Box::pin(lanes.enter("a", Priority::Background));
            assert!(poll(&mut next).is_pending());
            waiters.push(next);
        }
        let mut full = Box::pin(lanes.enter("a", Priority::Foreground));
        assert!(matches!(poll(&mut full), Poll::Ready(Err(_))));
        drop(waiters);
        let mut next = Box::pin(lanes.enter("a", Priority::Foreground));
        assert!(poll(&mut next).is_pending());
        drop(running);
        drop(next.await.unwrap());
        assert!(lanes.0.lock().unwrap().is_empty());
    }
}
