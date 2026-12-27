//! Adapted from actor_runtime/turn.rs (rust_turn and pack_turn) at
//! 68e580ad7ad79c634f211474a3e522253b27a265. Native code owns the read,
//! admission and atomic commit. No live input is retried here.
use crate::{Catalog, Priority};
use actor_contract::{Commit, Ledger, Turn};
use anyhow::{Result, ensure};
use tokio::task::spawn_blocking;

/// A native read for one accepted operation. Input is the original ActorInput JSON.
pub struct Snapshot {
    pub input: Vec<u8>,
    pub source_pos: u64,
    pub expected_rev: u64,
}

/// One operation, with trusted identity and source held by the caller.
/// Ledger::commit must recheck admission and revision, deduplicate the input
/// and atomically store the entire turn. Only native code asserts delivery.
pub trait TurnHost: Ledger + Send + 'static {
    /// Check authority, the selected version and the operation receipt.
    /// None means already committed. Refuse missing or invalid data with Err.
    fn prepare(&mut self, key: &str, digest: &str) -> Result<Option<Snapshot>>;

    /// Publish the fresh commit. Never dispatch an effect here.
    fn after_commit(&mut self) {}
}

impl Catalog {
    /// Serialize each stable instance key across versions. Pin after waiting
    /// so a queued input can use a replacement admitted between turns.
    pub async fn run<H: TurnHost>(
        &self,
        plugin: &str,
        actor: &str,
        key: &str,
        priority: Priority,
        mut host: H,
    ) -> Result<Commit>
    where
        H::Error: Into<anyhow::Error>,
    {
        ensure!(!key.is_empty() && key.len() <= 256, "invalid actor key");
        let lane = self.lanes.enter(key, priority).await?;
        let pin = self.pin(plugin)?;
        pin.check_actor(actor)?;
        let key = key.to_owned();
        let (mut host, lane, pin, key, snapshot) = spawn_blocking(move || {
            let snapshot = host.prepare(&key, pin.digest())?;
            Ok::<_, anyhow::Error>((host, lane, pin, key, snapshot))
        })
        .await??;
        let Some(snapshot) = snapshot else {
            return Ok(Commit::AlreadyApplied);
        };
        let (input_id, proposal) = pin.evaluate(actor, &snapshot.input).await?;
        let turn = Turn {
            actor: key,
            input_id,
            source_pos: snapshot.source_pos,
            expected_rev: snapshot.expected_rev,
            proposal,
        };
        spawn_blocking(move || {
            // Cancellation of the waiting caller must not release the lane
            // or retire this generation during a queued commit or publication.
            let _held = (pin, lane);
            let receipt = host.commit(turn).map_err(Into::into)?;
            if receipt == Commit::Committed {
                host.after_commit();
            }
            Ok(receipt)
        })
        .await?
    }
}
