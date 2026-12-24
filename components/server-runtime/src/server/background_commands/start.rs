//! The start of a command whose record is in the Home ledger. Its actor asks for the
//! start once, as an effect, and the handler here sends it to the Machine. An answer
//! that got lost is never asked for by a second start: the next question to the
//! Machine tells what became of it.
use std::sync::Arc;

use anyhow::{Result, bail};
use futures::future::BoxFuture;
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::{
    AppState, BackgroundCommandRpcError, Command, CommandError, DETACHED_START_RPC_TIMEOUT,
    Response, SYNC_START_ACK_TIMEOUT, StartOutcome, StartParams, now_ms,
};
use crate::{
    actor_ledger::EffectOutcome,
    actor_runtime::{EffectHandler, EffectHandlers, EffectReply, EffectRequest, RustActor as _},
    server::task_actor::{
        TaskActor,
        commands::{NotStarted, START, Started},
        starts::{Start, Told},
    },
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

struct Handler(Arc<AppState>);

pub fn handlers(handlers: EffectHandlers, state: &Arc<AppState>) -> EffectHandlers {
    handlers.with(TaskActor::COMPONENT, START, Handler(state.clone()))
}

fn not_applied(why: &NotStarted) -> EffectReply {
    EffectReply {
        outcome: EffectOutcome::NotApplied,
        actual_minor: 0,
        result: json!(why),
    }
}

/// What the Machine's answer proves. An error proves nothing, and nobody sends again.
fn proven(answer: Result<Response, BackgroundCommandRpcError>) -> Result<Told> {
    Ok(match answer {
        Ok(Response::Started {
            started_at_ms,
            deadline_ms,
            ..
        }) => Ok(Started {
            started_at_ms,
            deadline_ms,
        }),
        Ok(Response::Refused { code, message }) => Err(NotStarted { code, message }),
        Err(BackgroundCommandRpcError::NotDispatched(code)) => Err(NotStarted {
            message: format!("background command start not dispatched: {code}"),
            code,
        }),
        Err(BackgroundCommandRpcError::Uncertain(message)) => bail!("{message}"),
        Ok(_) => bail!("unexpected response to background command start"),
    })
}

impl Handler {
    /// Whether the account may still start it. Nothing is sent before a yes.
    async fn refusal(&self, start: &Start) -> Option<NotStarted> {
        let (code, message) = match self.0.store.as_ref() {
            None => ("store_unavailable", "there is no store".into()),
            Some(store) => {
                let asked = store
                    .background_command_account_refusal(&start.owner, &start.account)
                    .await;
                match asked {
                    Ok(refusal) => refusal?,
                    Err(error) => ("store_unavailable", format!("{error:#}")),
                }
            }
        };
        Some(NotStarted {
            code: code.into(),
            message,
        })
    }

    async fn send(&self, id: &str) -> Result<EffectReply> {
        let start = match self.0.background_commands.starts.take(id) {
            Ok(start) => start,
            Err(why) => return Ok(not_applied(&why)),
        };
        let told = match self.refusal(&start).await {
            Some(why) => Err(why),
            None => {
                let answer = self.0.machine_control.background_command(
                    &start.machine,
                    start.command,
                    DETACHED_START_RPC_TIMEOUT,
                );
                proven(answer.await)?
            }
        };
        let reply = match &told {
            Ok(started) => EffectReply {
                outcome: EffectOutcome::Applied,
                actual_minor: 0,
                result: json!(started),
            },
            Err(why) => not_applied(why),
        };
        // Nobody may be waiting any more. Then the actor tells the session.
        let _ = start.caller.send(told);
        Ok(reply)
    }
}

impl EffectHandler for Handler {
    fn sends_prompt(&self) -> bool {
        false
    }

    fn dispatch(&self, request: EffectRequest) -> BoxFuture<'_, Result<EffectReply>> {
        Box::pin(async move {
            let Some(id) = request.payload.get("command").and_then(Value::as_str) else {
                bail!("a start without a command")
            };
            let sent = self.send(id).await;
            self.0.background_commands.clear_inflight(id);
            sent
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_clear_answer_is_an_outcome() {
        let refused = Response::Refused {
            code: "machine_capacity".into(),
            message: "full".into(),
        };
        let why = proven(Ok(refused)).unwrap().unwrap_err();
        assert_eq!(why.code, "machine_capacity");
        let offline = BackgroundCommandRpcError::NotDispatched("offline".into());
        let why = proven(Err(offline)).unwrap().unwrap_err();
        assert_eq!(why.code, "offline");
        let lost = BackgroundCommandRpcError::Uncertain("no answer".into());
        assert!(proven(Err(lost)).is_err());
    }
}
