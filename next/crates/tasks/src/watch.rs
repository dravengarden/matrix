//! Work that is due at a time or when somebody rings, whatever the runtime does.
use std::{
    fmt, io,
    sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError},
    time::Duration,
};

/// When the work is to be done again. A ring is never later than that.
#[derive(Clone, Copy, Debug)]
pub enum Next {
    After(Duration),
    Ring,
    Never,
}

/// Rings once more, unless it rang already. The watch ends with the last one.
#[derive(Clone, Debug)]
pub struct Signal(Way);

#[derive(Clone, Debug)]
enum Way {
    Thread(SyncSender<()>),
    Task(tokio::sync::mpsc::Sender<()>),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Ended;
impl fmt::Display for Ended {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        "the watch has ended".fmt(f)
    }
}
impl std::error::Error for Ended {}

impl Signal {
    /// A signal and the place where it rings, for who waits there himself.
    pub fn pair() -> (Self, Receiver<()>) {
        let (way, rings) = mpsc::sync_channel(1);
        (Self(Way::Thread(way)), rings)
    }
    pub fn ring(&self) -> Result<(), Ended> {
        use tokio::sync::mpsc::error::TrySendError as Task;
        match &self.0 {
            Way::Thread(way) => match way.try_send(()) {
                Ok(()) | Err(TrySendError::Full(())) => Ok(()),
                Err(TrySendError::Disconnected(())) => Err(Ended),
            },
            Way::Task(way) => match way.try_send(()) {
                Ok(()) | Err(Task::Full(())) => Ok(()),
                Err(Task::Closed(())) => Err(Ended),
            },
        }
    }
}

/// Does `work` when `first` is due, and then as it says each time.
pub fn watch(
    name: &str,
    first: Next,
    mut work: impl FnMut() -> Next + Send + 'static,
) -> io::Result<Signal> {
    let mut next = first;
    if clock::Clock::current().is_simulated() {
        let (way, mut rings) = tokio::sync::mpsc::channel(1);
        crate::spawn(async move {
            loop {
                let rang = match next {
                    Next::After(wait) => clock::timeout(wait, rings.recv()).await,
                    Next::Ring => Ok(rings.recv().await),
                    Next::Never => return,
                };
                if rang == Ok(None) {
                    return;
                }
                next = work();
            }
        });
        return Ok(Signal(Way::Task(way)));
    }
    let (signal, rings) = Signal::pair();
    crate::named(name, move || {
        loop {
            let rang = match next {
                Next::After(wait) => clock::recv_timeout(&rings, wait),
                Next::Ring => rings.recv().map_err(Into::into),
                Next::Never => return,
            };
            if rang == Err(RecvTimeoutError::Disconnected) {
                return;
            }
            next = work();
        }
    })?;
    Ok(signal)
}
