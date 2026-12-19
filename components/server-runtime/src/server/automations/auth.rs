//! Owner reauthorization (4-point gate), Machine fingerprint pinning, fresh
//! browser step-up verification, and single-use approval challenge tokens
//! (`docs/automations.md` §4.1).

use std::io::Read as _;

use anyhow::{Context as _, Result};
use axum::http::StatusCode;
use matrix_server_auth::server::product_session_has_recent_step_up;

use super::super::{AppState, AuthenticatedProductRequest};
use crate::admin::AdminRole;
use crate::automations::sha256_prefixed;
use crate::prompt_origin::RequestCaller;
use crate::store::ProductUser;

pub const CHALLENGE_TTL_MS: i64 = 10 * 60 * 1_000;

/// Verify the owner is active, retains non-Viewer Cowboy permissions, and (if a
/// Provider account is pinned) the account still belongs to the owner and is
/// not revoked/disabled. Never rotates accounts.
pub async fn reauthorize_owner(
    state: &AppState,
    owner_user_id: &str,
    provider_account_id: Option<&str>,
) -> std::result::Result<ProductUser, &'static str> {
    let Some(store) = state.store.as_ref() else {
        return Err("store_unavailable");
    };
    let user = store
        .user_by_id(owner_user_id)
        .await
        .map_err(|_| "store_unavailable")?
        .ok_or("owner_not_found")?;
    if user.disabled_at_ms.is_some() {
        return Err("owner_disabled");
    }
    let observation = state
        .hub
        .observe_product_permissions(&user.username)
        .ok_or("permission_observation_unavailable")?;
    if !observation.current(&state.hub, &user.username)
        || matches!(observation.role(), AdminRole::Viewer)
    {
        return Err("owner_permission_revoked");
    }
    if let Some(account_id) = provider_account_id
        && !account_id.is_empty()
    {
        let registry = store
            .provider_accounts(owner_user_id)
            .await
            .map_err(|_| "store_unavailable")?;
        let exists = registry
            .accounts
            .iter()
            .any(|acct| acct.id.as_str() == account_id && acct.available());
        if !exists {
            return Err("pinned_provider_account_unavailable");
        }
    }
    Ok(user)
}

/// Interactive authenticated browser cookie check (without requiring recent step-up,
/// e.g. for inspecting a pending approval intent or updating browser push prefs).
pub fn require_interactive_browser(
    auth: &AuthenticatedProductRequest,
) -> std::result::Result<&str, (StatusCode, &'static str)> {
    let Some(session) = auth.cookie_session.as_ref() else {
        return Err((StatusCode::FORBIDDEN, "browser_approval_required"));
    };
    if auth.caller != RequestCaller::Person || session.principal_class == "automation" {
        return Err((StatusCode::FORBIDDEN, "browser_approval_required"));
    }
    if matches!(auth.principal.role, AdminRole::Viewer) {
        return Err((StatusCode::FORBIDDEN, "permission_denied"));
    }
    Ok(session.session_id.as_str())
}

/// Privileged approval actions (`create_challenge`, `approve`, `reject`,
/// `resume_circuit`, `archive`) require an interactive browser cookie session
/// with a FRESH step-up verification (`product_session_has_recent_step_up`).
/// Returns the bound `browser_session_id` on success, or `428 Precondition Required`
/// when step-up has expired.
pub fn require_stepped_up_browser(
    auth: &AuthenticatedProductRequest,
    now_ms: i64,
) -> std::result::Result<&str, (StatusCode, &'static str)> {
    let session_id = require_interactive_browser(auth)?;
    let Some(session) = auth.cookie_session.as_ref() else {
        return Err((StatusCode::FORBIDDEN, "browser_approval_required"));
    };
    if !product_session_has_recent_step_up(session, now_ms) {
        return Err((StatusCode::PRECONDITION_REQUIRED, "step_up_required"));
    }
    Ok(session_id)
}

/// Report whether the caller's interactive browser cookie currently satisfies
/// Cowboy's recent step-up threshold.
#[must_use]
pub fn browser_has_recent_step_up(auth: &AuthenticatedProductRequest, now_ms: i64) -> bool {
    auth.caller == RequestCaller::Person
        && auth
            .cookie_session
            .as_ref()
            .is_some_and(|session| product_session_has_recent_step_up(session, now_ms))
}

/// Non-Viewer product owner/operator check for staging, pausing, manual runs, intents.
pub fn require_mutable_principal(
    auth: &AuthenticatedProductRequest,
) -> std::result::Result<(), &'static str> {
    if matches!(auth.principal.role, AdminRole::Viewer) {
        return Err("permission_denied");
    }
    Ok(())
}

/// Compute the current enrollment fingerprint of a Machine from its persisted
/// public key. Fails closed if a non-local Machine is missing, revoked, or has
/// no enrolled public key (never returns an empty string).
pub async fn machine_fingerprint(
    state: &AppState,
    machine_id: &str,
) -> std::result::Result<String, &'static str> {
    if machine_id == "local" {
        return Ok("local".to_owned());
    }
    let Some(store) = state.store.as_ref() else {
        return Err("store_unavailable");
    };
    let machines = store
        .list_machines()
        .await
        .map_err(|_| "store_unavailable")?;
    let Some(machine) = machines.into_iter().find(|m| m.id == machine_id) else {
        return Err("machine_not_enrolled");
    };
    if machine.revoked {
        return Err("machine_revoked");
    }
    let pubkey = store
        .machine_public_key(machine_id)
        .await
        .map_err(|_| "store_unavailable")?
        .filter(|key| !key.trim().is_empty())
        .ok_or("machine_fingerprint_missing")?;
    Ok(sha256_prefixed(pubkey.as_bytes()))
}

/// Generate a fresh 256-bit single-use challenge token and its SHA-256 digest.
pub fn mint_challenge_token() -> Result<(String, String)> {
    let mut bytes = [0_u8; 32];
    std::fs::File::open("/dev/urandom")
        .context("opening /dev/urandom for approval challenge")?
        .read_exact(&mut bytes)
        .context("reading random challenge bytes")?;
    let mut hex = String::with_capacity(64);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    let digest = hash_token(&hex);
    Ok((hex, digest))
}

#[must_use]
pub fn hash_token(token: &str) -> String {
    sha256_prefixed(token.as_bytes())
}

/// Build a secret-free browser URL pointing at an opaque approval intent.
/// Confirmation secrets are never placed in URL query strings.
#[must_use]
pub fn build_intent_url(public_origins: &[String], automation_id: &str, intent_id: &str) -> String {
    let base = public_origins
        .first()
        .map(|s| s.trim_end_matches('/'))
        .unwrap_or("");
    format!("{base}/?automation={automation_id}&approval_intent={intent_id}")
}
