//! Agent API surface of Swarm. The swarm's actor decides and remembers each
//! operation; this only parses arguments and shapes answers.
use std::sync::Arc;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::super::AppState;
use super::super::swarms::{
    self, Describe, MemberAction, PlanTaskInput, ReadBoardRequest, SwarmError,
    session_supports_swarm,
};
use super::{ActionError, only_keys};
use crate::core::SessionMeta;

fn answer(result: Result<Value, SwarmError>) -> Value {
    let error = match result {
        Ok(value) => return json!({"schema": 1, "state": "ok", "value": value}),
        Err(error) => error,
    };
    let message = match error.code {
        "storage_error" | "invalid_model" => super::errors::action_hint("swarm", error.code),
        _ => error.message,
    };
    json!({"schema": 1, "state": "error", "error": {"code": error.code, "message": message}})
}

/// Whether `meta` may coordinate a swarm.
#[must_use]
pub(super) fn swarm_ready(state: &AppState, meta: &SessionMeta) -> bool {
    session_supports_swarm(state, &meta.id)
}

pub(super) async fn read_status(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    args: &Value,
) -> Result<Value, String> {
    only_keys(args, &[])?;
    let view = swarms::swarm_status(state, &meta.id)
        .await
        .map_err(|error| error.code.to_owned())?;
    serde_json::to_value(view).map_err(|_| "unavailable".to_owned())
}

pub(super) fn read_models(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    args: &Value,
) -> Result<Value, String> {
    only_keys(args, &[])?;
    swarms::swarm_models(state, &meta.id).map_err(|error| error.code.to_owned())
}

/// Read the board without moving the caller's position.
pub(super) async fn read_board_peek(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    args: &Value,
) -> Result<Value, String> {
    only_keys(args, &["channel", "since", "limit"])?;
    let mut request: ReadBoardRequest =
        serde_json::from_value(args.clone()).map_err(|_| "invalid_argument".to_owned())?;
    request.peek = true;
    swarms::swarm_read(state, &meta.id, None, request)
        .await
        .map_err(|error| error.code.to_owned())
}

#[derive(Deserialize)]
struct ClaimArgs {
    #[serde(default)]
    channel: Option<String>,
}

#[derive(Deserialize)]
struct CompleteTaskArgs {
    task_id: String,
    #[serde(default)]
    summary: String,
}

#[derive(Deserialize)]
struct ModelArgs {
    name: String,
    model: String,
}

#[derive(Deserialize)]
struct MemberArgs {
    #[serde(alias = "member_id")]
    name: String,
}

#[derive(Deserialize)]
struct TitleArgs {
    title: String,
}

#[derive(Deserialize)]
struct PlanArgs {
    #[serde(default)]
    plan: Value,
    #[serde(default)]
    tasks: Vec<PlanTaskInput>,
}

fn parse<T: DeserializeOwned>(args: Value) -> Result<T, ActionError> {
    serde_json::from_value(args).map_err(ActionError::from)
}

pub(super) async fn execute(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    action: &str,
    args: Value,
    operation: &str,
) -> Result<Value, ActionError> {
    let session = meta.id.as_str();
    let result = match action {
        "swarm.read" => swarms::swarm_read(state, session, Some(operation), parse(args)?).await,
        "swarm.add" => swarms::swarm_add(state, session, operation, parse(args)?).await,
        "swarm.post" => {
            swarms::swarm_post(state, session, Some(operation), false, parse(args)?).await
        }
        "swarm.claim" => {
            let ClaimArgs { channel } = parse(args)?;
            swarms::swarm_claim(state, session, operation, channel.as_deref()).await
        }
        "swarm.complete_task" => {
            let CompleteTaskArgs { task_id, summary } = parse(args)?;
            swarms::swarm_complete_task(state, session, operation, &task_id, &summary).await
        }
        "swarm.model" => {
            let ModelArgs { name, model } = parse(args)?;
            swarms::swarm_model(state, session, operation, &name, &model).await
        }
        "swarm.kill" | "swarm.stop" | "swarm.resume" => {
            let MemberArgs { name } = parse(args)?;
            let change = match action {
                "swarm.kill" => MemberAction::Kill,
                "swarm.stop" => MemberAction::Hold,
                _ => MemberAction::Resume,
            };
            swarms::change_member(state, session, Some(operation), &name, change).await
        }
        "swarm.title" => {
            let TitleArgs { title } = parse(args)?;
            swarms::swarm_describe(state, session, operation, Describe::Title(title)).await
        }
        "swarm.plan" => {
            let PlanArgs { plan, mut tasks } = parse(args)?;
            if tasks.is_empty() {
                let nested = plan["tasks"].clone();
                tasks = serde_json::from_value(nested).unwrap_or_default();
            }
            swarms::swarm_describe(state, session, operation, Describe::Plan(plan, tasks)).await
        }
        "swarm.close" => swarms::close_swarm(state, session, Some(operation)).await,
        _ => return Err("invalid_action".into()),
    };
    Ok(answer(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::capability_exposure::test_support::Fixture;

    #[tokio::test]
    async fn swarm_is_refused_when_disabled_and_unavailable_without_its_pack() {
        let fixture = Fixture::new(Arc::new(crate::server::agent_api::Bridge)).await;
        let state = &fixture.state;
        let parent = fixture.add("swarm-parent", "antigravity", true).await;
        let add = json!({"name": "worker", "brief": "Inspect"});
        let refused = execute(state, &parent, "swarm.add", add, "add")
            .await
            .unwrap();
        assert_eq!(refused["error"]["code"], "capability_disabled");
        assert!(!swarm_ready(state, &parent));
        for (action, args) in [
            ("swarm.post", json!({"body": "hello"})),
            ("swarm.title", json!({"title": "New"})),
            ("swarm.close", json!({})),
        ] {
            let answer = execute(state, &parent, action, args, action).await.unwrap();
            assert_eq!(answer["error"]["code"], "swarm_unavailable", "{action}");
        }
        assert_eq!(
            read_status(state, &parent, &json!({})).await.unwrap_err(),
            "swarm_unavailable"
        );
    }
}
