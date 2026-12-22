//! The effects an automation's actor may ask for. Only `start_run` sends a
//! prompt. It is tried once: a prepared run is kept in memory, so after a
//! restart there is nothing left to send and the scheduler settles the run.
use std::sync::Arc;

use anyhow::Result;
use futures::future::BoxFuture;
use serde_json::{Value, json};

use super::{COMPONENT, push};
use crate::actor_ledger::EffectOutcome;
use crate::actor_runtime::{EffectHandler, EffectHandlers, EffectReply, EffectRequest};
use crate::server::AppState;

#[derive(Clone, Copy)]
enum Kind {
    StartRun,
    Due,
    Notify,
    Push,
}

struct Handler(Arc<AppState>, Kind);

pub(super) fn handlers(state: &Arc<AppState>) -> EffectHandlers {
    let handler = |kind| Handler(state.clone(), kind);
    EffectHandlers::default()
        .with(COMPONENT, "automation.start_run", handler(Kind::StartRun))
        .with(COMPONENT, "automation.due", handler(Kind::Due))
        .with(COMPONENT, "automation.notify", handler(Kind::Notify))
        .with(COMPONENT, "automation.push", handler(Kind::Push))
}

fn applied(result: Value) -> EffectReply {
    EffectReply {
        outcome: EffectOutcome::Applied,
        actual_minor: 0,
        result,
    }
}

fn refused(reason: &str) -> EffectReply {
    EffectReply {
        outcome: EffectOutcome::NotApplied,
        actual_minor: 0,
        result: json!({"reason": reason}),
    }
}

fn sent(result: std::result::Result<(), &'static str>) -> EffectReply {
    result.map_or_else(refused, |()| applied(Value::Null))
}

impl EffectHandler for Handler {
    fn sends_prompt(&self) -> bool {
        matches!(self.1, Kind::StartRun)
    }

    fn dispatch(&self, request: EffectRequest) -> BoxFuture<'_, Result<EffectReply>> {
        Box::pin(async move {
            let state = &self.0;
            Ok(match self.1 {
                Kind::StartRun => {
                    let run = request.payload["run_id"].as_str().unwrap_or_default();
                    let start = state.automations.launches.lock().remove(run);
                    match start {
                        Some(start) => sent(start().await),
                        None => refused("the Controller restarted before the run started"),
                    }
                }
                Kind::Due => {
                    state.automations.wake();
                    applied(Value::Null)
                }
                Kind::Notify => match push::targets(state, request.payload).await? {
                    Some(targets) => applied(targets),
                    None => refused("nobody needs to know"),
                },
                Kind::Push => sent(push::send(state, &request).await?),
            })
        })
    }
}
