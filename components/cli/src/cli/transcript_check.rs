//! Which transcripts could move to the Home ledger. It reads the files itself,
//! beside a serving Controller, and moves nothing.

use std::collections::BTreeMap;

use clap::Args;
use serde_json::{Value, json};

use super::model_audit::{StoresArgs, open};
use crate::store::Store;
use crate::store::transcript_source::{Candidate, MOVABLE};
use crate::transcript::import;

#[derive(Args)]
pub struct TranscriptCheckArgs {
    #[command(flatten)]
    pub stores: StoresArgs,
    /// Also read every row of the sessions, as a move would. This can take
    /// minutes.
    #[arg(long)]
    pub rows: bool,
    /// Only sessions that ever used this Provider.
    #[arg(long)]
    pub provider: Option<String>,
}

#[derive(Default)]
struct Sum {
    sessions: u64,
    rows: u64,
    bytes: u64,
    largest_bytes: u64,
    ready: u64,
    reasons: BTreeMap<&'static str, u64>,
}

impl Sum {
    fn add(&mut self, one: &Candidate) {
        self.sessions += 1;
        self.rows += one.rows;
        self.bytes += one.bytes;
        self.largest_bytes = self.largest_bytes.max(one.bytes);
        self.ready += u64::from(one.reasons.is_empty());
        for reason in &one.reasons {
            *self.reasons.entry(reason).or_default() += 1;
        }
    }
}

pub async fn run(args: TranscriptCheckArgs) -> anyhow::Result<()> {
    println!("{}", check(&args).await?);
    Ok(())
}

/// Sessions are counted under all Providers that they used, joined by a comma.
/// Whether a session is idle only the Controller knows.
///
/// # Errors
/// When the stores cannot be opened or belong to a newer release.
pub async fn check(args: &TranscriptCheckArgs) -> anyhow::Result<Value> {
    let store = open(&args.stores).await?;
    let candidates = store.transcript_candidates().await?;
    let wanted = |one: &&Candidate| {
        let provider = args.provider.as_ref();
        provider.is_none_or(|provider| one.providers.contains(provider))
    };
    let mut providers: BTreeMap<String, Sum> = BTreeMap::new();
    for one in candidates.iter().filter(wanted) {
        providers
            .entry(one.providers.join(","))
            .or_default()
            .add(one);
    }
    let providers = providers.into_iter().map(|(provider, sum)| {
        let sum = json!({
            "sessions": sum.sessions, "rows": sum.rows, "bytes": sum.bytes,
            "largest_bytes": sum.largest_bytes, "ready": sum.ready, "reasons": sum.reasons,
        });
        (provider, sum)
    });
    let providers: serde_json::Map<_, _> = providers.collect();
    let mut answer = json!({
        "schema": 1,
        "movable_providers": MOVABLE,
        "providers": providers,
    });
    if args.rows {
        answer["rows"] = rows(&store, candidates.iter().filter(wanted)).await;
    }
    Ok(answer)
}

/// The sessions with a row that no import could take over. The rows of a moved
/// session are only old ones.
async fn rows(store: &Store, sessions: impl Iterator<Item = &Candidate>) -> Value {
    let (mut checked, mut refused) = (0_u64, Vec::new());
    for one in sessions.filter(|one| !one.moved) {
        checked += 1;
        if let Err(error) = import::check_rows(store, &one.session_id).await {
            refused.push(json!({"session": one.session_id, "error": format!("{error:#}")}));
        }
    }
    json!({"checked": checked, "refused": refused})
}
