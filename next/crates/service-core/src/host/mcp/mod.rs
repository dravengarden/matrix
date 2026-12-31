//! Worker binding, call policy and operations that own a ledger transaction.
pub mod answer;
pub mod calls;
pub mod cards;
pub mod help;
pub mod reads;
pub mod resources;
pub mod sessions;
pub mod widgets;

use super::Config;
pub use super::machine::{Machines, Refusal};
use crate::join::{Joined, calls::Limits};
use answer::no;
use anyhow::Result;
use calls::{Mode, Policy};

use serde_json::Value;
use std::{
    pin::Pin,
    sync::{Arc, Weak},
};

pub type Enter = fn(Door, Value) -> Reply;
pub type Reply = Pin<Box<dyn Future<Output = Value> + Send>>;

/// Who asks, and what the service lets this session use. Access is decided
/// from `binding`, never from the arguments.
#[derive(Clone)]
#[non_exhaustive]
pub struct Door {
    /// How long the worker waits for this answer beyond the usual time.
    pub wait_ms: Option<u64>,
    pub root: Joined,
    pub policy: Policy,
    pub binding: machine_link::Session,
    pub peers: Weak<Machines>,
    pub sources: Arc<reads::Sources>,
    /// The Machine of the worker, whose line brought the request.
    pub machine: String,
    /// This Machine has the sandbox for read programs.
    pub programs: bool,
    /// docs.present is on for this Machine.
    pub docs: bool,
    /// review.start is on for this session.
    pub selection: bool,
}

/// One operation as the agent wrote it.
pub struct Ask {
    pub action: String,
    pub arguments: Value,
    pub operation: Option<String>,
}

pub struct Family {
    pub operations: &'static [&'static str],
    /// The domain of `receipts.get` that this family answers.
    pub receipts: Option<&'static str>,
    /// A closed family is treated as if it were not there. In the mode
    /// `list` only calls.list may be open.
    pub open: fn(&Door) -> bool,
    pub answer: fn(Door, Ask) -> Reply,
}

pub(super) fn install(
    enter: Enter,
    cfg: &Config,
    policy: Policy,
    machines: &Arc<Machines>,
    root: &Joined,
    routes: &std::collections::BTreeMap<String, super::storage::Route>,
    quotas: Option<Weak<super::storage::Quotas>>,
) -> Result<()> {
    let max = Limits::default();
    let l = policy.limits;
    anyhow::ensure!(
        l.open <= max.open
            && l.children <= max.children
            && l.hourly <= max.hourly
            && l.total_hourly <= max.total_hourly,
        "call limits exceed policy"
    );
    let sources = Arc::new(reads::Sources::new(cfg, routes, quotas));
    for id in cfg.machines.keys() {
        let sources = sources.clone();
        let live = cfg.everyday.clone();
        let root = root.clone();
        let peers = Arc::downgrade(machines);
        let docs = cfg.message_pins && cfg.file_view.contains(id) && policy.mode != Mode::List;
        let enabled = cfg.selection_review.contains(id);
        let programs = cfg.agent_programs.contains(id) && policy.mode != Mode::List;
        let machine = id.clone();
        machines
            .link(id)
            .enable_calls(cfg.service_id.clone(), move |binding, action| {
                let policy = live.calls(policy);
                let door = Door {
                    wait_ms: None,
                    selection: enabled
                        && policy.mode == Mode::Reviews
                        && binding.launch.provider == "codex"
                        && !root.person_only_account("codex"),
                    root: root.clone(),
                    sources: sources.clone(),
                    policy,
                    binding,
                    peers: peers.clone(),
                    machine: machine.clone(),
                    programs,
                    docs,
                };
                gateway(door, action, enter)
            })
            .map_err(|_| anyhow::anyhow!("call gateway unavailable"))?;
    }
    Ok(())
}

// Only the live transport owns a release permit. The direct contract
// fixtures exercise the same provider and owner checks without a Machine.
async fn gateway(door: Door, raw: Value, enter: Enter) -> Value {
    let Some(peers) = door.peers.upgrade() else {
        return no("gateway_unavailable");
    };
    let _permit = if machine_link::gateway_read(&raw) {
        None
    } else {
        let Ok(permit) = peers.outgoing.try_read() else {
            return no("busy");
        };
        if peers.stopping() {
            return no("busy");
        }
        Some(permit)
    };
    enter(door, raw).await
}

impl Machines {
    pub fn calls_open(&self, machine: &str, binding: &machine_link::Session) -> bool {
        self.link(machine).calls_open(binding)
    }
    pub async fn image_round(
        &self,
        machine: &str,
        binding: &machine_link::Session,
        action: machine_wire::execution::Action,
    ) -> std::result::Result<machine_wire::execution::Response, machine_link::Error> {
        self.link(machine).image_round(binding, action).await
    }
}
