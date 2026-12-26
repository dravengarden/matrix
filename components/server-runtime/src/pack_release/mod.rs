//! Operator-controlled signed switch for stateless views.
//! A Home here is a private directory for one component. Only the owner of its
//! lock writes. Readers hold the warmed generation, never a path to mutable bytes.
#![cfg(target_os = "linux")]

use crate::{deploy_activator::ActorPackArtifact, digest::hex_sha256};
use anyhow::{Context as _, Result, ensure};
use cardea_core::kernel_v4::hybrid::{PublicKey, verify_jws};
use matrix_server_auth::netmap::PackOrigin;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::{path::Path, sync::Arc};

mod history;
pub(crate) use history::Attempt;
mod journal;
mod operator;
pub(crate) use operator::Profile;
#[cfg(test)]
mod tests;

const TYPE: &str = "matrix-view-release-v1+jws";
const MAX_NUMBER: u64 = (1 << 53) - 1;
const MAX_ARTIFACT: usize = 1024 * 1024;

// A detached JWS signs the digest of the exact actor-pack/v1 file. Keeping
// the manifest inside that digest binds every requested right and limit.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Claims {
    issuance: [u8; 16],
    component: String,
    contract: String,
    commit: String,
    calls: [String; 2],
    number: u64,
    artifact: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Release {
    artifact: String,
    signature: String,
}

#[derive(Clone)]
struct Policy {
    key: Arc<PublicKey>,
    component: String,
    host: String,
    contract: String,
    floor: u64,
    memory_mb: u32,
    allow_read: bool,
}

impl Claims {
    fn authorization(&self, key: &[u8]) -> Result<[u8; 32]> {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(TYPE.as_bytes());
        hash.update(Sha256::digest(key));
        hash.update(serde_json::to_vec(self)?);
        Ok(hash.finalize().into())
    }
}

struct Verified {
    claims: Claims,
    number: u64,
    pack: ActorPackArtifact,
}

impl Policy {
    fn verify(&self, release: &Release) -> Result<Verified> {
        ensure!(release.artifact.len() <= MAX_ARTIFACT, "artifact too large");
        let signed = verify_jws(
            &release.signature,
            TYPE,
            std::slice::from_ref(self.key.as_ref()),
        )
        .map_err(|reason| anyhow::anyhow!("{reason:?}"))
        .context("invalid release signature")?;
        let claims: Claims = serde_json::from_slice(&signed)?;
        ensure!(
            (1..=MAX_NUMBER).contains(&claims.number),
            "invalid release number"
        );
        ensure!(
            claims.commit.len() == 40
                && claims
                    .commit
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                && claims.calls[0] != claims.calls[1]
                && claims
                    .calls
                    .iter()
                    .all(|s| !s.trim().is_empty() && s.len() <= 256),
            "invalid review provenance"
        );
        ensure!(claims.component == self.component, "wrong component");
        ensure!(
            claims.contract == self.contract
                && self.contract.len() == 64
                && self
                    .contract
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
            "contract changed"
        );
        let bytes = release.artifact.as_bytes();
        ensure!(hex_sha256(bytes) == claims.artifact, "artifact changed");
        ActorPackArtifact::parse_manifest(bytes, &self.component)?;
        let pack: ActorPackArtifact = serde_json::from_slice(bytes)?;
        ensure!(
            pack.host_id == self.host && pack.origin == PackOrigin::FirstParty,
            "wrong target"
        );
        ensure!(
            pack.generation_id == hex_sha256(pack.module_source.as_bytes()),
            "wrong generation"
        );
        // v1's writer_version is a compatibility marker, never a grant.
        // The only route this switch can publish is a pure /view.
        ensure!(
            pack.reader_version == 1
                && pack.writer_version == Some(1)
                && pack.skills_manifest == "[]"
                && pack.mcp_bindings == "{}"
                && pack.capabilities == ["read"],
            "not a read-only view"
        );
        Ok(Verified {
            number: claims.number,
            claims,
            pack,
        })
    }

