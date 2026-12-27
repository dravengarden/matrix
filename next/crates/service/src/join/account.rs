//! Host policy and signals for one authenticated account placement.
use account_authority::{Extra, Place, Policy, Signal};
use machine_link::{Error, Ledger};
use machine_wire::{Frame, MachineFrame, RuntimeEvent};
use provider_signals::Decision;
use std::collections::BTreeSet;

/// Both keys must come from private configuration, including explicit false.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrivatePlacement {
    pub places: BTreeSet<Place>,
    pub own_login_allowed: bool,
}

/// Apply trusted placement before the plugin narrows the host policy.
pub fn account_policy(
    mut host: Policy,
    plugin: &Extra,
    private: Option<PrivatePlacement>,
) -> Result<Policy, &'static str> {
    let private = private.ok_or("missing private account placement")?;
    host.places = private.places;
    host.own_login_allowed = private.own_login_allowed;
    let policy = host.with(plugin);
    if policy.places.is_empty()
        || policy.places.iter().any(|p| {
            [&p.machine, &p.exit, &p.network]
                .iter()
                .any(|s| s.trim().is_empty())
        })
    {
        return Err("missing account placement");
    }
    policy.check()?;
    Ok(policy)
}

#[must_use]
pub struct AccountRefusal {
    pub signal: Signal,
    pub stop_workers: bool,
}

/// Called by the link's refusal hook before the event is advanced.
/// A diagnostic can carry an account refusal even without a turn ending.
/// Binding and placement come from the authenticated channel and native ledger.
pub fn account_refusal(
    ledger: &impl Ledger,
    account: &str,
    placed_machine: &str,
    machine: &str,
    frame: &MachineFrame,
) -> Result<Option<AccountRefusal>, Error> {
    classify(account, placed_machine, machine, frame, |s, _| {
        ledger.view(s)
    })
}

pub(super) fn classify(
    account: &str,
    placed_machine: &str,
    machine: &str,
    frame: &MachineFrame,
    lookup: impl FnOnce(&str, &str) -> Result<Option<machine_link::View>, Error>,
) -> Result<Option<AccountRefusal>, Error> {
    if machine != placed_machine {
        return Err(Error::Untrusted);
    }
    let MachineFrame::Runtime {
        frame:
            Frame::WorkerEvent {
                session_id,
                worker_epoch,
                runtime_seq,
                agent_no,
                event: event @ (RuntimeEvent::TurnEnded { .. } | RuntimeEvent::Error { .. }),
                ..
            },
    } = frame
    else {
        return Ok(None);
    };
    let Some(view) = lookup(session_id, worker_epoch)? else {
        return Ok(None);
    };
    let binding = &view.binding;
    if binding.account != account
        || binding.launch.session_id != *session_id
        || binding.launch.agent_no != *agent_no
        || binding.worker.as_ref() != Some(worker_epoch)
        || *runtime_seq <= view.cursor()
    {
        return Ok(None);
    }
    let Some(Decision::Account { name, stop_workers }) =
        provider_signals::event(&binding.launch.provider, event)
    else {
        return Ok(None);
    };
    Ok(Some(AccountRefusal {
        signal: Signal {
            name: name.into(),
            group: None,
            login: None,
            for_ms: None,
        },
        stop_workers,
    }))
}
