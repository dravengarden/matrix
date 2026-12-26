//! The owner thread runs supervision and owns destruction of the runtime.
use super::super::*;
use super::claim::{ActiveClaim, PurgeClaims};
use super::writer::{WriterControl, WriterWork};
use super::{FatalPersistenceTeardown, NativeGc, REAP, WRITER_DRAIN};
use crate::core_security::ControllerLock;
use parking_lot::Mutex;
use std::future::Future;
use std::sync::atomic::AtomicBool;
use std::task::{Context, Poll, Wake, Waker};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

// The caller starts waiting before the owner starts its wall-clock watchdog.
// Allow the stop handoff and its report without extending the owner's drain
// or reap budgets.
const OWNER_REPORT_GRACE: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stop {
    Running,
    Gc,
    Drain,
    Abort,
}

struct Control {
    requests: watch::Sender<Stop>,
    gc: Mutex<Option<JoinHandle<()>>>,
    gc_stop: Arc<AtomicBool>,
    claims: PurgeClaims,
    #[cfg(test)]
    gc_handoff_delay: Mutex<Duration>,
}

impl Control {
    fn request(&self, stop: Stop) {
        // Serialize closure with registration of the main-runtime GC and
        // the startup writer grant. The first sweep is gated on registration.
        let gc = self.gc.lock();
        self.gc_stop.store(true, Ordering::Release);
        self.claims.close();
        self.requests.send_if_modified(|current| {
            if *current >= stop {
                return false;
            }
            *current = stop;
            true
        });
        drop(gc);
    }
}

#[derive(Clone, Copy, Default)]
struct Progress {
    gc_stopped: bool,
    destroying: bool,
    reaped: bool,
    fatal: Option<FatalPersistenceTeardown>,
}

pub(super) struct Domain {
    control: Arc<Control>,
    writer: WriterControl,
    ready: oneshot::Receiver<std::io::Result<()>>,
    start: Option<oneshot::Sender<()>>,
    started: oneshot::Receiver<()>,
    progress: watch::Receiver<Progress>,
    thread: Option<thread::JoinHandle<anyhow::Result<()>>>,
}

struct Startup {
    ready: oneshot::Sender<std::io::Result<()>>,
    grant: oneshot::Receiver<()>,
    started: oneshot::Sender<()>,
}

impl Domain {
    pub(super) fn launch(
        lock: Arc<ControllerLock>,
        writer: WriterWork,
        gc_stop: Arc<AtomicBool>,
    ) -> std::io::Result<Self> {
        Self::launch_with(lock, writer, gc_stop, build_runtime)
    }

    fn launch_with(
        lock: Arc<ControllerLock>,
        writer: WriterWork,
        gc_stop: Arc<AtomicBool>,
        construct: fn() -> std::io::Result<tokio::runtime::Runtime>,
    ) -> std::io::Result<Self> {
        let (requests, _) = watch::channel(Stop::Running);
        let control = Arc::new(Control {
            requests,
            gc: Mutex::new(None),
            gc_stop,
            claims: PurgeClaims::default(),
            #[cfg(test)]
            gc_handoff_delay: Mutex::new(Duration::ZERO),
        });
        let (ready_tx, ready) = oneshot::channel();
        let (start, grant) = oneshot::channel();
        let (started_tx, started) = oneshot::channel();
        let (progress_tx, progress) = watch::channel(Progress::default());
        let owner_control = control.clone();
        let writer_control = writer.control.clone();
        let thread = thread::Builder::new()
            .name("matrix-persistence-owner".into())
            .spawn(move || {
                let startup = Startup {
                    ready: ready_tx,
                    grant,
                    started: started_tx,
                };
                let result = run_owner(&owner_control, writer, startup, &progress_tx, construct);
                drop(lock);
                progress_tx.send_modify(|p| p.reaped = true);
                result
            })?;
        Ok(Self {
            control,
            writer: writer_control,
            ready,
            start: Some(start),
            started,
            progress,
            thread: Some(thread),
        })
    }

    pub(super) async fn start(&mut self) -> anyhow::Result<()> {
        (&mut self.ready)
            .await
            .context("persistence runtime handshake")??;
        self.start
            .take()
            .context("persistence start already granted")?
            .send(())
            .map_err(|()| anyhow::anyhow!("persistence runtime stopped before start"))?;
        (&mut self.started)
            .await
            .context("starting isolated store writer")?;
        Ok(())
    }

    pub(super) fn spawn_gc(&self, sweeper: NativeGc, delay: Duration) -> anyhow::Result<()> {
        let mut gc = self.control.gc.lock();
        anyhow::ensure!(
            gc.is_none() && !self.control.gc_stop.load(Ordering::Acquire),
            "native GC admission is closed or already registered"
        );
        let (start, ready) = oneshot::channel();
        let stop = self.control.gc_stop.clone();
        let claims = self.control.claims.clone();
        #[cfg(test)]
        let observation = crate::store::SqliteExecutionScope::capture();
        *gc = Some(tokio::spawn(async move {
            if ready.await.is_ok() {
                let work = native_conversation_gc::run(sweeper, stop, Some(claims), delay);
                #[cfg(test)]
                let work = observation.run(work);
                work.await;
            }
        }));
        // The handle is now owned by the domain even if the main caller is
        // dropped immediately after this function returns.
        let _ = start.send(());
        Ok(())
    }

