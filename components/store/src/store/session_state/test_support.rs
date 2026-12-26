//! Two on-disk stores and the Machine observations kept outside them.
use crate::{
    actor_ledger::Ledger,
    store::{Store, by_session::choice_tests::start, fixtures::session},
};
use anyhow::Result;

#[derive(Default)]
pub(in crate::store) struct Worker {
    pub position: u64,
    pub starts: Vec<i64>,
    pub frames: Vec<(i64, String)>,
}

impl Worker {
    pub fn start(&mut self, now: i64) {
        self.starts.push(now);
    }

    pub fn send(&mut self, now: i64, message: &str) {
        self.frames.push((now, message.to_owned()));
        self.position += 1;
    }
}

pub(in crate::store) struct Pair {
    pub store: Store,
    pub ledger: Ledger,
    pub dir: tempfile::TempDir,
    pub clock_ms: i64,
    pub worker: Worker,
    pub claim: Option<String>,
}

impl Pair {
    pub async fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let (store, ledger) = start(dir.path()).await;
        let mut row = session("sample");
        row.title = "stale".into();
        store.insert_session(&row).await?;
        Ok(Self {
            store,
            ledger,
            dir,
            clock_ms: 100,
            worker: Worker::default(),
            claim: None,
        })
    }

    pub async fn restart(self) -> Self {
        let Self {
            store,
            ledger,
            dir,
            clock_ms,
            worker,
            claim,
        } = self;
        drop((store, ledger));
        let (store, ledger) = start(dir.path()).await;
        Self {
            store,
            ledger,
            dir,
            clock_ms,
            worker,
            claim,
        }
    }
}
