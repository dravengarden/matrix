//! The project environment of an execution target: what the Controller selects
//! for a session's next keeper, and what the target says about a running one.

use std::time::Duration;

use serde_json::{Value, json};

use super::AppState;
use crate::core::SessionMeta;
use crate::execution_protocol::{Command, Response as KeeperResponse, Scope};
use crate::machine_protocol::execution::{Action, Request, Response};
use crate::machine_protocol::{
    PROJECT_ACCESS_PROTOCOL_VERSION, PROJECT_ENVIRONMENT_PROTOCOL_VERSION,
};
use crate::project_environment::Selection;

/// The keeper's key in its initialization.
const KEY: &str = "matrixEnvironment";
const ISOLATION_KEY: &str = "matrixIsolation";
const TIMEOUT: Duration = Duration::from_secs(3);
const MAX_TEXT: usize = 240;

/// Why a session's environment could not be selected.
#[derive(Debug, PartialEq, Eq)]
pub enum SelectError {
    /// The same request may succeed later.
    NotReady(String),
    /// Someone has to change the document or update the Machine first.
    Refused(String),
}

impl SelectError {
    #[must_use]
    pub fn into_message(self) -> String {
        match self {
            Self::NotReady(message) | Self::Refused(message) => message,
        }
    }
}

/// The request that must be answered before a keeper is prepared or replaced.
/// `None` when the Machine predates environments and the project has none.
///
/// # Errors
/// When the document cannot be read, or the Machine cannot honour it.
pub async fn selection(
    state: &AppState,
    meta: &SessionMeta,
    machine_id: &str,
    project: &str,
) -> Result<Option<Action>, SelectError> {
    let document = match (&state.store, &meta.owner_user_id) {
        (Some(store), Some(owner)) => store
            .p10_project_environment(owner, project)
            .await
            .map_err(|error| {
                tracing::warn!(%error, project, "project environment not readable");
                SelectError::NotReady(format!("Cannot read the project environment of {project}"))
            })?,
        _ => None,
    };
    // The default is sent too: it clears what an earlier document left behind.
    let selection = document.map_or_else(
        || Selection::default_for(project),
        |document| document.selection,
    );
    let needed = if selection.sets_access() {
        PROJECT_ACCESS_PROTOCOL_VERSION
    } else {
        PROJECT_ENVIRONMENT_PROTOCOL_VERSION
    };
    if state.machine_control.machine_supports(machine_id, needed) {
        return Ok(Some(Action::SelectEnvironment {
            session_id: meta.id.clone(),
            workspace_id: project.to_owned(),
            selection: Box::new(selection),
        }));
    }
    let overridden = selection.overridden();
    if overridden.is_empty() {
        return Ok(None);
    }
    // Offline Machines support nothing; only a connected one is too old.
    if state
        .machine_control
        .operation_connection(machine_id)
        .is_err()
    {
        return Err(SelectError::NotReady(format!(
            "Machine {machine_id} is not connected"
        )));
    }
    Err(SelectError::Refused(format!(
        "Machine {machine_id} must be updated (execution protocol {needed}, \
         project environments) before it can honour {} of project {project}.",
        overridden.join(", ")
    )))
}

/// Read the target's answer to [`selection`].
///
/// # Errors
/// When the target did not store the selection.
pub fn selected(response: Response) -> Result<(), SelectError> {
    match response {
        Response::EnvironmentSelected => Ok(()),
        Response::EnvironmentRefused { refused } => Err(SelectError::Refused(format!(
            "The project environment was refused: {refused}"
        ))),
        _ => Err(SelectError::NotReady(
            "The target did not accept the project environment".into(),
        )),
    }
}

