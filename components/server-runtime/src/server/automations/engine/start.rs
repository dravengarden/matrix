//! The start of a run's session: its turn, and handing over its prompt.
use std::sync::Arc;

use super::super::super::AppState;
use super::super::ledger::Ledger;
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

#[cfg(test)]
#[path = "start_tests.rs"]
mod tests;