    pub(super) async fn stop_gc(&mut self) -> anyhow::Result<()> {
        self.control.request(Stop::Gc);
        self.wait(REAP + OWNER_REPORT_GRACE, |p| p.gc_stopped || p.destroying)
            .await
            .map(drop)
    }

    pub(super) async fn finish(&mut self) -> anyhow::Result<()> {
        if self.thread.is_none() {
            return Ok(());
        }
        // On early startup failure there may be no writer to drain.
        self.start.take();
        self.stop_gc().await?;
        self.control.request(Stop::Drain);
        self.wait(WRITER_DRAIN + REAP + OWNER_REPORT_GRACE, |p| p.destroying)
            .await?;
        self.wait(REAP, |p| p.reaped).await?;
        let owner = self.thread.take().expect("retained owner");
        // The domain reports reaped after Runtime::drop. Thread joining is
        // still kept off the primary runtime's async workers.
        tokio::task::spawn_blocking(move || {
            owner
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        })
        .await
        .context("joining persistence owner thread")?
    }

    async fn wait(
        &mut self,
        deadline: Duration,
        condition: impl Fn(&Progress) -> bool,
    ) -> anyhow::Result<Progress> {
        let observed = tokio::time::timeout(
            deadline,
            self.progress
                .wait_for(|p| p.fatal.is_some() || condition(p)),
        )
        .await;
        match observed {
            Ok(Ok(progress)) => {
                if let Some(fatal) = progress.fatal {
                    return Err(fatal.into());
                }
                Ok(*progress)
            }
            Ok(Err(_)) | Err(_) => {
                self.control.request(Stop::Abort);
                self.writer.begin_shutdown();
                self.writer
                    .fail("persistence owner did not report teardown");
                Err(FatalPersistenceTeardown::Owner.into())
            }
        }
    }

    pub(super) fn failed(&self) -> bool {
        self.writer.failed()
    }

    #[cfg(test)]
    pub(super) fn construction_failure(
        lock: Arc<ControllerLock>,
        writer: WriterWork,
        gc_stop: Arc<AtomicBool>,
    ) -> std::io::Result<Self> {
        Self::launch_with(lock, writer, gc_stop, || {
            Err(std::io::Error::other(
                "fixture runtime construction failure",
            ))
        })
    }

    #[cfg(test)]
    pub(super) fn register_fixture_gc(&self, task: JoinHandle<()>) {
        let mut gc = self.control.gc.lock();
        assert!(gc.is_none());
        assert!(!self.control.gc_stop.load(Ordering::Acquire));
        *gc = Some(task);
    }

    #[cfg(test)]
    pub(super) fn delay_fixture_gc_handoff(&self, delay: Duration) {
        *self.control.gc_handoff_delay.lock() = delay;
    }

    #[cfg(test)]
    pub(super) fn reaped_witness(&self) -> impl Future<Output = ()> + use<> {
        let mut progress = self.progress.clone();
        async move {
            progress.wait_for(|state| state.reaped).await.unwrap();
        }
    }

    #[cfg(test)]
    pub(super) fn claims(&self) -> PurgeClaims {
        self.control.claims.clone()
    }
}

impl Drop for Domain {
    fn drop(&mut self) {
        if self.thread.is_some() && !self.progress.borrow().reaped {
            self.control.request(Stop::Abort);
            self.writer.close_admission();
        }
    }
}

fn build_runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("matrix-persistence")
        // The store writer nests deeper than other tasks. An overflow ends the process.
        .thread_stack_size(8 * 1024 * 1024)
        .enable_all()
        .build()
}

fn run_owner(
    control: &Control,
    writer: WriterWork,
    startup: Startup,
    progress: &watch::Sender<Progress>,
    construct: fn() -> std::io::Result<tokio::runtime::Runtime>,
) -> anyhow::Result<()> {
    let runtime = match construct() {
        Ok(runtime) => runtime,
        Err(error) => {
            writer.control.begin_shutdown();
            writer
                .control
                .fail("persistence runtime construction failed");
            let _ = startup.ready.send(Err(error));
            progress.send_modify(|p| p.destroying = true);
            return Ok(());
        }
    };
    let writer_control = writer.control.clone();
    let task = start_writer(control, writer, startup, &runtime);
    let result = match task {
        Some(task) => supervise(control, task, &writer_control, progress, &runtime),
        None => {
            writer_control.begin_shutdown();
            writer_control.fail("persistence startup ended before writer start");
            Ok(())
        }
    };
    progress.send_modify(|p| p.destroying = true);
    drop(runtime);
    result
}

