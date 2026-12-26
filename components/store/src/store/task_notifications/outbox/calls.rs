//! The call actor shares the Store's placement decision. Never wait for a
//! placement lock on the ledger writer. A choice may itself need that writer.
use super::*;
use crate::{
    store::{
        ledger_place::{Places, Source},
        managed_calls::ledger::CallTables,
        notices::moving::WORK,
    },
    task_notifications::Occurrence,
};
use std::sync::{Arc, OnceLock, Weak};

#[derive(Clone, Default)]
pub struct CallOutbox(Arc<OnceLock<Weak<Places>>>);

impl CallOutbox {
    pub fn connect(&self, store: &Store) {
        let _ = self.0.set(Arc::downgrade(&store.moved));
    }

    fn checked<T>(&self, db: &Connection, run: impl FnOnce() -> Result<T>) -> Result<T> {
        let places = self
            .0
            .get()
            .and_then(Weak::upgrade)
            .context("outbox disconnected")?;
        let place = places.outbox.source().context("outbox moving")?;
        let Source::Home(home) = &*place else {
            bail!("outbox unavailable")
        };
        home.check_join::<Outbox>(db)?;
        delivery_present(db)?;
        run()
    }

    #[must_use]
    pub fn ready(&self, db: &Connection) -> bool {
        self.checked(db, || Ok(())).is_ok()
    }

    /// Join the terminal revision. An already retained or taken key succeeds.
    pub fn accept(
        &self,
        tx: &CoreTx<'_, CallTables>,
        owner: &str,
        end: &Occurrence,
        now: i64,
    ) -> Result<()> {
        self.checked(tx, || {
            access::accept(&tx.of::<Outbox>(), owner, end, now)?;
            Ok(())
        })
    }
}

pub(super) fn work_absent(db: &Connection) -> Result<()> {
    for name in WORK {
        ensure!(
            says(db, &format!("core_{name}_moved"))? != Some(true),
            "return WORK before the outbox"
        );
    }
    Ok(())
}

impl Store {
    pub(super) async fn require_work_in_main(&self, ledger: &Ledger) -> Result<()> {
        for name in WORK {
            ensure!(
                self.mark(name).await?.is_none(),
                "return WORK before the outbox"
            );
        }
        let look = ledger.clone();
        tokio::task::spawn_blocking(move || look.read(work_absent)).await?
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn prepare_call_outbox_for_test(&self, home: &Path, ledger: &Ledger) -> Result<()> {
        let floor = home.join("test-outbox-floor");
        std::fs::write(
            &floor,
            serde_json::json!({"schema":1,"readerSchema":Outbox::FORMAT}).to_string(),
        )?;
        self.move_notifications_for_test(ledger, &floor).await?;
        self.move_outbox_as(home, ledger, &floor, &[ledger_format::OUTBOX])
            .await
    }
}

/// Holding a finished call is not a failed delivery. Keep its original wake
/// without spending any attempts while the outbox awaits a restore decision.
#[derive(Debug)]
pub struct AwaitingChoice;

impl std::fmt::Display for AwaitingChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the call is waiting for its notification outbox")
    }
}

impl std::error::Error for AwaitingChoice {}

#[cfg(any(test, feature = "test-support"))]
impl Store {
    pub async fn dispute_call_outbox_for_test(&self) -> Result<()> {
        self.set_moved_mark::<Outbox>(Some("moved:old")).await
    }

    pub fn may_write_outbox_for_test(&self) {
        self.moved.write_formats(&[ledger_format::OUTBOX]);
    }
}
