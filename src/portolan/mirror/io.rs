//! Blocking filesystem calls can outlive the shutdown deadline. Detached
//! workers never own a DB handle and lose publication authority on drop.
use anyhow::{Result, ensure};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
thread_local! {
    static CANCEL: std::cell::OnceCell<Arc<AtomicBool>> = const { std::cell::OnceCell::new() };
}
struct Guard(Arc<AtomicBool>);
impl Drop for Guard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}
pub(super) fn checkpoint() -> Result<()> {
    ensure!(
        !CANCEL.with(|v| v.get().is_some_and(|c| c.load(Ordering::Acquire))),
        "export cancelled"
    );
    Ok(())
}
pub(super) async fn run<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let guard = Guard(Arc::default());
    let token = guard.0.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("portolan-export".into())
        .spawn(move || {
            CANCEL.with(|v| v.set(token).unwrap());
            let _ = tx.send(work());
        })?;
    rx.await?
}
#[tokio::test]
async fn cancelled_worker_cannot_publish() {
    let (started, ready) = tokio::sync::oneshot::channel();
    let (resume, blocked) = std::sync::mpsc::channel();
    let (done, result) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(run(move || {
        started.send(()).unwrap();
        blocked.recv()?;
        done.send(checkpoint().is_err()).unwrap();
        Ok(())
    }));
    ready.await.unwrap();
    task.abort();
    assert!(task.await.is_err());
    resume.send(()).unwrap();
    assert!(result.await.unwrap());
}
