//! One turn at a time per actor. Turns on one actor would otherwise read the
//! same revision, and all but one would fail. User commands go first.
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

use parking_lot::Mutex;
use tokio::sync::oneshot;

use crate::actor_ledger::TransitionPriority;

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
    pub(super) async fn enter(&self, actor: &str, priority: TransitionPriority) -> Lane {
        let turn = {
            let mut lanes = self.0.lock();
            match lanes.get_mut(actor) {
                None => {
                    lanes.insert(actor.to_owned(), Waiting::default());
                    None
                }
                Some(waiting) => {
                    let (next, turn) = oneshot::channel();
                    match priority {
                        TransitionPriority::Foreground => waiting.foreground.push_back(next),
                        TransitionPriority::Background => waiting.background.push_back(next),
                    }
                    Some(turn)
                }
            }
        };
        if let Some(turn) = turn
            && let Ok(lane) = turn.await
        {
            return lane;
        }
        Lane {
            lanes: self.clone(),
            actor: actor.to_owned(),
        }
    }
}

impl Drop for Lane {
    fn drop(&mut self) {
        let next = {
            let mut lanes = self.lanes.0.lock();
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

    #[tokio::test]
    async fn commands_pass_background_work_and_abandoned_turns_are_skipped() {
        use TransitionPriority::{Background, Foreground};
        let lanes = Lanes::default();
        let running = lanes.enter("a", Background).await;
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
                let _lane = lanes.enter("a", priority).await;
                order.lock().push(name);
            }));
            tokio::task::yield_now().await;
        }
        // Another actor does not wait.
        drop(lanes.enter("b", Background).await);
        tasks.remove(1).abort();
        tokio::task::yield_now().await;
        drop(running);
        for task in tasks {
            task.await.unwrap();
        }
        assert_eq!(*order.lock(), ["command", "first", "second"]);
        assert!(lanes.0.lock().is_empty());
    }
}
