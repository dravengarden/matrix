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
    Confirm {
        challenge: String,
        assertion: Value,
    },
    V4Begin {
        intent_id: String,
    },
    V4Confirm {
        intent_id: String,
        approval: crate::oidc::cardea_v4::Approval,
    },
}

#[derive(Clone, Copy)]
pub(in crate::server) enum V4Operation<'a> {
    PreferenceUpdate { scope: &'a str },
    BlueprintCommit,
    AgentReplace { agent: &'a str },
    AgentPatch { agent: &'a str },
}
struct Pending {
    digest: String,
    cookie: String,
    permissions: crate::core::ProductPermissionObservation,
    expires: Instant,
}
/// The permission the owner held when they asked for a Cardea v4 review. The
/// approval is only good for that same, uninterrupted permission.
struct Review {
    digest: String,
    permissions: crate::core::ProductPermissionObservation,
    expires: Instant,
}
/// Longer than a review stays open plus the life of its receipt.
const REVIEW_TTL: Duration = Duration::from_secs(600);
#[derive(Default)]
pub struct Challenges {
    passkeys: parking_lot::Mutex<BTreeMap<String, Pending>>,
    reviews: parking_lot::Mutex<BTreeMap<String, Review>>,
}
impl Challenges {
    /// Record who asks, once per intent. A repeated begin keeps the first
    /// observation, and one whose observation is lost (a restart) must start
    /// over with a new intent: nothing vouches for the time in between.
    fn open_review(
        &self,
        intent: &str,
        digest: &str,
        permissions: &crate::core::ProductPermissionObservation,
        submitted_before: bool,
    ) -> Result<(), &'static str> {
        let mut reviews = self.reviews.lock();
        let now = Instant::now();
        reviews.retain(|_, r| r.expires > now);
        if let Some(review) = reviews.get(intent) {
            return if review.digest == digest {
                Ok(())
            } else {
                Err(denied("review"))
            };
        }
        if submitted_before {
            return Err(denied("review"));
        }
        if reviews.len() >= 256 {
            return Err("unavailable");
        }
        reviews.insert(
            intent.to_owned(),
            Review {
                digest: digest.to_owned(),
                permissions: permissions.clone(),
                expires: now + REVIEW_TTL,
            },
        );
        Ok(())
    }

    fn review_permissions(
        &self,
        intent: &str,
        digest: &str,
    ) -> Option<crate::core::ProductPermissionObservation> {
        self.reviews
            .lock()
            .get(intent)
            .filter(|r| r.digest == digest && r.expires > Instant::now())
            .map(|r| r.permissions.clone())
    }
}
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
    if matches!(step, StepUp::Begin | StepUp::V4Begin { .. }) {
        validate_begin(state, owner, input).await?;
    }
    let request = match authorize_for(
        state,
        auth,
        challenges,
        peer,
        digest.clone(),
        step,
        crate::store::portolan::authorization::Purpose::Preference,
        Some(V4Operation::PreferenceUpdate {
            scope: &input.change.scope,
        }),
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
    let op = matches!(
        purpose,
        crate::store::portolan::authorization::Purpose::Blueprint
    )
    .then_some(V4Operation::BlueprintCommit);
    authorize_for(state, auth, challenges, peer, digest, step, purpose, op).await
}

#[allow(clippy::too_many_arguments)]
async fn authorize_v4(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    challenges: &Challenges,
    provider: &crate::oidc::OidcProvider,
    profile: &crate::oidc::cardea_v4::Profile,
    session: &crate::store::ProductUserSession,
    observed: &crate::core::ProductPermissionObservation,
    digest: String,
    step: &StepUp,
    purpose: crate::store::portolan::authorization::Purpose,
    v4_operation: Option<V4Operation<'_>>,
) -> Result<Proof, &'static str> {
    let owner = &auth.principal.user_id;
    let Some(operation) = v4_operation else {
        return Err(denied("operation"));
    };
    let Some(store) = state.store.as_ref() else {
        return Err("unavailable");
    };
    if session.user_id != *owner
        || session.auth_provider_id.as_deref() != Some("cardea")
        || session.auth_issuer.as_deref() != Some(provider.issuer())
        || session.auth_subject.as_deref() != Some(profile.subject())
        || provider.account() != auth.principal.username
        || !observed.current(&state.hub, &auth.principal.username)
        || observed.role() != auth.principal.role
    {
        return Err(denied("identity"));
    }
    let digest_b64 =
        crate::oidc::cardea_v4::sha256_digest_b64url(&digest).map_err(challenge_error)?;
    let build = |intent_id: &str| match operation {
        V4Operation::PreferenceUpdate { scope } => {
            profile.preference_update_action(intent_id, scope, &digest_b64)
        }
        V4Operation::BlueprintCommit => profile.blueprint_commit_action(intent_id, &digest_b64),
        V4Operation::AgentReplace { agent } => {
            profile.agent_replace_action(intent_id, agent, &digest_b64)
        }
        V4Operation::AgentPatch { agent } => {
            profile.agent_patch_action(intent_id, agent, &digest_b64)
        }
    };
    match step {
        // A browser that does not know the protocol yet learns it here and
        // asks again with its own intent.
        StepUp::Begin => Ok(Proof::Challenge(json!({
            "status": "step_up_required",
            "protocol": "v4",
            "digest": digest,
        }))),
        StepUp::Confirm { .. } => Err(denied("protocol")),
        StepUp::V4Begin { intent_id } => {
            let action = build(intent_id).map_err(challenge_error)?;
            let submitted = store
                .find_v4_intent(intent_id)
                .await
                .map_err(challenge_error)?
                .is_some();
            challenges.open_review(intent_id, &digest, observed, submitted)?;
            let request_id = profile
                .submit(store, intent_id, &action)
                .await
                .map_err(challenge_error)?;
            Ok(Proof::Challenge(json!({
                "status": "step_up_required",
                "protocol": "v4",
                "operation": action.operation(),
                "digest": digest,
                "intent_id": intent_id,
                "request_id": request_id,
                "review_url": crate::oidc::cardea_v4::Profile::review_url(&request_id),
            })))
        }
        StepUp::V4Confirm {
            intent_id,
            approval,
        } => {
            let action = build(intent_id).map_err(challenge_error)?;
            let requested = challenges
                .review_permissions(intent_id, &digest)
                .filter(|p| p.current(&state.hub, &auth.principal.username))
                .ok_or_else(|| denied("permissions"))?;
            if profile
                .awaiting_decision(store, intent_id, &action, approval)
                .await
                .map_err(challenge_error)?
            {
                return Ok(Proof::Challenge(json!({
                    "status": "step_up_required",
                    "protocol": "v4",
                    "phase": "pending",
                    "digest": digest,
                    "intent_id": intent_id,
                    "request_id": approval.request_id,
                })));
            }
            let admission = profile
                .consume(store, intent_id, &action, approval)
                .await
                .map_err(challenge_error)?;
            let now_secs = chrono::Utc::now().timestamp();
            let started = store
                .start_v4_install(intent_id, action.binding(), now_secs)
                .await
                .map_err(challenge_error)?;
            if !started {
                return Err(denied("replay"));
            }
            let expires_ms = admission
                .deadline
                .checked_mul(1000)
                .ok_or_else(|| denied("deadline"))?;
            let hub = state.hub.clone();
            let account = auth.principal.username.clone();
            let applying = observed.clone();
            Ok(Proof::Verified(Box::new(Request {
                purpose,
                session: session.clone(),
                digest,
                proof: Some(intent_id.clone()),
                proof_expires_ms: Some(expires_ms),
                current: Box::new(move || {
                    requested.current(&hub, &account) && applying.current(&hub, &account)
                }),
                registry_revision: None,
            })))
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(in crate::server) async fn authorize_for(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    challenges: &Challenges,
    peer: Option<SocketAddr>,
    digest: String,
    step: &StepUp,
    purpose: crate::store::portolan::authorization::Purpose,
    v4_operation: Option<V4Operation<'_>>,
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
    if let Some(profile) = provider.v4() {
        return authorize_v4(
            state,
            auth,
            challenges,
            provider,
            profile,
            session,
            observed,
            digest,
            step,
            purpose,
            v4_operation,
        )
        .await;
    }
    if matches!(step, StepUp::V4Begin { .. } | StepUp::V4Confirm { .. }) {
        return Err(denied("protocol"));
    }
    if session.user_id != *owner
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
        let mut pending = challenges.passkeys.lock();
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
        let mut entries = challenges.passkeys.lock();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_review_is_bound_to_the_permission_that_asked_for_it() {
        let fixture = peer_notices::tests::fixture().await;
        let hub = &fixture.state.hub;
        let role = |role: &str| {
            hub.set_setting(
                crate::admin::PERMISSIONS_SETTING.into(),
                json!({"default_role": "operator", "grants": [{"account": "draven", "role": role}]}),
            );
        };
        role("owner");
        let challenges = Challenges::default();
        let first = hub.observe_product_permissions("draven").unwrap();
        challenges
            .open_review("intent", "digest", &first, false)
            .unwrap();
        let current = || {
            challenges
                .review_permissions("intent", "digest")
                .is_some_and(|p| p.current(hub, "draven"))
        };
        assert!(current());
        assert!(challenges.review_permissions("intent", "other").is_none());

        // Losing the role and getting it back does not revive the approval,
        // and beginning again with the same intent does not either.
        role("operator");
        role("owner");
        assert!(!current());
        let restored = hub.observe_product_permissions("draven").unwrap();
        assert!(restored.current(hub, "draven"));
        challenges
            .open_review("intent", "digest", &restored, true)
            .unwrap();
        assert!(!current());
        assert!(
            challenges
                .open_review("intent", "other", &restored, true)
                .is_err()
        );
        // After a restart nothing vouches for an intent that was submitted.
        assert!(
            Challenges::default()
                .open_review("intent", "digest", &restored, true)
                .is_err()
        );
    }
}
