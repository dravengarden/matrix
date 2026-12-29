//! Protocol 81 already carries ephemeral worker control messages in both
//! directions, fenced by worker epoch. Reserve an ID outside "aside:".
//! No quota data enters a session update, transcript, or model question.
use super::{
    Agent, ClientState, JsonRpcNotification, JsonRpcRequest, JsonRpcResponse, WireConnection,
};
use crate::runtime_wire::BtwEventPayload;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

const ID: &str = "account-windows-v1";

#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcNotification)]
#[notification(method = "quota/status_update")]
pub(in crate::acp) struct Update {
    pub(in crate::acp) pools: Vec<Value>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcRequest)]
#[request(method = "quota/status", response = Reply)]
struct Read {}
#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcResponse)]
struct Reply {
    pub(in crate::acp) pools: Vec<Value>,
}

fn meter(pool: &Value, window: &str) -> Option<Value> {
    let m = pool["meters"]
        .as_array()?
        .iter()
        .find(|m| m["window"] == window)?;
    let used = m["usedPercent"].as_u64().filter(|n| *n <= 100)?;
    let mut value = json!({"used":used});
    if let Some(reset) = m["resetsAt"]
        .as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|date| date.timestamp())
        .filter(|t| *t > 0)
    {
        value["reset"] = json!(reset);
    }
    Some(value)
}

pub(in crate::acp) fn report(state: &ClientState, pools: Option<&[Value]>, request: &str) {
    if state.provider_id != "codex" {
        return;
    }
    let mut value = json!({"read_ms":super::super::observed_at_ms()});
    if let Some(pool) = pools.and_then(|ps| ps.iter().find(|p| p["poolId"] == "codex")) {
        for (name, duration) in [("short", "PT5H"), ("week", "P7D")] {
            if let Some(m) = meter(pool, duration) {
                value[name] = m;
            }
        }
    }
    state.sink.btw_event(
        &state.session_id,
        request,
        ID,
        BtwEventPayload::Status {
            status: value.to_string(),
        },
    );
}

pub(super) fn refresh(
    state: Arc<ClientState>,
    cx: &WireConnection<Agent>,
    request: String,
) -> Result<(), super::Error> {
    if state.provider_id != "codex" || state.sink.session_is_managed_read_only(&state.session_id) {
        return Ok(());
    }
    let connection = cx.clone();
    cx.spawn(async move {
        let result = tokio::time::timeout(
            Duration::from_secs(10),
            connection.send_request(Read {}).block_task(),
        )
        .await;
        let reply = result.ok().and_then(Result::ok);
        report(&state, reply.as_ref().map(|r| r.pools.as_slice()), &request);
        Ok(())
    })
}
