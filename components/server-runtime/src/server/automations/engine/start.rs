//! The start of a run's session: its turn, and handing over its prompt.
use std::sync::Arc;

use super::super::super::AppState;
use super::super::ledger::Ledger;
use super::super::now_ms;
use super::send_machine_stop;
use crate::model::short_id::mint_m;
use crate::provider_account::ProviderAccountId;
use crate::server::provider_accounts::controls::{RunTurn, run_turn};
use crate::store::automations::{AutomationRevisionRecord, AutomationRunRecord, RunState};

async fn in_state(store: &Ledger, run: &str, state: RunState) -> bool {
    let run = store.get_automation_run(run).await;
    matches!(run, Ok(Some(run)) if run.state == state)
}

pub(super) struct LaunchIds {
    pub(super) session_id: String,
    pub(super) turn_id: String,
    pub(super) worker_epoch: String,
    pub(super) command_id: String,
}

impl LaunchIds {
    pub(super) fn new(state: &AppState, run: &AutomationRunRecord) -> Self {
        let turn_id = mint_m("aturn");
        Self {
            session_id: state.supervisor.reserve_automation_session_id(),
            worker_epoch: mint_m("awkr"),
            command_id: format!("auto:{}:{turn_id}", run.id),
            turn_id,
        }
    }
}

/// Wait until the account of a prepared run may start another one. The time
/// limit of the run begins later, when its session is bound. `None`: the run
/// was stopped meanwhile, or nobody can say that it was not.
pub(super) async fn wait_for_turn(
    state: &Arc<AppState>,
    store: &Ledger,
    run: &AutomationRunRecord,
    revision: &AutomationRevisionRecord,
) -> Option<Option<RunTurn>> {
    let account = revision.provider_account_id.clone().unwrap_or_default();
    let account = ProviderAccountId::try_from(account).unwrap_or_default();
    loop {
        let stopped = state.automations.stop_wake.notified();
        let wait = match run_turn(&state.accounts, &revision.provider_id, &account) {
            Ok(turn) => return Some(turn),
            Err(wait) => wait,
        };
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = stopped => {}
        }
        if !in_state(store, &run.id, RunState::PreflightRunning).await {
            return None;
        }
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Handover {
    Sent,
    /// The scheduler settles the run.
    Stopped,
    Refused(String),
}

/// Hand over the prompt of a bound run whose token is registered. A stop from
/// then on takes the token away, so `send` refuses. One before it is seen
/// here. A run that cannot be read is not known to run and sends nothing.
pub(super) async fn hand_over(
    state: &AppState,
    store: &Ledger,
    run: &str,
    session: &str,
    send: impl Future<Output = Result<(), String>>,
) -> Handover {
    let sent = if in_state(store, run, RunState::Running).await {
        send.await
    } else {
        Err("the run could not be read".to_owned())
    };
    let Err(error) = sent else {
        return Handover::Sent;
    };
    state.hub.clear_automation_dispatch_token(session);
    if in_state(store, run, RunState::Running).await {
        return Handover::Refused(error);
    }
    state.automations.wake();
    Handover::Stopped
}

/// End the worker of a failed run that nobody reported: its launch may have
/// been written. The Machine then ends it, or refuses the launch if it comes
/// later. Until it confirms that, the scheduler asks it again and starts no
/// other run of the automation there, although this one is settled.
pub(super) async fn end_unreported_worker(
    state: &AppState,
    store: &Ledger,
    run: &AutomationRunRecord,
    code: &str,
) {
    let fenced = store.request_stop_automation_run(&run.id, code, now_ms());
    if let Err(error) = fenced.await {
        tracing::warn!(%error, run = %run.id, "the stop of a failed run could not be recorded");
    }
    if send_machine_stop(state, run).await {
        let _ = store.confirm_automation_fence(&run.id, now_ms()).await;
    }
}

#[cfg(test)]
#[path = "start_tests.rs"]
mod tests;