fn start_writer(
    control: &Control,
    writer: WriterWork,
    startup: Startup,
    runtime: &tokio::runtime::Runtime,
) -> Option<JoinHandle<()>> {
    startup.ready.send(Ok(())).ok()?;
    startup.grant.blocking_recv().ok()?;
    let _gc = control.gc.lock();
    if control.gc_stop.load(Ordering::Acquire) {
        return None;
    }
    let writer = writer.spawn(runtime.handle());
    let _ = startup.started.send(());
    Some(writer)
}

fn supervise(
    control: &Control,
    writer: JoinHandle<()>,
    writer_control: &WriterControl,
    progress: &watch::Sender<Progress>,
    runtime: &tokio::runtime::Runtime,
) -> anyhow::Result<()> {
    let mut requests = control.requests.subscribe();
    let mut claim = None;
    runtime.block_on(run_claims(&control.claims, &mut requests, &mut claim));
    #[cfg(test)]
    {
        let delay = *control.gc_handoff_delay.lock();
        thread::sleep(delay);
    }
    let mut gc = control.gc.lock().take();
    if let Some(task) = &gc {
        task.abort();
    }
    if let Some(task) = &claim {
        task.cancel_if_requested(&control.claims);
    }
    if wait_on_owner(reap_gc(&mut gc, &mut claim, &control.claims), REAP).is_none() {
        let fatal = FatalPersistenceTeardown::NativeGc;
        writer_control.begin_shutdown();
        writer_control.fail("native GC or claim could not be reaped");
        writer.abort();
        progress.send_modify(|p| p.fatal = Some(fatal));
        // Keep all handles and the Controller lock until real exit. The
        // top-level process receives the fatal result independently.
        futures::executor::block_on(async {
            let (_, joined) = tokio::join!(reap_gc(&mut gc, &mut claim, &control.claims), writer);
            let _ = writer_control.joined(joined);
        });
        return Err(fatal.into());
    }
    progress.send_modify(|p| p.gc_stopped = true);
    let stop = runtime.block_on(async {
        requests
            .wait_for(|s| *s >= Stop::Drain)
            .await
            .map_or(Stop::Abort, |s| *s)
    });
    stop_writer(writer, writer_control, progress, stop)
}

async fn run_claims(
    claims: &PurgeClaims,
    requests: &mut watch::Receiver<Stop>,
    active: &mut Option<ActiveClaim>,
) {
    while *requests.borrow_and_update() == Stop::Running {
        if active.is_none() {
            *active = claims.start_pending();
        }
        if let Some(task) = active.as_ref() {
            task.cancel_if_requested(claims);
        }
        tokio::select! {
            biased;
            stop = requests.changed() => {
                if stop.is_err() { break; }
            }
            result = async { active.as_mut().expect("active claim").join().await }, if active.is_some() => {
                active.take().expect("joined claim").settle(claims, result);
            }
            () = claims.changed() => {}
        }
    }
}

async fn reap_gc(
    gc: &mut Option<JoinHandle<()>>,
    claim: &mut Option<ActiveClaim>,
    claims: &PurgeClaims,
) {
    tokio::join!(
        async {
            if let Some(task) = gc.as_mut() {
                let joined = task.await;
                gc.take();
                if let Err(error) = joined
                    && error.is_panic()
                {
                    tracing::error!("native conversation GC task panicked");
                }
            }
        },
        async {
            if let Some(task) = claim.as_mut() {
                let joined = task.join().await;
                claim.take().expect("joined claim").settle(claims, joined);
            }
        },
    );
}

fn stop_writer(
    mut writer: JoinHandle<()>,
    control: &WriterControl,
    progress: &watch::Sender<Progress>,
    stop: Stop,
) -> anyhow::Result<()> {
    control.begin_shutdown();
    let reason = if stop == Stop::Abort {
        "store writer interrupted during Controller teardown"
    } else if let Some(result) = wait_on_owner(&mut writer, WRITER_DRAIN) {
        return control.joined(result);
    } else {
        "store writer drain deadline expired"
    };
    control.fail(reason);
    writer.abort();
    if wait_on_owner(&mut writer, REAP).is_none() {
        let fatal = FatalPersistenceTeardown::Writer;
        progress.send_modify(|p| p.fatal = Some(fatal));
        let _ = futures::executor::block_on(writer);
        return Err(fatal.into());
    }
    anyhow::bail!(reason)
}

struct ThreadWake(thread::Thread);

impl Wake for ThreadWake {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

// These futures only join retained tasks. The deadline must tick even if
// both persistence workers are stuck inside a synchronous call.
fn wait_on_owner<F: Future>(future: F, budget: Duration) -> Option<F::Output> {
    let until = Instant::now() + budget;
    let waker = Waker::from(Arc::new(ThreadWake(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        if let Poll::Ready(result) = future.as_mut().poll(&mut cx) {
            return Some(result);
        }
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        thread::park_timeout(remaining);
    }
}
