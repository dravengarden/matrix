//! Blocking filesystem calls can outlive the shutdown deadline. Detached
//! workers never own a DB handle and lose publication authority on drop.
use anyhow::{Result, ensure};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Instant;
use tokio::sync::watch;

#[derive(Clone)]
pub(super) struct Shutdown(watch::Sender<Option<Instant>>);
impl Default for Shutdown {
    fn default() -> Self {
        Self(watch::Sender::new(None))
    }
}
impl Shutdown {
    pub fn close(&self, deadline: Instant) {
        self.0.send_replace(Some(deadline));
    }
    pub async fn closed(&self) {
        let mut rx = self.0.subscribe();
        let _ = rx.wait_for(Option::is_some).await;
    }
    fn cancelled(&self, draining: bool) -> bool {
        self.0
            .borrow()
            .is_some_and(|deadline| !draining || Instant::now() >= deadline)
    }
}
struct Worker {
    cancelled: Arc<AtomicBool>,
    shutdown: Shutdown,
    draining: bool,
}
thread_local! {
    static CANCEL: std::cell::OnceCell<Worker> = const { std::cell::OnceCell::new() };
}
struct Guard(Arc<AtomicBool>);
impl Drop for Guard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}
pub(super) fn checkpoint() -> Result<()> {
    ensure!(
        !CANCEL.with(|v| v.get().is_some_and(
            |c| c.cancelled.load(Ordering::Acquire) || c.shutdown.cancelled(c.draining)
        )),
        "export cancelled"
    );
    Ok(())
}
pub(super) async fn run<T: Send + 'static>(
    shutdown: Shutdown,
    draining: bool,
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let guard = Guard(Arc::default());
    let token = guard.0.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("portolan-export".into())
        .spawn(move || {
            CANCEL.with(|v| {
                assert!(
                    v.set(Worker {
                        cancelled: token,
                        shutdown,
                        draining
                    })
                    .is_ok()
                )
            });
            let _ = tx.send(checkpoint().and_then(|()| work()));
        })?;
    rx.await?
}
#[tokio::test]
async fn cancelled_worker_cannot_publish() {
    let (started, ready) = tokio::sync::oneshot::channel();
    let (resume, blocked) = std::sync::mpsc::channel();
    let (done, result) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(run(Shutdown::default(), false, move || {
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

#[tokio::test]
async fn shutdown_revokes_running_requests_and_expired_drain() {
    for draining in [false, true] {
        let shutdown = Shutdown::default();
        let (started, ready) = tokio::sync::oneshot::channel();
        let (resume, blocked) = std::sync::mpsc::channel();
        let worker = tokio::spawn(run(shutdown.clone(), draining, move || {
            started.send(()).unwrap();
            blocked.recv()?;
            checkpoint()
        }));
        ready.await.unwrap();
        let deadline = if draining {
            Instant::now()
        } else {
            Instant::now() + std::time::Duration::from_secs(10)
        };
        shutdown.close(deadline);
        resume.send(()).unwrap();
        assert!(worker.await.unwrap().is_err());
        assert_eq!(run(shutdown, true, || Ok(())).await.is_ok(), !draining);
    }
}
