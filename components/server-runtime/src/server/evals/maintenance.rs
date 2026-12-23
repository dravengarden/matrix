use anyhow::Result;

use super::vela::LANE;
use crate::config::{Handle, schema::EVALS_RAW_RETENTION_DAYS};
use crate::store::{
    Store,
    eval_facts::{EVAL_DAY_MS, EVAL_PRUNE_BATCH},
};

/// Projectors and the usage windows read the account windows from here.
const ACCOUNT_WINDOW_DAYS: i64 = 90;

/// Deletes facts that Vela has and that are older than the setting, and old
/// account windows.
pub(in crate::server) async fn prune(store: &Store, config: &Handle) -> Result<()> {
    if !store.evals_mode().enabled() {
        return Ok(());
    }
    let now = chrono::Utc::now().timestamp_millis();
    let facts = now - config.get(&EVALS_RAW_RETENTION_DAYS) * EVAL_DAY_MS;
    while store.prune_sent_eval_facts(LANE, facts).await? == EVAL_PRUNE_BATCH as u64 {
        tokio::task::yield_now().await;
    }
    let windows = now - ACCOUNT_WINDOW_DAYS * EVAL_DAY_MS;
    while store.prune_eval_account_windows_before(windows).await? == EVAL_PRUNE_BATCH as u64 {
        tokio::task::yield_now().await;
    }
    Ok(())
}
