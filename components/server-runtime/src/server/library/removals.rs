//! Removing folders for ever, with the pinned documents in them. Nothing calls
//! it yet. The rules and the bound are in the ledger
//! ([`removal`](crate::store::library::removal)).
use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

use anyhow::{Context as _, Result, bail};

use crate::{
    actor_ledger::Ledger,
    server::pinned_docs::folders::clear_removed_folders,
    store::Store,
    store::library::{
        LibraryCommands,
        folders::Refused,
        removal::{self, Answer, Request, Step},
        rows::{Command, Reply},
    },
};

/// Clears the pins of these folders, each with the owner of its pins. It takes
/// the lock of the pin placements.
pub type Clear = Arc<
    dyn Fn(Vec<(String, String)>) -> Pin<Box<dyn Future<Output = Result<()>> + Send>> + Send + Sync,
>;

/// For one clearing.
const LIMIT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });

/// The clearing in the place where the pins are.
#[must_use]
pub fn clear_pins(store: &Store) -> Clear {
    let store = store.clone();
    Arc::new(move |folders| {
        let store = store.clone();
        Box::pin(async move { clear_removed_folders(&store, &folders).await })
    })
}

async fn step(library: &dyn LibraryCommands, step: Step) -> Result<Answer> {
    match library.command(Command::Removal(step)).await? {
        Reply::Removal(answer) => Ok(answer),
        other => bail!("the library gave another answer: {other:?}"),
    }
}

/// Remove folders. The caller can go away meanwhile: the removal still ends.
///
/// # Errors
/// [`Refused`] with the reason for the user, or when the ledger fails. A
/// recorded removal then stays open for [`resume`].
pub async fn remove(
    library: Arc<dyn LibraryCommands>,
    operation: String,
    request: Request,
    clear: Clear,
) -> Result<Answer> {
    let removing = async move {
        let record = Step::Record {
            operation: operation.clone(),
            request,
        };
        let answer = step(&*library, record).await?;
        finish(&*library, &operation, answer, &clear).await
    };
    tokio::spawn(removing)
        .await
        .context("the removal stopped")?
}

/// At a start, and from time to time: end the removals recorded before `until`,
/// or give them up. Each time counts as an attempt.
///
/// # Errors
/// When the ledger cannot be read.
pub async fn resume(
    library: &dyn LibraryCommands,
    ledger: &Ledger,
    until_ms: i64,
    clear: &Clear,
) -> Result<()> {
    for open in ledger.read(removal::open)? {
        if open.recorded_at_ms >= until_ms {
            continue;
        }
        let ended = async {
            let answer = step(library, retry(&open.id, false)).await?;
            finish(library, &open.id, answer, clear).await
        };
        if let Err(error) = ended.await {
            tracing::error!(
                operation = open.id,
                error = format!("{error:#}"),
                "a removal of folders stays open"
            );
        }
    }
    Ok(())
}

fn retry(operation: &str, busy: bool) -> Step {
    Step::Retry {
        operation: operation.into(),
        busy,
    }
}

async fn finish(
    library: &dyn LibraryCommands,
    operation: &str,
    mut answer: Answer,
    clear: &Clear,
) -> Result<Answer> {
    loop {
        let Answer::Clear { folders, attempt } = answer else {
            if let Answer::Kept(reason) = &answer {
                tracing::warn!(operation, reason, "the folders were not removed");
            }
            return Ok(answer);
        };
        if let Ok(before) = u32::try_from(attempt - 1)
            && before > 0
        {
            tokio::time::sleep(Duration::from_millis(250) * before).await;
        }
        let cleared = tokio::time::timeout(LIMIT, clear(folders)).await;
        let error = match cleared.context("it took too long").and_then(|done| done) {
            Ok(()) => {
                let operation = operation.to_owned();
                match step(library, Step::End { operation }).await {
                    Err(error) if error.is::<Refused>() => error,
                    ended => return ended,
                }
            }
            Err(error) => error.context("clear the pinned documents"),
        };
        tracing::warn!(
            operation,
            attempt,
            error = format!("{error:#}"),
            "a removal of folders has not ended"
        );
        answer = step(library, retry(operation, error.is::<Refused>())).await?;
    }
}
