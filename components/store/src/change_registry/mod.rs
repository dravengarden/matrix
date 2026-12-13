//! Opt-in integration registry. The caller owns repository registration,
//! authority fencing, gate execution and builder signature verification.

use serde::{Deserialize, Serialize};

pub mod integrator;
mod persistence;
pub use persistence::ChangeStore;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RiskTier {
    Routine,
    High,
    Critical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChangeState {
    Draft,
    Submitted,
    Holding,
    Queued,
    Testing,
    Integrated,
    Blocked,
    Withdrawn,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeRecord {
    pub change_id: String,
    pub repo: String,
    pub target_branch: String,
    pub intent: String,
    pub current_revision: u32,
    pub revision_oid: String,
    pub depends_on: Vec<String>,
    pub vasco_spec: Option<String>,
    pub risk_tier: RiskTier,
    pub approved: bool,
    pub state: ChangeState,
    pub owner_session_id: Option<String>,
}

impl ChangeRecord {
    fn permitted(&self) -> bool {
        self.risk_tier == RiskTier::Routine || self.approved
    }

    fn enqueue(&mut self) {
        self.state = if !self.permitted() {
            ChangeState::Holding
        } else if self.current_revision == 0 {
            ChangeState::Submitted
        } else {
            ChangeState::Queued
        };
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionRecord {
    pub change_id: String,
    pub revision: u32,
    pub oid: String,
    pub ref_name: String,
    pub patch_id: String,
    pub created_at_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtomicBundle {
    pub bundle_id: String,
    pub planner_session_id: String,
    pub repo: String,
    pub target_branch: String,
    pub change_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderingBarrier(pub String);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseManifest {
    pub release_id: String,
    pub repo: String,
    pub commit_oid: String,
    pub authority_epoch: u64,
    pub lane: String,
    pub variant: String,
    pub platform: String,
    pub store_path: String,
    pub nar_hash: String,
    pub capabilities: serde_json::Value,
    pub worker_generation: Option<String>,
    pub ordering_barrier: Option<OrderingBarrier>,
    pub gate_evidence_hash: String,
    pub builder_id: String,
    pub builder_signature: String,
    pub risk_tier: RiskTier,
    pub cardea_approval_id: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum BundleError {
    Empty,
    Duplicate(String),
    MissingChange(String),
    MissingDependency(String),
    RepositoryMismatch(String),
    BranchMismatch(String),
    Cycle,
}

impl std::fmt::Display for BundleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invalid atomic bundle: {self:?}")
    }
}
impl std::error::Error for BundleError {}

/// Closed bundles use planner order as the tie breaker among ready members.
pub fn validate_and_order_bundle(
    bundle: &AtomicBundle,
    records: &[ChangeRecord],
) -> Result<Vec<String>, BundleError> {
    use BundleError::*;
    if bundle.change_ids.is_empty() {
        return Err(Empty);
    }
    let mut pending = Vec::new();
    for id in &bundle.change_ids {
        let mut matches = records.iter().filter(|c| &c.change_id == id);
        let c = matches.next().ok_or_else(|| MissingChange(id.clone()))?;
        if matches.next().is_some() || pending.contains(&c) {
            return Err(Duplicate(id.clone()));
        }
        if c.repo != bundle.repo {
            return Err(RepositoryMismatch(id.clone()));
        }
        if c.target_branch != bundle.target_branch {
            return Err(BranchMismatch(id.clone()));
        }
        for dep in &c.depends_on {
            if !bundle.change_ids.contains(dep) {
                return Err(MissingDependency(dep.clone()));
            }
        }
        pending.push(c);
    }
    let mut ordered = Vec::new();
    while !pending.is_empty() {
        let ready = pending
            .iter()
            .position(|c| c.depends_on.iter().all(|id| ordered.contains(id)))
            .ok_or(Cycle)?;
        ordered.push(pending.remove(ready).change_id.clone());
    }
    Ok(ordered)
}

#[cfg(test)]
mod tests;
