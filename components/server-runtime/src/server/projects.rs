//! Native project and AI-placement surface. Transport uses enrolled Machines;
//! Stormbird and directory naming are not project identities or routing rules.
use super::*;
use crate::machine_protocol::projects::Request;
use crate::project_placement::{Mode, Policy};

pub async fn policies(State(state): State<Arc<AppState>>) -> Response {
    let placement = state.project_placement.snapshot();
    // An empty list of policies would read as "everything is allowed".
    if placement.lost || placement.unavailable {
        let reason = if placement.lost {
            "Machine policies are lost"
        } else {
            "Machine policies are unavailable, try again"
        };
        return (StatusCode::SERVICE_UNAVAILABLE, reason).into_response();
    }
    no_store_json(
        StatusCode::OK,
        serde_json::to_value(placement).expect("placement JSON"),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyUpdate {
    expected_revision: String,
    policy: Policy,
    preferred: bool,
}

pub async fn update_policy(
    State(state): State<Arc<AppState>>,
    Path(machine): Path<String>,
    Json(request): Json<PolicyUpdate>,
) -> Response {
    let Some(store) = &state.store else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let machines = match store.list_machines().await {
        Ok(machines) => machines,
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    let enrolled = |id: &str| machines.iter().any(|m| m.id == id && !m.revoked);
    if !enrolled(&machine)
        || request
            .policy
            .remote_targets
            .as_ref()
            .is_some_and(|targets| {
                targets.len() > 256 || targets.iter().any(|id| id == &machine || !enrolled(id))
            })
    {
        return (
            StatusCode::BAD_REQUEST,
            "Choose enrolled target Machines distinct from this runtime",
        )
            .into_response();
    }
    if request.preferred && request.policy.agent_mode == Mode::Disabled {
        return (
            StatusCode::BAD_REQUEST,
            "A disabled AI runtime cannot be preferred",
        )
            .into_response();
    }
    let placement = state.project_placement.clone();
    // The whole edit, with what follows from it, also when the client is gone.
    let saved = tokio::task::spawn_blocking(move || {
        placement.update_and(
            &request.expected_revision,
            machine.clone(),
            request.policy,
            request.preferred,
            |value| {
                let rev = crate::supervisor::p10::numeric_policy_revision(&value.revision);
                crate::supervisor::p10::global_egress_tracker().note_policy_change(&machine, rev);
                crate::supervisor::p10::global_egress_tracker().note_policy_change_all(rev);
            },
        )
    });
    let Ok(saved) = saved.await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    match saved {
        Ok(value) => no_store_json(
            StatusCode::OK,
            serde_json::to_value(value).expect("placement JSON"),
        ),
        Err(error) => {
            let status = if state.project_placement.snapshot().unavailable {
                StatusCode::SERVICE_UNAVAILABLE
            } else {
                StatusCode::CONFLICT
            };
            (status, error.to_string()).into_response()
        }
    }
}

pub async fn list(State(state): State<Arc<AppState>>, Path(machine): Path<String>) -> Response {
    request(State(state), Path(machine), Json(Request::List)).await
}

pub async fn request(
    State(state): State<Arc<AppState>>,
    Path(machine): Path<String>,
    Json(request): Json<Request>,
) -> Response {
    match state
        .machine_control
        .project_request(&machine, request)
        .await
    {
        Ok(value) => no_store_json(StatusCode::OK, value),
        Err(error) => (StatusCode::CONFLICT, error).into_response(),
    }
}

#[derive(Deserialize)]
pub struct PlacementQuery {
    machine_id: String,
}

/// One readiness lookup per target, regardless of how many AI installations
/// are available. The create endpoints recheck policy and exact generations.
pub async fn placements(
    State(state): State<Arc<AppState>>,
    Query(query): Query<PlacementQuery>,
) -> Response {
    use super::execution::sessions::{accepts, executor, providers};
    let Some(store) = &state.store else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let machines = match store.list_machines().await {
        Ok(machines) => machines,
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    let policy = state.project_placement.snapshot();
    if !machines
        .iter()
        .any(|m| m.id == query.machine_id && !m.revoked)
    {
        return (StatusCode::NOT_FOUND, "Unknown project Machine").into_response();
    }
    let remote_executor = if machines.iter().any(|m| {
        m.id != query.machine_id
            && policy.allows(&m.id, &query.machine_id)
            && state.runtime_router.connected(&m.id)
    }) {
        executor(&state, &query.machine_id).await.ok()
    } else {
        None
    };
    let mut placements = Vec::new();
    for machine in &machines {
        if machine.revoked
            || !state.runtime_router.connected(&machine.id)
            || !state.runtime_router.connected(&query.machine_id)
            || !policy.allows(&machine.id, &query.machine_id)
        {
            continue;
        }
        let inventory = providers(machine);
        let remote = machine.id != query.machine_id;
        for installed in &inventory {
            if !state
                .supervisor
                .runtime_allowed(&installed.plugin_id, &machine.id)
            {
                continue;
            }
            // Accounts are selected after installation discovery. The default
            // Service credential says nothing about a named native account.
            // Session creation still resolves the selected account's authority.
            if let Ok(generation) = resolve_provider_generation_with_auth(
                &state.provider_catalog,
                &state.plugin_catalog,
                &inventory,
                &installed.plugin_id,
                SchedulingAuthentication::Discovery,
            ) && (remote
                || !super::colocated_preparation::requires_split(
                    &state,
                    &installed.plugin_id,
                    &machine.id,
                    Some((&generation.version, &generation.digest)),
                ))
                && (!remote
                    || remote_executor
                        .as_ref()
                        .is_some_and(|executor| accepts(&generation.behavior, executor)))
                && (remote
                    || installed.plugin_id != "antigravity"
                    || super::colocated_preparation::supports_generation(
                        &state,
                        &machine.id,
                        &generation.version,
                        &generation.digest,
                    ))
            {
                placements.push(serde_json::json!({"runtime_machine_id":machine.id,"provider":installed.plugin_id,"mode":if remote {"remote"} else {"local"}}));
            }
        }
    }
    no_store_json(
        StatusCode::OK,
        serde_json::json!({"machine_id":query.machine_id,"default_runtime_machine_id":policy.default_runtime_machine_id,"placements":placements}),
    )
}
