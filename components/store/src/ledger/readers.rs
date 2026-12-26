//! Temporary Store-side bridge for the registered Rust domains. The pool
//! lease never leaves this call. No view or actor gets a connection.
use crate::actor_ledger::{Connection, Ledger, LocalCas};
use anyhow::Result;

pub(crate) fn read<T>(ledger: &Ledger, rows: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
    ledger.read(rows)
}

pub(crate) async fn blocking<T: Send + 'static>(
    ledger: &Ledger,
    rows: impl FnOnce(&Connection, &LocalCas) -> Result<T> + Send + 'static,
) -> Result<T> {
    let ledger = ledger.clone();
    tokio::task::spawn_blocking(move || read(&ledger, |db| rows(db, ledger.cas()))).await?
}
