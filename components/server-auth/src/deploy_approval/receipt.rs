//! Deployment actions and approval receipts pinned to the selected Cardea suite.
use super::{DeployApprovalError as Error, DeployAuthorizationRequest, parse_digest};
use crate::oidc::cardea_v4;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use cardea_core::{
    kernel_v4::{
        audience::ReviewEnvironment,
        catalog::{Value::Text, Values},
        hybrid::{JOSE_ALG, MAX_JWS_LEN, PublicKey, SigningSet, verify_jws},
        machine,
    },
    review_v4::{
        ActionKindV2, ActionV2, FulfillmentRequest, PresentationMode, ReceiptBody, ReceiptClaims,
        VerdictV4, digest_v4,
    },
};

const MAX_RECEIPT_LIFETIME_SECS: i64 = 120;

/// Trusted receipt-only registration. The proof cannot supply a key.
pub struct ReceiptProfile {
    pub application_id: String,
    pub audience: String,
    pub subject: String,
    pub environment: ReviewEnvironment,
    pub policy_revision: String,
    pub key_generation: u64,
    pub capability_generation: u64,
    pub account_epoch: u64,
    pub kid: String,
    pub public_key: PublicKey,
}

pub struct CardeaApprovalProof {
    pub intent_id: String,
    pub request_id: String,
    pub revision: i64,
    pub receipt: String,
}

pub struct Consumption {
    pub approved_digest: String,
    pub receipt_id: String,
    pub request_id: String,
    pub intent_id: String,
    pub action_digest: String,
    pub expected_revision: i64,
    pub expires_at: i64,
}

/// Authenticated v4 consumed response and local time at durable confirmation.
pub struct ConsumptionConfirmation {
    pub approved_digest: String,
    pub receipt_jti: String,
    pub request_id: String,
    pub intent_id: String,
    pub revision: i64,
    pub consume_until: i64,
    pub confirmed_at_ms: i64,
}

impl Consumption {
    pub(super) fn check(
        &self,
        response: ConsumptionConfirmation,
        now_ms: i64,
    ) -> Result<(), Error> {
        // The v4 worker increments once on reservation and once on reconciliation.
        if response.receipt_jti != self.receipt_id
            || response.approved_digest != self.approved_digest
            || response.request_id != self.request_id
            || response.intent_id != self.intent_id
            || self.expected_revision.checked_add(2) != Some(response.revision)
            || response.consume_until != self.expires_at
            || response.confirmed_at_ms < now_ms
        {
            return Err(Error::ReceiptVerificationFailed);
        }
        if response.confirmed_at_ms / 1000 >= self.expires_at {
            return Err(Error::ReceiptExpired);
        }
        Ok(())
    }
}

pub(super) fn encoded_id(id: &str, len: usize) -> bool {
    id.len() == (len * 8).div_ceil(6) && B64.decode(id).is_ok_and(|bytes| bytes.len() == len)
}

fn invalid_request(reason: impl std::fmt::Debug) -> Error {
    tracing::debug!(?reason, "invalid deployment action");
    Error::InvalidRequest
}

// Cardea's signature and strict receipt decoders return opaque Invalid errors.
fn verification_failure(reason: impl std::fmt::Debug) -> Error {
    tracing::debug!(?reason, "invalid deployment receipt");
    Error::ReceiptVerificationFailed
}

impl ReceiptProfile {
    pub(super) fn validate(&self) -> Result<(), Error> {
        if !encoded_id(&self.application_id, 16)
            || [&self.audience, &self.subject, &self.policy_revision]
                .iter()
                .any(|s| s.trim().is_empty())
            || self.environment != ReviewEnvironment::derive(&self.audience)
            || [
                self.key_generation,
                self.capability_generation,
                self.account_epoch,
            ]
            .contains(&0)
            || (self.public_key.alg().jose() != JOSE_ALG && self.public_key.alg() != machine::SUITE)
            || self.kid != self.public_key.key_id()
        {
            return Err(Error::InvalidRequest);
        }
        Ok(())
    }

    /// Canonical bytes for submission and local recomputation.
    pub fn action(
        &self,
        request: &DeployAuthorizationRequest,
        intent_id: &str,
    ) -> Result<String, Error> {
        let (_, canonical) = self.build(request, intent_id)?;
        String::from_utf8(canonical).map_err(|error| invalid_request(error.utf8_error()))
    }

