//! Owner actions on account controls (HTTP; Cowboy MCP reaches them through
//! `control.apply` `accounts.control` and `sessions.acknowledge_uncertain_effect`).
//!
//! The kill switch writes `blocked` and its stop fences durably before any
//! Machine is asked to stop; the fences then stop and confirm every unit.
//! Admission edits the Service configuration through its checked writer.
use super::*;
use crate::account_controls::OwnerAction;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Admit,
    Unadmit,
    Clear,
    Block,
    Unblock,
    StopUnits,
    /// History-preserving native logout after a confirmed kill switch.
    Logout,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlRequest {
    action: Action,
    /// The control revision read from `accounts.list`; required to lower a
    /// state (clear, unblock), so a newer refusal is never cleared blindly.
    #[serde(default)]
    expected_revision: Option<i64>,
    /// Required by the actions that interrupt running work or sign the
    /// account out (block, logout).
    #[serde(default)]
    confirm: bool,
}

impl ControlRequest {
    pub fn requires_person(&self) -> bool {
        !matches!(
            self.action,
            Action::Unadmit | Action::Block | Action::StopUnits
        )
    }
}

fn refusal(code: &str) -> Response {
    let status = match code {
        "permission_denied" => StatusCode::FORBIDDEN,
        "account_unavailable" | "session_not_found" => StatusCode::NOT_FOUND,
        "unavailable" | "outcome_unknown" => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::CONFLICT,
    };
    (status, Json(json!({"error":{"code":code}}))).into_response()
}

pub async fn http_control(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(account): Path<String>,
    Json(request): Json<ControlRequest>,
) -> Response {
    if request.requires_person()
        && let Some(refusal) = auth.account_write_refusal()
    {
        return refusal;
    }
    let owner = auth.principal.role == crate::admin::AdminRole::Owner;
    match apply(&state, &auth.principal.user_id, owner, &account, &request).await {
        Ok(value) => Json(value).into_response(),
        Err(code) => refusal(code),
    }
}

/// One owner action on `account`.
pub async fn apply(
    state: &Arc<AppState>,
    user: &str,
    service_owner: bool,
    account: &str,
    request: &ControlRequest,
) -> Result<Value, &'static str> {
    let store = state.store.as_ref().ok_or("unavailable")?;
    let controls = of(state).ok_or("unavailable")?;
    let id: ProviderAccountId = account.parse().map_err(|_| "account_unavailable")?;
    let registry = store
        .provider_accounts(user)
        .await
        .map_err(|_| "unavailable")?;
    let card = registry
        .accounts
        .iter()
        .find(|card| card.id == id && has_controls(&card.provider_id))
        .ok_or("account_unavailable")?;
    let requires_admission = crate::provider_account::requires_service_admission(&card.provider_id);
    controls.refresh().await.map_err(|_| "unavailable")?;
    let control = controls.cache.control(account);
    // Only a hold that is there already can be ended.
    let ends = matches!(request.action, Action::Clear | Action::Unblock);
    if !keeps_holds(&card.provider_id) && !(ends && control.is_some()) {
        return Err("account_unavailable");
    }
    let control = control.unwrap_or_else(|| initial(account, user, &card.provider_id));
    match request.action {
        Action::Admit | Action::Unadmit => {
            if !requires_admission {
                return Err("action_unsupported");
            }
            if !service_owner {
                return Err("permission_denied");
            }
            // Serialized with every dispatch's final eligibility check: once
            // this returns, no prompt of the account is handed off under the
            // previous admission.
            let _write = controls.cache.writes.lock().await;
            set_admitted(state, &id, request.action == Action::Admit).await?;
        }
        Action::StopUnits => {
            // `stop_units` strictly retries already-queued unconfirmed Machine
            // fences (e.g. after `block` or suspension); use `block` to stop
            // running units on an active account.
            let has_unconfirmed = controls
                .cache
                .account_fences(account)
                .iter()
                .any(|fence| fence.state != FenceState::Confirmed);
            if !has_unconfirmed {
                return Err("no_unconfirmed_fences");
            }
            controls.run_fences();
        }
        Action::Logout => {
            if !requires_admission {
                return Err("action_unsupported");
            }
            if super::super::portable::scope(state, &id, &card.provider_id).is_some() {
                return Err("portable_history_preserving_logout_unsupported");
            }
            controls
                .request_logout(&control, user, request.confirm)
                .await?;
        }
        Action::Clear | Action::Unblock | Action::Block => {
            let owner_action = match request.action {
                Action::Clear => OwnerAction::Clear,
                Action::Unblock => OwnerAction::Unblock,
                _ => OwnerAction::Block,
            };
            // A quota hold may outlast the durable limit, so an `ok` account
            // that still holds a group can be cleared too.
            let next = policy::owner_transition(owner_action, control.state)?.or_else(|| {
                (request.action == Action::Clear && controls.quota_held(account, &control))
                    .then_some(AccountState::Ok)
            });
            if request.action == Action::Block && !request.confirm {
                return Err("confirmation_required");
            }
            if let Some(next) = next {
                // Lowering a state needs the revision the owner reviewed;
                // the kill switch applies over any revision.
                let expected = if request.action == Action::Block {
                    None
                } else {
                    Some(
                        request
                            .expected_revision
                            .ok_or("expected_revision_required")?,
                    )
                };
                let reason = match request.action {
                    Action::Block => "owner_block",
                    Action::Unblock => "owner_unblock",
                    _ => "owner_clear",
                };
                controls
                    .enter(&control, next, reason, None, expected, false)
                    .await?;
            }
        }
    }
    let registry = store
        .provider_accounts(user)
        .await
        .map_err(|_| "unavailable")?;
    let value = super::read_value(state, &registry);
    let current = value["accounts"]
        .as_array()
        .and_then(|accounts| accounts.iter().find(|entry| entry["account_id"] == account))
        .cloned()
        .unwrap_or(Value::Null);
    Ok(json!({"status":"committed","account":current}))
}

