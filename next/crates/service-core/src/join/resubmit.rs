//! A negative lookup is only evidence within the same released ledger.
//! Bind an ordinary browser prompt to the history visible before Send.
use super::*;
use rusqlite::Transaction;
use sha2::{Digest, Sha256};

pub(super) fn running(state: &Value) -> bool {
    state["cursor"]["stopped"] == false
        && state["paused_by_stop"] != true
        && state["cursor"]["stop_id"].is_null()
}

impl Joined {
    pub(super) fn fence(&self, tx: &Transaction<'_>, session: &str) -> Result<String> {
        let reg = Self::registration_in(tx, session)?.context("missing session")?;
        ensure!(
            (matches!(reg.provider.as_str(), "codex" | "antigravity")
                || machine_link::vendor(&reg.provider) == Some(machine_link::Vendor::Anthropic))
                && !manage::resting(tx, session)?
                && pausing::mark(tx, session)?.is_none()
                && end::hold_reasons(tx, &self.account_scope())?.is_empty(),
            "not accepted: manual retry required"
        );
        let generation: Vec<u8> = tx.query_row(
            "SELECT coalesce((SELECT generation FROM reviews ORDER BY rowid DESC LIMIT 1),x'') FROM home WHERE blocked=0",
            [],|r|r.get(0))?;
        let pause: Option<String> = tx.query_row(
            "SELECT (SELECT operation FROM service_reviews WHERE session=? AND input_id IN ('pause','trash') ORDER BY rowid DESC LIMIT 1)",
            [session],|r|r.get(0))?;
        let bytes = serde_json::to_vec(&(session, reg, generation, pause))?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }
}
