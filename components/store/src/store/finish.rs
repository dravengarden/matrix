//! The end of a change that others must not miss: a lease of the accounts, or the count
//! of the changes of the holds, lives until it is known what became of the commit.
//!
//! A database goes on with a commit that was handed to it, also when the one who asked is
//! gone. So the commit runs in a task of its own that has the guards. Before that a caller
//! who is gone changes nothing, because its transaction is rolled back.
use super::observed_sql as sql;
use anyhow::{Result, bail};
use sqlx::{Database, Transaction};
use tracing::Instrument as _;

/// Do `work` to its end, whoever waits for it, and only then let `guards` go.
pub(in crate::store) async fn finish<T: Send + 'static>(
    guards: impl Send + 'static,
    work: impl Future<Output = Result<T>> + Send + 'static,
) -> Result<T> {
    let scope = sqlite_observe::ExecutionScope::capture();
    #[cfg(any(test, feature = "test-support"))]
    let work = {
        let latch = super::fixtures::SqliteWriteLatch::current();
        let work = async move {
            super::fixtures::SqliteWriteLatch::pause("finish").await;
            work.await
        };
        let work = super::fixtures::SqliteWriteLatch::scope_optional(latch, work);
        super::preferences::faults::carried(work)
    };
    let task = async move {
        let _guards = guards;
        scope.run(work).await
    };
    match tokio::spawn(task.in_current_span()).await {
        Ok(done) => done,
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Err(_) => bail!("the process stops, and nobody knows whether the change was made"),
    }
}

/// Commit and let `guards` go afterwards. They were taken before `tx` began.
#[track_caller]
pub(in crate::store) fn commit<D: Database>(
    tx: Transaction<'static, D>,
    guards: impl Send + 'static,
) -> impl Future<Output = Result<()>> {
    let commit = sql::commit(tx);
    finish(guards, async move { Ok(commit.await?) })
}
