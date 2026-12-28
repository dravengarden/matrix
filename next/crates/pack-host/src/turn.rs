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

/// Only an input that never reached a Pack may wait for bounded automatic retry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    NotEvaluated,
    Failed,
    AnswerRefused,
}

pub(crate) type Evaluation<T> = Result<T, (Cause, anyhow::Error)>;

/// One operation, with trusted identity and source held by the caller.
/// Ledger::commit must recheck admission and revision, deduplicate the input
/// and atomically store the entire turn. Only native code asserts delivery.
pub trait TurnHost: Ledger + Send + 'static {
    /// Bind any version-specific preparation to the exact pin selected after
    /// waiting. Publication can race this callback, so do not look it up again.
    fn selected(&mut self, _pin: &crate::Pinned) {}

    /// Check authority, the selected version and the operation receipt.
    /// None means already committed. Refuse missing or invalid data with Err.
    fn prepare(&mut self, key: &str, digest: &str) -> Result<Option<Snapshot>>;

    /// Retain the accepted input and reason for a person, without dispatch.
    /// Check the snapshot revision before setting the operation aside.
    /// Keep NotEvaluated waiting up to the native retry limit. For other
    /// causes, hold the item atomically. Reason and raw answer are private.
    fn set_aside(
        &mut self,
        snapshot: &Snapshot,
        cause: Cause,
        reason: &str,
        answer: Option<&[u8]>,
    ) -> Result<()>;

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
        let catalog = self.clone();
        let (plugin, actor, key) = (plugin.to_owned(), actor.to_owned(), key.to_owned());
        // Dropping the caller's join handle leaves the native turn running.
        tokio::spawn(async move {
            let lane = catalog.lanes.enter(&key, priority).await?;
            let pin = catalog.pin(&plugin)?;
            pin.check_actor(&actor)?;
            let (mut host, lane, pin, key, snapshot) = spawn_blocking(move || {
                host.selected(&pin);
                let snapshot = host.prepare(&key, pin.digest())?;
                Ok::<_, anyhow::Error>((host, lane, pin, key, snapshot))
            })
            .await??;
            let Some(snapshot) = snapshot else {
                return Ok(Commit::AlreadyApplied);
            };
            let answer = pin.evaluate(&snapshot.input).await;
            spawn_blocking(move || {
                let _held = (pin, lane);
                let (input_id, proposal) = match answer {
                    Ok(answer) => answer,
                    Err((cause, error)) => {
                        let answer = error
                            .downcast_ref::<crate::Rejected>()
                            .filter(|_| cause == Cause::AnswerRefused)
                            .map(|r| r.answer.as_slice());
                        let reason = error.to_string();
                        host.set_aside(
                            &snapshot,
                            cause,
                            &reason[..reason.floor_char_boundary(1024)],
                            answer,
                        )?;
                        return Err(error);
                    }
                };
                let turn = Turn {
                    actor: key,
                    input_id,
                    source_pos: snapshot.source_pos,
                    expected_rev: snapshot.expected_rev,
                    proposal,
                };
                let receipt = host.commit(turn).map_err(Into::into)?;
                if receipt == Commit::Committed {
                    host.after_commit();
                }
                Ok(receipt)
            })
            .await?
        })
        .await?
    }
}
