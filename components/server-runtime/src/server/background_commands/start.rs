//! The start of a command whose record is in the Home ledger. Its actor asks for the
//! start once, as an effect. An answer that got lost is never asked for by a second
//! start: the next question to the Machine tells what became of it.
use std::sync::Arc;

use tokio::sync::oneshot;

use super::{
    AppState, Command, CommandError, SYNC_START_ACK_TIMEOUT, StartOutcome, StartParams, now_ms,
};
use crate::{
    server::task_actor::{commands::NotStarted, starts::Start},
    store::{Store, background_commands::BackgroundCommandRecord as Record},
};

/// The outcome reaches the actor right after the caller. Far shorter than the time
/// after which the actor tells the session itself.
const HEARD: (u32, std::time::Duration) = (40, std::time::Duration::from_millis(50));

/// Let the actor start the command that it has just recorded, and wait for the Machine
/// as long as the main Store's way does.
pub(super) async fn through_actor(
    state: &Arc<AppState>,
    store: &Store,
    admitted: Record,
    params: StartParams,
) -> Result<StartOutcome, CommandError> {
    let id = admitted.command_id.as_str();
    let own = &state.background_commands;
    let (caller, answer) = oneshot::channel();
    let start = Start {
        owner: params.owner_user_id,
        account: params.provider_account_id.clone(),
        machine: params.target_machine_id,
        command: Command::Start {
            command_id: id.to_owned(),
            session_id: params.session_id,
            account_id: params.provider_account_id,
            workspace_root: params.workspace_root,
            source_path: params.source_path,
            cwd: params.cwd,
            command: params.command,
            deadline_ms: admitted.deadline_ms,
        },
        caller,
    };
    own.starts.keep(id, start);
    let uncertain = StartOutcome::Uncertain {
        command_id: id.to_owned(),
        operation_id: admitted.operation_id.clone(),
    };
    match store.start_moved_background_command(id).await {
        Ok(true) => {}
        started => {
            // What is taken back is never sent, whatever the actor heard.
            if own.starts.take(id).is_ok() {
                own.clear_inflight(id);
            }
            return match started {
                Err(error) => {
                    let error = format!("{error:#}");
                    tracing::warn!(command_id = id, error, "a start was not heard");
                    Ok(uncertain)
                }
                Ok(_) => Err(CommandError::Refused {
                    code: "stopped".into(),
                    message: "the command was stopped before it started. It did not run.".into(),
                }),
            };
        }
    }
    match tokio::time::timeout(SYNC_START_ACK_TIMEOUT, answer).await {
        Ok(Ok(Ok(started))) => {
            let mut record = admitted;
            record.run(started.started_at_ms, started.deadline_ms, now_ms());
            Ok(StartOutcome::Running(record))
        }
        Ok(Ok(Err(NotStarted { code, message }))) => {
            heard(store, id).await;
            Err(CommandError::Refused { code, message })
        }
        Ok(Err(_)) | Err(_) => Ok(uncertain),
    }
}

/// The caller knows of the refusal, so the session need not be told. If this fails, it
/// is told once more than needed.
async fn heard(store: &Store, id: &str) {
    let (times, pause) = HEARD;
    for _ in 0..times {
        match store.moved_background_command_heard(id).await {
            Ok(true) => return,
            Ok(false) => tokio::time::sleep(pause).await,
            Err(error) => {
                let error = format!("{error:#}");
                tracing::warn!(command_id = id, error, "a refusal is told again");
                return;
            }
        }
    }
}