    fn admit(&self, candidate: &Verified) -> Result<()> {
        ensure!(candidate.number >= self.floor, "below security floor");
        ensure!(
            self.allow_read && candidate.pack.memory_mb <= self.memory_mb,
            "outside view ceiling"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
enum Selection {
    Latest,
    Previous,
    Baseline,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    generation: u64,
    // The current key or contract may no longer verify latest on restart.
    highest: u64,
    latest: Release,
    previous: Option<Release>,
    selected: Selection,
}

impl Record {
    // Structural corruption is fatal. A policy change leaves the writer
    // available for a newer release but cannot authorize serving old bytes.
    fn restore(&self, policy: &Policy, baseline: &Release) -> Result<Option<Verified>> {
        ensure!(
            (1..=MAX_NUMBER).contains(&self.generation) && (1..=MAX_NUMBER).contains(&self.highest),
            "invalid record"
        );
        let selected = self.selected(baseline)?;
        let Ok(latest) = policy.verify(&self.latest) else {
            return Ok(None);
        };
        ensure!(latest.number == self.highest, "inconsistent release number");
        let candidate = match self.selected {
            Selection::Latest => latest,
            _ => {
                let Ok(prior) = policy.verify(selected) else {
                    return Ok(None);
                };
                ensure!(prior.number < self.highest, "invalid selection");
                prior
            }
        };
        Ok(policy.admit(&candidate).is_ok().then_some(candidate))
    }

    fn selected<'a>(&'a self, baseline: &'a Release) -> Result<&'a Release> {
        match self.selected {
            Selection::Latest => Ok(&self.latest),
            Selection::Previous => self
                .previous
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("no previous view")),
            Selection::Baseline => Ok(baseline),
        }
    }
}

enum Change {
    Forward(Release),
    Previous,
    Baseline,
}

struct Active<V> {
    generation: u64,
    number: u64,
    memory_mb: u32,
    view: V,
}

// The host prepares an isolated candidate and checks health and fixed samples
// before handing back the exact handle which will receive requests.
trait Prepare {
    type View;
    fn prepare(&self, pack: &ActorPackArtifact) -> Result<Self::View>;

    fn restore(&self, pack: &ActorPackArtifact) -> Result<Self::View> {
        self.prepare(pack)
    }
}

struct Route<V>(RwLock<Option<Arc<Active<V>>>>);

impl<V> Route<V> {
    fn read(&self) -> Result<Arc<Active<V>>> {
        self.0.read().clone().context("no admitted view")
    }
}

struct Home<P: Prepare> {
    journal: journal::Journal,
    policy: Policy,
    prepare: P,
    baseline: Release,
    record: Record,
    active: Arc<Route<P::View>>,
}

impl<P: Prepare> Home<P> {
    #[cfg(test)]
    fn create(path: &Path, policy: Policy, prepare: P, baseline: Release) -> Result<Self> {
        Self::create_checked(path, policy, prepare, baseline, |_| Ok(()))
    }

    fn create_checked(
        path: &Path,
        policy: Policy,
        prepare: P,
        baseline: Release,
        check: impl FnOnce(&Claims) -> Result<()>,
    ) -> Result<Self> {
        let first = policy.verify(&baseline)?;
        policy.admit(&first)?;
        let view = prepare.prepare(&first.pack)?;
        check(&first.claims)?;
        let record = Record {
            generation: 1,
            highest: first.number,
            latest: baseline.clone(),
            previous: None,
            selected: Selection::Latest,
        };
        let journal = journal::Journal::create(path, &baseline, &record)?;
        let active = Arc::new(Active {
            generation: 1,
            number: first.number,
            memory_mb: first.pack.memory_mb,
            view,
        });
        Ok(Self {
            journal,
            policy,
            prepare,
            baseline,
            record,
            active: Arc::new(Route(RwLock::new(Some(active)))),
        })
    }

    fn open(path: &Path, policy: Policy, prepare: P) -> Result<Self> {
        let journal = journal::Journal::open(path)?;
        let baseline = journal.baseline()?;
        let record = journal.record()?;
        let active = match record.restore(&policy, &baseline)? {
            Some(candidate) => Some(Arc::new(Active {
                generation: record.generation,
                number: candidate.number,
                memory_mb: candidate.pack.memory_mb,
                view: prepare.restore(&candidate.pack)?,
            })),
            None => None,
        };
        Ok(Self {
            journal,
            policy,
            prepare,
            baseline,
            record,
            active: Arc::new(Route(RwLock::new(active))),
        })
    }

    #[cfg(test)]
    fn switch(&mut self, change: Change, step: impl Fn(journal::Step)) -> Result<()> {
        self.switch_checked(change, step, |_| Ok(()))
    }

    fn switch_checked(
        &mut self,
        change: Change,
        step: impl Fn(journal::Step),
        check: impl FnOnce(&Claims) -> Result<()>,
    ) -> Result<()> {
        use journal::Step;
        let current = self.active.0.read().clone();
        let generation = self.record.generation + 1;
        ensure!(generation <= MAX_NUMBER, "generation exhausted");
        let (next, candidate) = match change {
            Change::Forward(release) => {
                let candidate = self.policy.verify(&release)?;
                self.policy.admit(&candidate)?;
                ensure!(candidate.number > self.record.highest, "release not newer");
                let previous = if let Some(active) = current {
                    ensure!(
                        candidate.pack.memory_mb <= active.memory_mb,
                        "view rights increased"
                    );
                    Some(self.record.selected(&self.baseline)?.clone())
                } else {
                    None
                };
                let next = Record {
                    generation,
                    highest: candidate.number,
                    latest: release,
                    previous,
                    selected: Selection::Latest,
                };
                (next, candidate)
            }
            Change::Previous | Change::Baseline => {
                let active = current.context("only a forward release can restore service")?;
                let next = Record {
                    generation,
                    highest: self.record.highest,
                    latest: self.record.latest.clone(),
                    selected: if matches!(change, Change::Previous) {
                        Selection::Previous
                    } else {
                        Selection::Baseline
                    },
                    previous: self.record.previous.clone(),
                };
                let candidate = self.policy.verify(next.selected(&self.baseline)?)?;
                self.policy.admit(&candidate)?;
                ensure!(candidate.number < active.number, "not a rollback");
                (next, candidate)
            }
        };
        step(Step::Verified);
        let view = self.prepare.prepare(&candidate.pack)?;
        step(Step::Prepared);
        check(&candidate.claims)?;
        let ready = Arc::new(Active {
            generation,
            number: candidate.number,
            memory_mb: candidate.pack.memory_mb,
            view,
        });
        self.journal.commit(&next, &step)?;
        self.record = next;
        *self.active.0.write() = Some(ready);
        step(Step::Published);
        Ok(())
    }
}
