//! Pending browser challenges never leave this router. Only the opaque handle
//! and WebAuthn options are returned. Verification consumes the challenge
//! before awaiting Cardea, and the writer consumes the proof with the change.
use super::*;
use crate::store::portolan::{
    BlueprintCommit, Confirmation,
    authorization::{Request, authorized},
};
use std::time::{Duration, Instant};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(in crate::server) enum StepUp {
    Begin,
    Confirm { challenge: String, assertion: Value },
}
struct Pending {
    digest: String,
    cookie: String,
    permissions: crate::core::ProductPermissionObservation,
    expires: Instant,
}
#[derive(Default)]
pub struct Challenges(parking_lot::Mutex<BTreeMap<String, Pending>>);
const DENIED: &str = "step_up_required";
/// The owner is fine but Cardea holds no app passkey to ask for.
pub(in crate::server) const NO_PASSKEY: &str = "passkey_not_registered";

/// Every refusal names its check in the log; the caller only learns the code.
fn denied(check: &'static str) -> &'static str {
    tracing::warn!(check, "Cardea step-up refused");
    DENIED
}

/// What the owner should do about a refusal.
pub(in crate::server) fn advice(code: &str) -> &'static str {
    if code == NO_PASSKEY {
        "Cardea has no app passkey for you. In Cardea, open Account, choose Add app passkey, then approve again."
    } else {
        "Cardea did not confirm this approval. Try again, or sign in to Matrix again."
    }
}

pub(super) async fn execute(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    challenges: &Challenges,
    peer: Option<SocketAddr>,
    input: &Update,
    step: &StepUp,
) -> Result<Value, &'static str> {
    let owner = &auth.principal.user_id;
    let browser = automations::auth::require_interactive_browser(auth).map_err(|(_, code)| code)?;
    let digest =
        crate::store::preferences::approval_digest(owner, browser, &input.operation, &input.change)
            .map_err(|cause| {
                tracing::warn!(%cause,"preference approval digest unavailable");
                "invalid_preferences"
            })?;
    if matches!(step, StepUp::Begin) {
        validate_begin(state, owner, input).await?;
    }
    let request = match authorize(
        state,
        auth,
        challenges,
        peer,
        digest.clone(),
        step,
        crate::store::portolan::authorization::Purpose::Preference,
    )
    .await?
    {
        Proof::Challenge(value) => return Ok(value),
        Proof::Verified(request) => *request,
    };
    let expires_ms = request.proof_expires_ms.ok_or(DENIED)?;
    let session = auth.cookie_session.as_ref().ok_or(DENIED)?;
    let confirmation = Confirmation {
        owner,
        digest: &digest,
        session,
        expires_ms,
    };
    let commit = BlueprintCommit {
        base: 0,
        digest: &digest,
        confirmation: Some(confirmation),
    };
    authorized(
        request,
        commit_value(
            state,
            owner,
            &input.operation,
            &input.change,
            None,
            Some(commit),
        ),
    )
    .await
}

async fn validate_begin(state: &AppState, owner: &str, input: &Update) -> Result<(), &'static str> {
    use crate::store::preferences::{DOC_TRANSLATION_SCOPE, portable, valid};
    let change = &input.change;
    if !matches!(
        change.scope.as_str(),
        "trash" | "context_rollover" | SKILLS_SCOPE | DOC_TRANSLATION_SCOPE
    ) || !valid(change)
        || !crate::managed_calls::valid_id(&input.operation)
    {
        return Err("invalid_preferences");
    }
    let current = state
        .store
        .as_ref()
        .ok_or("unavailable")?
        .preferences(owner, &change.scope)
        .await
        .map_err(|cause| {
            tracing::warn!(%cause,"approval preference read unavailable");
            "unavailable"
        })?
        .ok_or("unknown_scope")?;
    if change.expected_revision != current.revision {
        return Err("revision_conflict");
    }
    if portable::narrowing(&current, &change.changes) {
        return Err("step_up_not_applicable");
    }
    if change.scope == DOC_TRANSLATION_SCOPE {
        validate_doc_translation(state, owner, &input.operation, &change.changes).await?;
    }
    Ok(())
}

