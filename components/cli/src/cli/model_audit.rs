//! What the daily model audit asks of the stores. The audit may read the files
//! itself, so this grants nothing; it only knows where the rows are.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail, ensure};
use clap::{Args, Subcommand};
use serde_json::{Value, json};

use crate::ledger_format::{self, LedgerState};
use crate::store::Store;

mod calls;
mod events;
pub use calls::{CompletedCallsArgs, completed_calls};
pub use events::moved_events;

/// The cache fact of a turn is written after the turn, so the newest turns may
/// still lack theirs.
const SETTLED_AFTER_MS: i64 = 5 * 60 * 1_000;

#[derive(Subcommand)]
pub enum Command {
    /// Count the turns of moved sessions that lack their cache facts.
    ///
    /// Prints `moved_turns_without_facts`: 0 when the facts are complete, `null`
    /// when a transcript cannot be read. Turns of the last five minutes are left
    /// out. This reads the transcript of every moved session.
    CacheFacts(CacheFactsArgs),
    /// Local report inputs for sessions whose main-store events may be stale.
    MovedEvents(StoresArgs),
    /// Anonymous request counts and token measurements for a provider.
    Usage(UsageArgs),
    /// Print a page of the completed calls: what was run and what it cost.
    ///
    /// No instruction, result text, path or ID of a call or session is printed.
    /// `next` is the `--after` of the next page, `null` on the last one.
    CompletedCalls(CompletedCallsArgs),
}

/// Where the Controller keeps its state.
#[derive(Args)]
pub struct StoresArgs {
    /// Database of the Controller.
    #[arg(long)]
    pub database_url: String,
    /// The Home's state directory, which has the ledger.
    #[arg(long)]
    pub home: PathBuf,
}

#[derive(Args)]
pub struct CacheFactsArgs {
    #[command(flatten)]
    pub stores: StoresArgs,
    /// Count the turns that ended at this time or later (Unix milliseconds).
    #[arg(long)]
    pub since_ms: i64,
}

#[derive(Args)]
pub struct UsageArgs {
    #[command(flatten)]
    pub window: CacheFactsArgs,
    #[arg(long)]
    pub provider: String,
}

pub async fn run(command: Command) -> anyhow::Result<()> {
    let answer = match command {
        Command::CacheFacts(args) => {
            cache_facts(&args, chrono::Utc::now().timestamp_millis()).await?
        }
        Command::MovedEvents(args) => moved_events(&args).await?,
        Command::Usage(args) => {
            let store = open(&args.window.stores).await?;
            let since = args.window.since_ms;
            let rows = store
                .audit_usage(&args.window.stores.home, &args.provider, since)
                .await?;
            json!({"since_ms": since, "provider":args.provider, "rows":rows})
        }
        Command::CompletedCalls(args) => completed_calls(&args).await?,
    };
    println!("{answer}");
    Ok(())
}

/// Open both stores read-only. A ledger that needs a newer release is refused:
/// it may have rows that this one does not look for.
pub(super) async fn open(stores: &StoresArgs) -> anyhow::Result<Store> {
    // A wrong path must not look like a Home from which nothing has moved.
    ensure!(
        stores.home.is_dir(),
        "no Home state directory at {}",
        stores.home.display()
    );
    match ledger_format::inspect(&stores.home) {
        LedgerState::Missing | LedgerState::Unused | LedgerState::InUse(_) => {}
        LedgerState::TooNew(reason) => bail!("this release cannot read the ledger: {reason}"),
        LedgerState::Unreadable(reason) => bail!("the ledger cannot be read: {reason}"),
    }
    // It reads no artifact and creates no directory for them.
    let artifacts = Path::new("artifacts").to_owned();
    let store = Store::connect_read_only(&stores.database_url, artifacts)
        .await
        .context("opening the database read-only")?;
    store.locate_transcripts(stores.home.clone()).await?;
    Ok(store)
}

/// An error when the stores cannot be opened or belong to a newer release;
/// `null` when they can, but the number is not known.
pub async fn cache_facts(args: &CacheFactsArgs, now_ms: i64) -> anyhow::Result<Value> {
    let store = open(&args.stores).await?;
    let until_ms = now_ms - SETTLED_AFTER_MS;
    let missing = match store
        .moved_turns_without_facts(args.since_ms, until_ms)
        .await
    {
        Ok(missing) => Some(missing),
        Err(error) => {
            eprintln!("the turns without cache facts are unknown: {error:#}");
            None
        }
    };
    Ok(json!({
        "since_ms": args.since_ms,
        "until_ms": until_ms,
        "moved_turns_without_facts": missing,
    }))
}
