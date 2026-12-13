//! Admission of agent-initiated use of an Account (`req-ap7s01`).
//!
//! Evaluated after a target resolves to a concrete Account and before any
//! session row, worker, credential projection or vendor request exists.
use super::*;
use crate::provider_account::ProviderAccountId;
use crate::store::provider_accounts::agent_use::AgentInitiatedUse;

pub const DENIED: &str = "agent_initiated_use_denied";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallerKind {
    /// A person acting interactively (Web or CLI).
    PersonInteractive,
    /// Anything that does not come from a person: MCP, children, automations.
    AgentInitiated,
}

impl CallerKind {
    pub fn of(auth: &AuthenticatedProductRequest) -> Self {
        if auth.is_person() {
            Self::PersonInteractive
        } else {
            Self::AgentInitiated
        }
    }
}

/// A typed refusal. It names the Account label, never a credential.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub account_label: String,
}

impl Refusal {
    pub fn message(&self) -> String {
        format!(
            "Account \"{}\" is owner-started only; the owner can allow agents to start sessions with it in Settings > Accounts",
            self.account_label
        )
    }

    pub fn body(&self) -> Value {
        json!({"error":{"code":self.code,"account":self.account_label}})
    }
}

async fn label(
    state: &AccountsState,
    owner: &str,
    provider: &str,
    id: &ProviderAccountId,
) -> String {
    let Some(db) = state.store.as_ref() else {
        return provider.to_owned();
    };
    db.provider_accounts(owner)
        .await
        .ok()
        .and_then(|registry| {
            registry
                .accounts
                .into_iter()
                .find(|account| &account.id == id)
                .map(|account| account.label)
        })
        .unwrap_or_else(|| provider.to_owned())
}

pub use provider_accounts::metadata::effective_agent_use as effective_use;

/// Person-started interactive use is always allowed. Agent-initiated use
/// needs the owner's `allow` (explicit, or the kind default).
pub async fn agent_initiated_allowed(
    state: &AccountsState,
    owner: &str,
    provider: &str,
    account: &ProviderAccountId,
    caller: CallerKind,
) -> Result<(), Refusal> {
    if caller == CallerKind::PersonInteractive {
        return Ok(());
    }
    if effective_use(state, owner, provider, account).await == AgentInitiatedUse::Allow {
        return Ok(());
    }
    Err(Refusal {
        code: DENIED,
        account_label: label(state, owner, provider, account).await,
    })
}

/// A child started by another session runs on its parent's Account.
pub async fn child_allowed(
    state: &AppState,
    parent: &crate::core::SessionMeta,
) -> Result<(), Refusal> {
    let owner = parent.owner_user_id.as_deref().unwrap_or("system");
    agent_initiated_allowed(
        &state.accounts,
        owner,
        &parent.provider,
        &parent.provider_account_id,
        CallerKind::AgentInitiated,
    )
    .await
}

/// Session creation: the typed HTTP refusal of a `deny` Account for a caller
/// that is not a person, before any session row or worker exists.
pub async fn creation_refusal(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    provider: &str,
    account: &ProviderAccountId,
) -> Option<Response> {
    let owner = &auth.principal.user_id;
    let caller = CallerKind::of(auth);
    let refusal = agent_initiated_allowed(&state.accounts, owner, provider, account, caller)
        .await
        .err()?;
    Some((StatusCode::FORBIDDEN, Json(refusal.body())).into_response())
}

/// A child of `parent_session_id` runs on the parent's Account.
pub async fn child_of_allowed(state: &AppState, parent_session_id: &str) -> Result<(), Refusal> {
    match state.hub.session_info(parent_session_id) {
        Some(info) => child_allowed(state, &info.meta).await,
        None => Ok(()),
    }
}

/// A new managed call on a selected Agent's owner-started-only Account: the
/// schema-1 refusal naming the safe Account label.
pub async fn selected_call_refusal(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    selected: Option<&Binding>,
) -> Option<Value> {
    let binding = selected?;
    let owner = meta.owner_user_id.as_deref()?;
    let caller = CallerKind::AgentInitiated;
    let refusal = agent_initiated_allowed(
        &state.accounts,
        owner,
        &binding.provider,
        &binding.account,
        caller,
    )
    .await
    .err()?;
    Some(json!({"schema":1,"state":"error","error":{
        "code":refusal.code,"admission":"not_submitted",
        "account":refusal.account_label,"message":refusal.message()}}))
}