/// The `environment` facet of one project: what its next keeper asks for.
pub async fn project_facet(state: &AppState, owner: &str, project: &str) -> Option<Value> {
    let store = state.store.as_ref()?;
    let document = store.p10_project_environment(owner, project).await.ok()?;
    let (slug, revision, selection) = match document {
        Some(found) => (Some(found.slug), Some(found.revision), found.selection),
        None => (None, None, Selection::default_for(project)),
    };
    let limits = selection.limits();
    Some(json!({
        "document": slug.map(|slug| format!("project-environments/{slug}")),
        "revision": revision,
        "profile": selection.profile.as_str(),
        "toolchain": {"kind": selection.toolchain.as_str()},
        "limits": {
            "memory_mib": limits.memory_mib,
            "cpu_weight": limits.cpu_weight,
            "tasks_max": limits.tasks_max,
        },
        // Names only: `env.NAME`.
        "overridden": selection.overridden(),
        "writable": store.environment_reader_floor() >= 1,
        "access_writable": store.environment_reader_floor() >= 2,
        "access": selection.access,
        "write": selection.write,
    }))
}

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
        })) if actual == scope => with_isolation(
            project(initialization.get(KEY)),
            initialization.get(ISOLATION_KEY),
        ),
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
        "overridden": value["overridden"].as_array().map(|names| {
            names.iter().filter_map(text).take(40).collect::<Vec<_>>()
        }).unwrap_or_default(),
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

/// Room for the project's own directories, beside everything else.
const MAX_WRITE_BYTES: usize = 2048;

/// Add what the session may reach. A keeper from before isolation says
/// nothing, and neither does the facet.
fn with_isolation(mut facet: Value, isolation: Option<&Value>) -> Value {
    let Some(isolation) = isolation.filter(|value| value["schema"] == 1) else {
        return facet;
    };
    let isolated = isolation["isolated"] == true;
    facet["isolated"] = json!(isolated);
    facet["security_boundary"] = json!(isolation["security_boundary"] == true);
    if !isolated {
        return facet;
    }
    let texts = |value: &Value, most: usize, mut room: usize| -> Vec<String> {
        let entries = value.as_array().into_iter().flatten().take(most);
        entries
            .filter_map(Value::as_str)
            .take_while(|text| {
                let fits = text.len() <= room;
                room = room.saturating_sub(text.len());
                fits
            })
            .map(str::to_owned)
            .collect()
    };
    let write = texts(&isolation["write"], 16, MAX_WRITE_BYTES);
    let total = isolation["write_total"]
        .as_u64()
        .or_else(|| Some(isolation["write"].as_array()?.len() as u64));
    facet["access"] = json!(texts(&isolation["access"], 16, 512));
    if total.is_some_and(|total| total > write.len() as u64) {
        facet["write_total"] = json!(total);
    }
    facet["write"] = json!(write);
    facet["machine_writable"] = json!(isolation["machine_writable"].as_u64());
    facet
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolation_is_added_without_outgrowing_the_facet() {
        let plain = project(None);
        assert_eq!(with_isolation(plain.clone(), None), plain);
        let open = json!({"schema": 1, "isolated": false, "security_boundary": false});
        let open = with_isolation(plain.clone(), Some(&open));
        assert_eq!(open["isolated"], false);
        assert!(open.get("write").is_none());
        let isolated = with_isolation(
            plain,
            Some(&json!({
                "schema": 1, "isolated": true, "access": ["cloudflare"],
                "write": vec!["/x".repeat(500); 16], "machine_writable": 9,
                "security_boundary": false, "scratch": "/private/path",
            })),
        );
        assert_eq!(isolated["access"], json!(["cloudflare"]));
        assert_eq!(isolated["write"].as_array().unwrap().len(), 2);
        assert_eq!(isolated["write_total"], 16);
        assert_eq!(isolated["machine_writable"], 9);
        assert_eq!(isolated["security_boundary"], false);
        let text = isolated.to_string();
        assert!(text.len() < 4096 && !text.contains("private"));
    }

    #[test]
    fn only_known_bounded_fields_reach_a_card() {
        assert_eq!(project(None)["covered"], false);
        assert_eq!(project(Some(&json!({"schema": 2})))["covered"], false);
        let facet = project(Some(&json!({
            "schema": 1,
            "profile": "standard",
            "activation": "/private/path",
            "future": "x",
            "overridden": ["env.RUST_LOG", 1],
            "toolchain": {"kind": "nix", "state": "failed", "reason": "r".repeat(10_000),
                "dropped": vec!["N".repeat(1000); 100]},
            "resources": {"enforced": true, "memory_mib": 23552, "out_of_memory_kills": 1},
        })));
        assert_eq!(facet["covered"], true);
        assert_eq!(facet["limits"]["memory_mib"], 23552);
        assert_eq!(facet["overridden"], json!(["env.RUST_LOG"]));
        assert_eq!(facet["out_of_memory_kills"], 1);
        let text = facet.to_string();
        assert!(text.len() < 8192 && !text.contains("private") && !text.contains("future"));
    }
}