fn challenge_error(cause: anyhow::Error) -> &'static str {
    // Retain the failure class without logging a URL, assertion, or token.
    tracing::warn!(
        transport = cause.downcast_ref::<reqwest::Error>().is_some(),
        "Cardea preference challenge refused"
    );
    DENIED
}

pub(in crate::server) enum Proof {
    Challenge(Value),
    Verified(Box<Request>),
}
pub(in crate::server) async fn authorize(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    challenges: &Challenges,
    peer: Option<SocketAddr>,
    digest: String,
    step: &StepUp,
    purpose: crate::store::portolan::authorization::Purpose,
) -> Result<Proof, &'static str> {
    let owner = &auth.principal.user_id;
    automations::auth::require_interactive_browser(auth).map_err(|(_, code)| code)?;
    let session = auth
        .cookie_session
        .as_ref()
        .ok_or_else(|| denied("session"))?;
    let observed = auth
        .permissions
        .as_ref()
        .ok_or_else(|| denied("permissions"))?;
    let provider = state
        .product_authentication
        .provider("cardea")
        .ok_or_else(|| denied("provider"))?;
    if provider.v4().is_some()
        || session.user_id != *owner
        || session.auth_provider_id.as_deref() != Some("cardea")
        || session.auth_issuer.as_deref() != Some(provider.issuer())
        || provider.account() != auth.principal.username
        || !observed.current(&state.hub, &auth.principal.username)
        || observed.role() != auth.principal.role
    {
        return Err(denied("identity"));
    }
    let StepUp::Confirm {
        challenge,
        assertion,
    } = step
    else {
        let crate::oidc::CardeaPasskeyOptionsOutcome::Ready {
            public_key,
            cookie_token,
            expires_in,
        } = state
            .oidc_transactions
            .begin_cardea_passkey(provider, peer.ok_or_else(|| denied("peer"))?.ip())
            .await
            .map_err(challenge_error)?
        else {
            tracing::warn!("Cardea has no app passkey for this owner");
            return Err(NO_PASSKEY);
        };
        let challenge = crate::admin::hex_sha256(cookie_token.as_bytes());
        let mut pending = challenges.0.lock();
        let now = Instant::now();
        pending.retain(|_, p| p.expires > now);
        if pending.len() >= 256 {
            return Err("unavailable");
        }
        pending.insert(
            challenge.clone(),
            Pending {
                digest: digest.clone(),
                cookie: cookie_token,
                permissions: observed.clone(),
                expires: now + Duration::from_secs(expires_in),
            },
        );
        return Ok(Proof::Challenge(
            json!({"status":"step_up_required","digest":digest,"challenge":challenge,"publicKey":public_key,"expires_in":expires_in}),
        ));
    };
    let pending = {
        let mut entries = challenges.0.lock();
        if !entries
            .get(challenge)
            .is_some_and(|p| p.digest == digest && p.expires > Instant::now())
        {
            return Err(denied("challenge"));
        }
        entries.remove(challenge).ok_or(DENIED)?
    };
    let identity = state
        .oidc_transactions
        .complete_cardea_passkey(provider, &pending.cookie, assertion)
        .await
        .map_err(challenge_error)?;
    if session.auth_subject.as_ref() != Some(&identity.subject)
        || session.auth_issuer.as_ref() != Some(&identity.issuer)
    {
        return Err(denied("subject"));
    }
    let expires_ms = chrono::Utc::now().timestamp_millis() + 30_000;
    let hub = state.hub.clone();
    let account = auth.principal.username.clone();
    let applying = observed.clone();
    let request = Request {
        purpose,
        session: session.clone(),
        digest: digest.clone(),
        proof: Some(challenge.clone()),
        proof_expires_ms: Some(expires_ms),
        current: Box::new(move || {
            pending.permissions.current(&hub, &account) && applying.current(&hub, &account)
        }),
        registry_revision: None,
    };
    Ok(Proof::Verified(Box::new(request)))
}
