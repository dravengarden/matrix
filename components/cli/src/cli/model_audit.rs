//! What the daily model audit asks of the stores. The audit may read the files
//! itself, so this grants nothing; it only knows where the rows are.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail, ensure};
use clap::{Args, Subcommand};
use serde_json::{Value, json};

use crate::ledger_format::{self, LedgerState};
use crate::store::Store;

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
}

#[derive(Args)]
pub struct CacheFactsArgs {
    /// Database of the Controller.
    #[arg(long)]
    pub database_url: String,
    /// The Home's state directory, which has the ledger.
    #[arg(long)]
    pub home: PathBuf,
    /// Count the turns that ended at this time or later (Unix milliseconds).
    #[arg(long)]
    pub since_ms: i64,
}

pub async fn run(command: Command) -> anyhow::Result<()> {
    let Command::CacheFacts(args) = command;
    let now_ms = chrono::Utc::now().timestamp_millis();
    println!("{}", cache_facts(&args, now_ms).await?);
    Ok(())
}

/// An error when the stores cannot be opened or belong to a newer release;
/// `null` when they can, but the number is not known.
pub async fn cache_facts(args: &CacheFactsArgs, now_ms: i64) -> anyhow::Result<Value> {
    // A wrong path must not look like a Home from which nothing has moved.
    ensure!(
        args.home.is_dir(),
        "no Home state directory at {}",
        args.home.display()
    );
    match ledger_format::inspect(&args.home) {
        LedgerState::Missing | LedgerState::Unused | LedgerState::InUse(_) => {}
        LedgerState::TooNew(reason) => bail!("this release cannot read the ledger: {reason}"),
        LedgerState::Unreadable(reason) => bail!("the ledger cannot be read: {reason}"),
    }
    // It reads no artifact and creates no directory for them.
    let artifacts = Path::new("artifacts").to_owned();
    let store = Store::connect_read_only(&args.database_url, artifacts)
        .await
        .context("opening the database read-only")?;
    store.locate_transcripts(args.home.clone()).await?;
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
