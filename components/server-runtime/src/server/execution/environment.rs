//! What a session's execution target says about its project environment.

use std::time::Duration;

use serde_json::{Value, json};

use super::AppState;
use crate::core::SessionMeta;
use crate::execution_protocol::{Command, Response as KeeperResponse, Scope};
use crate::machine_protocol::execution::{Action, Request, Response};

/// The keeper's key in its initialization.
const KEY: &str = "matrixEnvironment";
const TIMEOUT: Duration = Duration::from_secs(3);
const MAX_TEXT: usize = 240;

fn uncovered(reason: &str) -> Value {
    json!({"covered": false, "reason": reason})
}

/// The `environment` facet of one session. A target that cannot answer is
/// reported as such, never as an error: the facet only informs.
pub async fn facet(state: &AppState, meta: &SessionMeta) -> Value {
    let Some(record) = &meta.execution_binding else {
        return uncovered("no_execution_target");
    };
    if record.is_colocated() {
        return uncovered("colocated_runtime");
    }
    let Ok(binding) = record.decode() else {
        return uncovered("no_execution_target");
    };
    let scope = Scope::from_binding(&binding);
    let machine_id = binding.environment.machine_id.clone();
    let request = Request {
        service_id: state.service_id.clone(),
        machine_id: machine_id.clone(),
        action: Action::Call {
            session_id: meta.id.clone(),
            binding: Box::new(binding),
            command: Command::Describe,
        },
    };
    let reply = tokio::time::timeout(
        TIMEOUT,
        state
            .machine_control
            .execution_request(&machine_id, request),
    )
    .await;
    match reply {
        Ok(Ok(Response::Call {
            response:
                KeeperResponse::Ready {
                    scope: actual,
                    initialization,
                    ..
                },
        })) if actual == scope => project(initialization.get(KEY)),
        _ => uncovered("target_unavailable"),
    }
}

/// Only known fields, bounded; a path or a future field never passes.
#[must_use]
pub fn project(value: Option<&Value>) -> Value {
    let Some(value) = value.filter(|value| value["schema"] == 1) else {
        return uncovered("started_without_environment");
    };
    let text = |value: &Value| {
        value
            .as_str()
            .map(|text| text.chars().take(MAX_TEXT).collect::<String>())
    };
    let resources = &value["resources"];
    json!({
        "covered": true,
        "profile": text(&value["profile"]),
        "toolchain": {
            "kind": text(&value["toolchain"]["kind"]),
            "state": text(&value["toolchain"]["state"]),
            "reason": text(&value["toolchain"]["reason"]),
            "dropped": value["toolchain"]["dropped"].as_array().map(|names| {
                names.iter().filter_map(text).take(16).collect::<Vec<_>>()
            }),
        },
        "limits_enforced": resources["enforced"] == true,
        "limits": {
            "memory_mib": resources["memory_mib"].as_u64(),
            "cpu_weight": resources["cpu_weight"].as_u64(),
            "tasks_max": resources["tasks_max"].as_u64(),
        },
        "memory_peak_mib": resources["memory_peak_mib"].as_u64(),
        "out_of_memory_kills": resources["out_of_memory_kills"].as_u64(),
        "outside_limits": resources["outside"].as_array().map(|names| {
            names.iter().filter_map(text).take(8).collect::<Vec<_>>()
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_bounded_fields_reach_a_card() {
        assert_eq!(project(None)["covered"], false);
        assert_eq!(project(Some(&json!({"schema": 2})))["covered"], false);
        let facet = project(Some(&json!({
            "schema": 1,
            "profile": "standard",
            "activation": "/private/path",
            "future": "x",
            "toolchain": {"kind": "nix", "state": "failed", "reason": "r".repeat(10_000),
                "dropped": vec!["N".repeat(1000); 100]},
            "resources": {"enforced": true, "memory_mib": 23552, "out_of_memory_kills": 1},
        })));
        assert_eq!(facet["covered"], true);
        assert_eq!(facet["limits"]["memory_mib"], 23552);
        assert_eq!(facet["out_of_memory_kills"], 1);
        let text = facet.to_string();
        assert!(text.len() < 8192 && !text.contains("private") && !text.contains("future"));
    }
}
