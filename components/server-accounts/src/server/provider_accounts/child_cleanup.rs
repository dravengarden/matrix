//! The end of a child session: its environment, its worker and its row.
use std::{sync::Arc, time::Duration};

use super::super::AppState;
use crate::machine_protocol::execution::{Action, Request, Response};
use crate::store::Store;
use cowboy::remote_runtime::StopAnswer;

/// Whether the child has ended and its deletion is stored. Without the answer of each
/// Machine that it can be on, the cleanup stays unconfirmed: `matrix operator end-subagent`
/// is there for a child of which no Machine can tell.
pub async fn close_and_delete(state: &Arc<AppState>, session: &str) -> bool {
    let Some(store) = state.store.as_ref() else {
        return false;
    };
    let ended = end(state, store, session).await;
    if let Err(reason) = &ended {
        tracing::warn!(session, %reason, "the cleanup of a child session is unconfirmed");
    }
    ended.is_ok()
}

async fn end(state: &Arc<AppState>, store: &Store, session: &str) -> Result<(), String> {
    let _lifecycle = state.hub.reserve_execution_maintenance(session)?;
    let Some(info) = state.hub.session_info(session) else {
        if let Some(reason) = state.hub.left_out_reason(session) {
            return Err(reason);
        }
        let known = store.session_was_registered(session).await;
        return match known.map_err(|error| error.to_string())? {
            true => Err("the Hub does not have the session, so nobody saw its end".into()),
            // Its start ended before it: no Machine got it.
            false => Ok(()),
        };
    };
    let close = match info.meta.execution_binding.as_ref() {
        None => {
            let known = store.session_was_registered(session).await;
            if known.map_err(|error| error.to_string())? {
                return Err("nothing says which Machine has its environment".into());
            }
            // An environment is asked for only after the registration.
            None
        }
        Some(record) => match (record.preparation(), record.decode()) {
            (Some(preparation), _) => Some((
                preparation.machine_id.clone(),
                Action::AbandonPreparation {
                    session_id: session.to_owned(),
                    preparation: Box::new(preparation),
                },
            )),
            (None, Ok(binding)) => Some((
                binding.environment.machine_id.clone(),
                Action::Close {
                    session_id: session.to_owned(),
                    binding: Box::new(binding),
                },
            )),
            (None, Err(error)) => return Err(error.into()),
        },
    };
    state.hub.set_closing(session, true);
    if let Some((machine_id, action)) = close {
        let request = Request {
            service_id: state.service_id.clone(),
            machine_id: machine_id.clone(),
            action,
        };
        let answer = state
            .machine_control
            .execution_request(&machine_id, request);
        if !matches!(answer.await, Ok(Response::Closed)) {
            state.hub.set_closing(session, false);
            return Err(format!(
                "{machine_id} did not confirm the end of its environment"
            ));
        }
    }
    // The worker can be on another Machine than its environment.
    state.supervisor.delete_session(session);
    let machine = &info.meta.machine_id;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let Some(runtime) = state.runtime_router.runtime(machine) else {
            return Err(format!(
                "{machine} is not connected, its worker may still run"
            ));
        };
        if runtime.reports_worker_ended(session) {
            break;
        }
        match runtime.stop_answer(session) {
            // The Machine has connected again since: its new inventory answers no stop.
            StopAnswer::NotAsked => {
                state.supervisor.delete_session(session);
            }
            StopAnswer::Refused => {
                return Err(format!("{machine} refused the stop of the worker"));
            }
            StopAnswer::Waiting | StopAnswer::Accepted => {}
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!("{machine} did not confirm the end of the worker"));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // First the row: without it the Hub still has the session for the next try.
    let deleted = store.delete_session(session).await;
    deleted.map_err(|error| error.to_string())?;
    state.hub.delete_session(session);
    Ok(())
}