    fn build(
        &self,
        request: &DeployAuthorizationRequest,
        intent_id: &str,
    ) -> Result<(ActionV2, Vec<u8>), Error> {
        self.validate()?;
        let artifact = request.validate()?;
        let invalid = Error::InvalidRequest;
        if !encoded_id(intent_id, 16) {
            return Err(invalid);
        }
        let mut manifest = serde_json::to_value(&request.pack_manifest).map_err(invalid_request)?;
        manifest.sort_all_objects();
        let current = request
            .expected_current_digest
            .as_deref()
            .map(parse_digest)
            .transpose()?
            .map_or_else(|| "initial".into(), |d| B64.encode(d));
        let parameters = Values::from([
            (
                "target_host_id".into(),
                Text(request.target_host_id.clone()),
            ),
            ("component_id".into(), Text(request.component_id.clone())),
            ("artifact_digest".into(), Text(B64.encode(artifact))),
            ("expected_current_digest".into(), Text(current)),
            (
                "manifest_digest".into(),
                Text(digest_v4(manifest.to_string().as_bytes())),
            ),
            ("policy_revision".into(), Text(self.policy_revision.clone())),
            ("release_id".into(), Text(request.release_id.clone())),
        ]);
        let action = ActionV2 {
            version: 2,
            kind: ActionKindV2::Authorize,
            principal_id: self.application_id.clone(),
            audience: self.audience.clone(),
            operation: "deploy.activate".into(),
            resource: None,
            summary: None,
            parameters,
            fulfillment: FulfillmentRequest::Once,
            pending_secs: None,
            idempotency_id: intent_id.into(),
        };
        ActionV2::parse(&serde_json::to_vec(&action).map_err(invalid_request)?)
            .map_err(invalid_request)
    }

    pub(super) fn verify(
        &self,
        request: &DeployAuthorizationRequest,
        proof: &CardeaApprovalProof,
        now_ms: i64,
    ) -> Result<Consumption, Error> {
        let invalid = Error::ReceiptVerificationFailed;
        if proof.receipt.len() > MAX_JWS_LEN
            || proof.revision < 0
            || proof.revision.checked_add(2).is_none()
        {
            return Err(invalid);
        }
        let keys = std::slice::from_ref(&self.public_key);
        let typ = SigningSet::Receipt.typ();
        // The configured public key selects the decoder before reading the JWS.
        if self.public_key.alg() == machine::SUITE {
            let payload =
                machine::verify_jws(&proof.receipt, typ, keys).map_err(verification_failure)?;
            self.verify_claims::<true>(request, proof, now_ms, &payload)
        } else {
            let payload = verify_jws(&proof.receipt, typ, keys).map_err(verification_failure)?;
            self.verify_claims::<false>(request, proof, now_ms, &payload)
        }
    }

    fn verify_claims<const V1: bool>(
        &self,
        request: &DeployAuthorizationRequest,
        proof: &CardeaApprovalProof,
        now_ms: i64,
        payload: &[u8],
    ) -> Result<Consumption, Error> {
        let invalid = Error::ReceiptVerificationFailed;
        let issuer = if V1 {
            machine::ISSUER
        } else {
            cardea_v4::ISSUER
        };
        let r = ReceiptClaims::<V1>::parse(payload).map_err(verification_failure)?;
        let ReceiptBody::ActionAuthorize {
            consumer,
            operation,
            resource,
            approved,
        } = r.body
        else {
            return Err(invalid);
        };
        if r.iss != issuer
            || r.sub != self.subject
            || r.aud != self.audience
            || r.requester.id != self.application_id
            || r.requester.key_generation != self.key_generation
            || r.requester.capability_generation != self.capability_generation
            || consumer.id != self.application_id
            || consumer.key_generation != self.key_generation
            || consumer.capability_generation != self.capability_generation
            || r.account_epoch != self.account_epoch
            || r.environment != self.environment
            || r.request_id != proof.request_id
            || operation != "deploy.activate"
            || resource.is_some()
            || r.presentation_mode != PresentationMode::None
            || r.decision != VerdictV4::Approve
            || r.ui_digest != digest_v4(b"null")
            || r.uv_at <= 0
            || r.uv_at > r.iat
            || r.iat - r.uv_at > 60
            || r.exp <= r.iat
            || r.exp - r.iat > MAX_RECEIPT_LIFETIME_SECS
        {
            return Err(invalid);
        }
        let now = now_ms / 1000;
        if r.iat > now + cardea_v4::RECEIPT_CLOCK_SKEW_SECS {
            return Err(Error::ReceiptNotYetValid);
        }
        if now >= r.exp {
            return Err(Error::ReceiptExpired);
        }
        let (action, canonical) = self.build(request, &proof.intent_id)?;
        let expected = action.as_approved();
        if r.action_digest != digest_v4(&canonical)
            || r.approved_digest != B64.encode(expected.digest().map_err(verification_failure)?)
            || approved != expected
        {
            return Err(Error::TargetMismatch);
        }
        Ok(Consumption {
            receipt_id: r.jti,
            approved_digest: r.approved_digest,
            request_id: r.request_id,
            intent_id: proof.intent_id.clone(),
            action_digest: r.action_digest,
            expected_revision: proof.revision,
            expires_at: r.exp,
        })
    }
}
