//! The two files that the witness needs for the next commit, made durable
//! before anyone asks for it. A new file costs a commit of the file system,
//! which also writes what others left there. That is not paid in a turn.
use crate::line::Line;
use anyhow::Result;
use clock::Condvar;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tasks::Thread;
use tempfile::TempPath;

/// The generation before and after the next commit.
#[derive(Clone)]
pub(crate) struct Stamps {
    pub(crate) old: Vec<u8>,
    pub(crate) new: Vec<u8>,
}

/// Both names, and then only the new one.
pub(crate) struct Ready {
    pub(crate) stamps: Stamps,
    pub(crate) pair: TempPath,
    pub(crate) next: TempPath,
}

#[derive(Default)]
struct State {
    wish: Option<Stamps>,
    ready: Option<Ready>,
    stop: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    ring: Condvar,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) struct Ahead {
    shared: Arc<Shared>,
    thread: Option<Thread<()>>,
}

/// One name for each, so that a killed service leaves two files at most.
fn file(witness: &Path, end: &str, bytes: &[u8]) -> Result<TempPath> {
    let mut name = witness.as_os_str().to_os_string();
    name.push(end);
    let path = PathBuf::from(name);
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let mut file = std::fs::File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    let path = TempPath::try_from_path(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(path)
}

fn prepare(witness: &Path, stamps: Stamps) -> Result<Ready> {
    Ok(Ready {
        pair: file(
            witness,
            ".pair",
            &[stamps.old.as_slice(), &stamps.new].concat(),
        )?,
        next: file(witness, ".next", &stamps.new)?,
        stamps,
    })
}

impl Ahead {
    pub(crate) fn start(witness: PathBuf, line: Arc<Line>) -> Result<Self> {
        let shared = Arc::new(Shared::default());
        let hears = shared.clone();
        let thread = tasks::named("ledger-witness", move || run(&witness, &line, &hears))?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    /// After a commit, for the one that follows.
    pub(crate) fn wish(&self, stamps: Stamps) {
        self.shared.state().wish = Some(stamps);
        self.shared.ring.notify_all();
    }

    /// Nothing if it is not done yet. The writer then makes its own.
    pub(crate) fn take(&self, old: &[u8]) -> Option<Ready> {
        let mut state = self.shared.state();
        state.wish = None;
        state.ready.take().filter(|r| r.stamps.old == old)
    }

    #[cfg(test)]
    pub(crate) fn settled(&self) -> bool {
        let state = self.shared.state();
        state.ready.is_some() && state.wish.is_none()
    }
}

impl Ahead {
    /// From here on the writer makes its own.
    pub(crate) fn end(&mut self) {
        self.shared.state().stop = true;
        self.shared.ring.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.shared.state().ready = None;
    }
}

impl Drop for Ahead {
    fn drop(&mut self) {
        self.end();
    }
}

fn run(witness: &Path, line: &Line, shared: &Shared) {
    loop {
        let wish = {
            let mut state = shared.state();
            loop {
                if state.stop {
                    return;
                }
                if let Some(wish) = state.wish.take() {
                    // Going, it takes its files away. The new ones have their names.
                    state.ready = None;
                    break wish;
                }
                state = (shared.ring).wait(state);
            }
        };
        // A writer that waits already would not find it in time.
        if line.waiting() > 0 {
            continue;
        }
        // Without space or a descriptor the writer itself tries and refuses.
        if let Ok(ready) = prepare(witness, wish) {
            shared.state().ready = Some(ready);
        }
    }
}
