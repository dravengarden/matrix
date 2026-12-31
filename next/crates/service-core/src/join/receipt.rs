//! Wire shapes of durable service review receipts. Keep byte equality for retries.
use super::Principal;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Control {
    EndAnyway,
    Dismiss,
    EndWorker,
    WithdrawNotice,
    Steer,
    /// Of a dead worker. The ordinary one keeps the caller alone.
    Resume,
}

impl Control {
    pub(super) fn encode(self, owner: &Principal) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(&(self, owner))?)
    }
}

pub(super) fn decode(raw: &[u8]) -> Result<()> {
    if serde_json::from_slice::<Principal>(raw).is_ok()
        || serde_json::from_slice::<(Control, Principal)>(raw).is_ok()
    {
        return Ok(());
    }
    let (kind, _, command): (String, Principal, crate::generated::Request) =
        serde_json::from_slice(raw)?;
    ensure!(
        serde_json::to_value(command)?["tag"] == kind,
        "review action mismatch"
    );
    Ok(())
}
