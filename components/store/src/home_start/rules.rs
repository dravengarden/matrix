//! No file access. An unobserved file, a pending witness, and an epoch of
//! zero in a file that was never restored are different cases.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::file_origin::start_witness::Stamp;
use crate::ledger_format::HOME_START;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Epochs {
    pub main: i64,
    pub ledger: i64,
    pub auth: i64,
}

impl Stamp {
    fn follows(&self, old: &Self) -> bool {
        old.count > 0
            && old.restored >= 0
            && self.restored >= old.restored
            && !old.run.trim().is_empty()
            && !self.run.trim().is_empty()
            && (self == old || (self.count > old.count && self.run != old.run))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Files {
    pub main: Stamp,
    pub ledger: Stamp,
    pub auth: Stamp,
    pub auth_move: String,
}

impl Files {
    pub fn epochs(&self) -> Epochs {
        Epochs {
            main: self.main.restored,
            ledger: self.ledger.restored,
            auth: self.auth.restored,
        }
    }

    fn follows(&self, old: &Self) -> bool {
        self.main == old.main
            && self.main.follows(&old.main)
            && self.ledger.follows(&old.ledger)
            && self.auth.follows(&old.auth)
            && !self.auth_move.trim().is_empty()
            && self.auth_move == old.auth_move
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    pub home: String,
    pub generation: String,
    pub minimum: u32,
    pub epoch: i64,
    pub previous_pin: Option<String>,
    pub sessions: BTreeMap<String, u64>,
    pub moves: BTreeMap<String, String>,
    pub files: Files,
}

#[derive(Clone)]
pub(super) struct Evidence {
    pub record: Record,
    pub sessions_match: bool,
    pub pinned: bool,
    pub floor: u32,
    pub reader: u32,
    pub ledger_reader: u32,
    pub epoch: i64,
    pub recorded_epoch: i64,
    pub files: Files,
    pub moved: BTreeMap<String, String>,
}

/// Opening only authorizes recovery. No job may run until it finishes.
#[derive(Debug, PartialEq, Eq)]
#[must_use]
pub enum Decision {
    Fresh,
    Open(Recovery),
    Stop(&'static str),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Recovery {
    pub(super) reader: u32,
    pub(super) generation: String,
    pub(super) epochs: Epochs,
    pub(super) epoch: i64,
}

pub(super) fn decide(
    home: &str,
    fresh: bool,
    empty: bool,
    evidence: Option<&Evidence>,
) -> Decision {
    if home.trim().is_empty() {
        return Decision::Stop("missing Home identity");
    }
    if fresh && empty && evidence.is_none() {
        return Decision::Fresh;
    }
    if fresh || empty {
        return Decision::Stop("fresh setup requires an empty Home");
    }
    let Some(now) = evidence else {
        return Decision::Stop("incomplete Home evidence");
    };
    let record = &now.record;
    if !now.pinned || record.home != home || record.generation.trim().is_empty() {
        return Decision::Stop("wrong Home or closure generation");
    }
    if record.minimum < HOME_START
        || now.floor < record.minimum
        || now.ledger_reader < HOME_START
        || now.floor < now.ledger_reader
        || now.reader < now.floor
    {
        return Decision::Stop("incompatible reader floors");
    }
    if record.epoch <= 0 || now.epoch < record.epoch || now.recorded_epoch != now.epoch {
        return Decision::Stop("Home epochs disagree");
    }
    if record.moves.is_empty()
        || record.moves != now.moved
        || record
            .moves
            .iter()
            .any(|(name, generation)| name.trim().is_empty() || generation.trim().is_empty())
    {
        return Decision::Stop("incomplete or different domain generations");
    }
    if !now.sessions_match {
        return Decision::Stop("session ownership changed");
    }
    if !now.files.follows(&record.files) {
        return Decision::Stop("file witnesses disagree with the completed moves");
    }
    Decision::Open(Recovery {
        reader: now.reader,
        generation: record.generation.clone(),
        epochs: now.files.epochs(),
        epoch: now.epoch,
    })
}

/// Barriers in startup order. Each owner commits its effects with the
/// restore epochs, so replay after an interruption is harmless.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Hold remote sessions until journal reconciliation. Clients without a
    /// journal query need explicit reopen and a local Machine deletion check.
    HoldRemoteSessions,
    ReplayJournals,
    /// Invalidate admin sessions, bootstrap token and registration invitations.
    /// Preserve accounts and policy.
    EndAdminAccess(Epochs),
    ReconcileRestores(Epochs),
}

impl Recovery {
    pub(super) fn steps(&self, handled: Epochs) -> Vec<Step> {
        let mut steps = vec![Step::HoldRemoteSessions, Step::ReplayJournals];
        if handled != self.epochs {
            steps.extend([
                Step::EndAdminAccess(self.epochs),
                Step::ReconcileRestores(self.epochs),
            ]);
        }
        steps
    }
}
