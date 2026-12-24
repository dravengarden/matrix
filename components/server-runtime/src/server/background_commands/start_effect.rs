//! Sends the start that the actor of a command asked for, once. It prompts nobody.
use std::sync::Arc;

use anyhow::{Result, bail};
use futures::future::BoxFuture;
use serde_json::{Value, json};

use super::{AppState, BackgroundCommandRpcError, DETACHED_START_RPC_TIMEOUT, Response};
use crate::{
    actor_ledger::EffectOutcome,
    actor_runtime::{EffectHandler, EffectHandlers, EffectReply, EffectRequest, RustActor as _},
    server::task_actor::{
        TaskActor,
        commands::{NotStarted, START, Started},
        starts::{Start, Told},
    },
};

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
