//! The tasks of one program among those of a test. They end together, at once
//! and without a last word, like the tasks of a process that is killed.
use std::{
    future::Future,
    sync::{Arc, Mutex},
};
use tokio::task::{AbortHandle, JoinHandle};

tokio::task_local! {
    static CURRENT: Group;
}

#[derive(Clone, Default)]
pub struct Group(Arc<Mutex<Vec<AbortHandle>>>);

impl std::fmt::Debug for Group {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Group")
    }
}

impl Group {
    pub(crate) fn current() -> Option<Self> {
        CURRENT.try_with(Clone::clone).ok()
    }
    /// A task of this program, which starts all others of it.
    pub fn spawn<F>(&self, work: F) -> JoinHandle<F::Output>
    where
        F: Future<Output: Send> + Send + 'static,
    {
        let task = tokio::spawn(CURRENT.scope(self.clone(), work));
        let mut all = self.0.lock().unwrap();
        all.retain(|one| !one.is_finished());
        all.push(task.abort_handle());
        task
    }
    /// Each one ends where it waits.
    pub fn abort(&self) {
        for one in &*self.0.lock().unwrap() {
            one.abort();
        }
    }
    /// Ready when none of them is left.
    pub async fn kill(&self) {
        // Also what they end in turn, such as the tasks of a `JoinSet`.
        for _ in 0..8 {
            self.abort();
            tokio::task::yield_now().await;
        }
        while !self.0.lock().unwrap().iter().all(AbortHandle::is_finished) {
            self.abort();
            tokio::task::yield_now().await;
        }
        // Time moves on when its threads have ended too.
        clock::sleep(std::time::Duration::from_nanos(1)).await;
    }
}
