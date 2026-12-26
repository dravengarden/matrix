//! Operator-controlled signed switch for stateless views.
//! A Home here is a private directory for one component. Only the owner of its
//! lock writes. Readers hold the warmed generation, never a path to mutable bytes.
#![cfg(target_os = "linux")]

use crate::{deploy_activator::ActorPackArtifact, digest::hex_sha256};
use anyhow::{Result, ensure};
use cardea_core::kernel_v4::hybrid::{PublicKey, verify_jws};
use matrix_server_auth::netmap::PackOrigin;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::{path::Path, sync::Arc};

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
    component: String,
    contract: String,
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
    key: PublicKey,
    component: String,
    host: String,
    contract: String,
    floor: u64,
    memory_mb: u32,
    allow_read: bool,
}

struct Verified {
    number: u64,
    pack: ActorPackArtifact,
}

impl Policy {
    fn verify(&self, release: &Release) -> Result<Verified> {
        ensure!(release.artifact.len() <= MAX_ARTIFACT, "artifact too large");
        let signed = verify_jws(&release.signature, TYPE, std::slice::from_ref(&self.key))
            .map_err(|error| anyhow::anyhow!("invalid release signature: {error:?}"))?;
        let claims: Claims = serde_json::from_slice(&signed)?;
        ensure!(
            (1..=MAX_NUMBER).contains(&claims.number),
            "invalid release number"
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
    latest: Release,
    previous: Option<Release>,
    selected: Selection,
}

impl Record {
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
}

struct Home<P: Prepare> {
    journal: journal::Journal,
    policy: Policy,
    prepare: P,
    baseline: Release,
    record: Record,
    active: Arc<RwLock<Arc<Active<P::View>>>>,
}

impl<P: Prepare> Home<P> {
    fn create(path: &Path, policy: Policy, prepare: P, baseline: Release) -> Result<Self> {
        let first = policy.verify(&baseline)?;
        policy.admit(&first)?;
        let view = prepare.prepare(&first.pack)?;
        let record = Record {
            generation: 1,
            latest: baseline.clone(),
            previous: None,
            selected: Selection::Latest,
        };
        let journal = journal::Journal::create(path, &baseline, &record)?;
        let active = Arc::new(RwLock::new(Arc::new(Active {
            generation: 1,
            number: first.number,
            memory_mb: first.pack.memory_mb,
            view,
        })));
        Ok(Self {
            journal,
            policy,
            prepare,
            baseline,
            record,
            active,
        })
    }

    fn open(path: &Path, policy: Policy, prepare: P) -> Result<Self> {
        let journal = journal::Journal::open(path)?;
        let baseline = journal.baseline()?;
        let record = journal.record()?;
        let high = policy.verify(&record.latest)?;
        let selected = policy.verify(record.selected(&baseline)?)?;
        ensure!(
            selected.number <= high.number && (1..=MAX_NUMBER).contains(&record.generation),
            "invalid record"
        );
        policy.admit(&selected)?;
        let active = Arc::new(RwLock::new(Arc::new(Active {
            generation: record.generation,
            number: selected.number,
            memory_mb: selected.pack.memory_mb,
            view: prepare.prepare(&selected.pack)?,
        })));
        Ok(Self {
            journal,
            policy,
            prepare,
            baseline,
            record,
            active,
        })
    }

    fn switch(&mut self, change: Change, step: impl Fn(journal::Step)) -> Result<()> {
        use journal::Step;
        let current = self.active.read().clone();
        let generation = current.generation + 1;
        ensure!(generation <= MAX_NUMBER, "generation exhausted");
        let next = match change {
            Change::Forward(candidate) => Record {
                latest: candidate,
                generation,
                selected: Selection::Latest,
                previous: Some(self.record.selected(&self.baseline)?.clone()),
            },
            Change::Previous | Change::Baseline => Record {
                latest: self.record.latest.clone(),
                generation,
                selected: if matches!(change, Change::Previous) {
                    Selection::Previous
                } else {
                    Selection::Baseline
                },
                previous: self.record.previous.clone(),
            },
        };
        let candidate = self.policy.verify(next.selected(&self.baseline)?)?;
        self.policy.admit(&candidate)?;
        ensure!(
            candidate.pack.memory_mb <= current.memory_mb,
            "view rights increased"
        );
        if matches!(next.selected, Selection::Latest) {
            ensure!(
                candidate.number > self.policy.verify(&self.record.latest)?.number,
                "release not newer"
            );
        } else {
            ensure!(candidate.number < current.number, "not a rollback");
        }
        step(Step::Verified);
        let view = self.prepare.prepare(&candidate.pack)?;
        step(Step::Prepared);
        let ready = Arc::new(Active {
            generation,
            number: candidate.number,
            memory_mb: candidate.pack.memory_mb,
            view,
        });
        self.journal.commit(&next, &step)?;
        self.record = next;
        *self.active.write() = ready;
        step(Step::Published);
        Ok(())
    }
}