impl Controls {
    /// Backwards-compatible idempotent acknowledgement endpoint: uncertain
    /// effects no longer park session queues, so acknowledging any existing
    /// session succeeds without modifying durable state.
    pub async fn acknowledge(&self, session: &str, sequence: u64) -> Result<u64, &'static str> {
        if self.env.session(session).is_none() {
            return Err("session_not_found");
        }
        Ok(sequence)
    }
}

/// Add or remove `account` in `accounts.antigravity_admitted` through the
/// Service configuration's checked writer; the watcher applies it live.
async fn set_admitted(
    state: &AppState,
    account: &ProviderAccountId,
    admit: bool,
) -> Result<(), &'static str> {
    let path = state.service_config_path.clone();
    let id = account.as_str().to_owned();
    let report = tokio::task::spawn_blocking(move || {
        let current = crate::config::editable(crate::config::Scope::Service, &path)
            .map_err(|_| "configuration_unavailable")?;
        let revision = current["revision"]
            .as_str()
            .ok_or("configuration_unavailable")?;
        let mut admitted: Vec<String> = current["values"]["accounts"]["antigravity_admitted"]
            .as_array()
            .map(|ids| {
                ids.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        if admitted.contains(&id) == admit {
            return Ok(None);
        }
        if admit {
            admitted.push(id);
        } else {
            admitted.retain(|other| *other != id);
        }
        crate::config::patch_checked(
            crate::config::Scope::Service,
            &path,
            revision,
            &json!({"accounts.antigravity_admitted": admitted}),
            || Ok(()),
        )
        .map(Some)
        .map_err(|error| match error.to_string().as_str() {
            "revision_conflict" => "revision_conflict",
            _ => "invalid_configuration",
        })
    })
    .await
    .map_err(|_| "unavailable")??;
    // Applied live now, under the caller's writer lock, rather than when the
    // file watcher notices the edit: the next dispatch check sees it.
    if let Some(report) = report {
        state.service_config.reload(&report);
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Acknowledge {
    sequence: u64,
}

/// The owner reviewed the workspace after an uncertain target effect:
/// release the session's parked queue for exactly that sequence.
pub async fn http_acknowledge(
    State(state): State<Arc<AppState>>,
    Path(session): Path<String>,
    Json(request): Json<Acknowledge>,
) -> Response {
    match acknowledge(&state, &session, request.sequence).await {
        Ok(value) => Json(value).into_response(),
        Err(code) => refusal(code),
    }
}

pub async fn acknowledge(
    state: &Arc<AppState>,
    session: &str,
    sequence: u64,
) -> Result<Value, &'static str> {
    of(state)
        .ok_or("unavailable")?
        .acknowledge(session, sequence)
        .await?;
    Ok(json!({"status":"committed","session_id":session,"acknowledged":sequence}))
}
