//! The Matrix MCP of the workers: one door, one file per family of operations.
//! The private gateway is the only source of caller identity.
//! Action spellings from the protocol at 68e580ad7ad79c634f211474a3e522253b27a265.
//!
//! A family is one constant in its own file and one line in [`FAMILIES`].
mod answer;
pub(super) mod calls;
mod commands;
mod control;
mod documents;
mod help;
mod own;
mod programs;
mod query;
mod reads;
mod resources;
mod review;
mod sessions;
mod widgets;

use super::{Config, machine::Machines};
use crate::join::{Joined, calls::Limits};
use answer::no;
use anyhow::Result;
use calls::{Mode, Policy};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    pin::Pin,
    sync::{Arc, Weak},
};

type Reply = Pin<Box<dyn Future<Output = Value> + Send>>;

/// Who asks, and what the service lets this session use. Access is decided
/// from `binding`, never from the arguments.
#[derive(Clone)]
struct Door {
    /// How long the worker waits for this answer beyond the usual time.
    wait_ms: Option<u64>,
    root: Joined,
    policy: Policy,
    binding: machine_link::Session,
    peers: Weak<Machines>,
    sources: Arc<reads::Sources>,
    /// The Machine of the worker, whose line brought the request.
    machine: String,
    /// This Machine has the sandbox for read programs.
    programs: bool,
    /// docs.present is on for this Machine.
    docs: bool,
    /// review.start is on for this session.
    selection: bool,
}

/// One operation as the agent wrote it.
struct Ask {
    action: String,
    arguments: Value,
    operation: Option<String>,
}

struct Family {
    operations: &'static [&'static str],
    /// The domain of `receipts.get` that this family answers.
    receipts: Option<&'static str>,
    /// A closed family is treated as if it were not there. In the mode
    /// `list` only calls.list may be open.
    open: fn(&Door) -> bool,
    answer: fn(Door, Ask) -> Reply,
}

const FAMILIES: &[Family] = &[
    calls::FAMILY,
    widgets::FAMILY,
    control::FAMILY,
    documents::FAMILY,
    resources::DOCUMENTS,
    own::FAMILY,
    review::FAMILY,
    sessions::FAMILY,
    reads::documents::FAMILY,
    reads::docs::FAMILY,
    reads::preferences::FAMILY,
    resources::layout::FAMILY,
    reads::configuration::FAMILY,
    reads::usage::FAMILY,
    reads::usage::DIAGNOSTICS,
    reads::models::FAMILY,
    reads::skills::FAMILY,
    reads::accounts::FAMILY,
    reads::automations::FAMILY,
    resources::AUTOMATIONS,
    reads::machines::FAMILY,
];

pub(super) fn install(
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
                gateway(door, action)
            })
            .map_err(|_| anyhow::anyhow!("call gateway unavailable"))?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    AgentStatus {},
    AgentRead {
        code: String,
        language: Option<String>,
        format: Option<String>,
        timeout_ms: Option<u64>,
    },
    AgentInvoke {
        action: String,
        arguments: Value,
        operation: Option<String>,
        peer_wait_ms: Option<u64>,
    },
    Inspect {
        call_id: String,
    },
    Wait {
        call_id: String,
        timeout_ms: u64,
    },
    Cancel {
        call_id: String,
    },
    Result {
        call_id: String,
    },
    Observe {
        request_id: String,
    },
}

// Only the live transport owns a release permit. The direct contract
// fixtures exercise the same provider and owner checks without a Machine.
async fn gateway(door: Door, raw: Value) -> Value {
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

async fn enter(mut door: Door, raw: Value) -> Value {
    if !matches!(
        door.binding.launch.provider.as_str(),
        "codex" | "antigravity"
    ) || door.root.person_only_account(&door.binding.launch.provider)
    {
        return no("provider_refused");
    }
    if raw["kind"] == "start" {
        return no("use_calls.start_with_commit_and_base");
    }
    let review = door.selection && raw["kind"] == "agent_invoke" && raw["action"] == "review.start";
    let Ok(action) = serde_json::from_value::<Action>(raw) else {
        return no(if review {
            "invalid_argument"
        } else {
            "unsupported_action"
        });
    };
    match action {
        Action::AgentStatus {} => {
            let mode = door.policy.mode;
            json!({"schema":1,"state":"ok","actions":true,"calls":true,"list_only":mode==Mode::List,"reviews":mode==Mode::Reviews,
                "peer_wait_limit_ms":control::WAIT_LIMIT_MS})
        }
        Action::AgentRead {
            code,
            language,
            format,
            timeout_ms,
        } => {
            let program = programs::Program {
                code,
                language,
                format,
                timeout_ms,
            };
            match help::read(&door, &program) {
                Some(answer) => answer,
                None if door.programs => programs::read(door, program).await,
                None => help::no_programs(),
            }
        }
        Action::AgentInvoke {
            action,
            arguments,
            operation: Some(operation),
            ..
        } if action == "control.peer_inline_handoff" => {
            if arguments == json!({}) {
                control::handed_over(&door, &operation);
            }
            json!({"schema":1,"state":"ok"})
        }
        Action::AgentInvoke {
            action,
            mut arguments,
            operation,
            peer_wait_ms,
        } => {
            // A direct invoke has eight seconds on the link, even when the
            // caller permits a longer wait. Return the actual snapshot early.
            // Leave invalid values for the normal validator and programs alone.
            if action == "calls.wait"
                && let Some(args) = arguments.as_object_mut()
                && matches!(
                    args.get("timeout_ms").map_or(Some(30_000), Value::as_u64),
                    Some(7_001..=60_000)
                )
            {
                args.insert("timeout_ms".into(), json!(7_000));
            }
            door.wait_ms = peer_wait_ms;
            let ask = Ask {
                action,
                arguments,
                operation,
            };
            dispatch(door, ask).await
        }
        old => calls::direct(door, old).await,
    }
}

/// The family of calls also answers the receipts that no other family has.
async fn dispatch(door: Door, ask: Ask) -> Value {
    let receipt = ask.action == "receipts.get";
    let family = FAMILIES.iter().find(|family| {
        (if receipt {
            family
                .receipts
                .is_some_and(|d| ask.arguments["domain"] == d)
        } else {
            family.operations.contains(&ask.action.as_str())
        }) && (family.open)(&door)
    });
    match family {
        Some(family) => (family.answer)(door, ask).await,
        None if receipt || door.policy.mode == Mode::List => {
            (calls::FAMILY.answer)(door, ask).await
        }
        None if ask.action == "commands.start" => commands::start(&door, ask.operation.as_deref()),
        None if help::known_before(&ask.action) => help::missing(&ask.action),
        None => no("unknown_operation"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn every_operation_and_receipt_has_one_family() {
        let mut seen = BTreeSet::new();
        for family in FAMILIES {
            for name in family.operations.iter().chain(&family.receipts) {
                assert!(seen.insert(*name), "{name} twice");
            }
        }
        assert!(!seen.contains("receipts.get"));
    }
}
