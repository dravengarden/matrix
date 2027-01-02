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
    /// Ready when none of them is left. Each one ends where it waits.
    pub async fn kill(&self) {
        loop {
            let all = std::mem::take(&mut *self.0.lock().unwrap());
            if all.is_empty() {
                return;
            }
            for one in all {
                one.abort();
                while !one.is_finished() {
                    tokio::task::yield_now().await;
                }
            }
        }
    }
}
