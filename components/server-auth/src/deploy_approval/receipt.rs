//! Closed EdDSA Receipt v4 profile, following oidc::cardea_v4::review.
//! The pinned SDK's authorization::Receipt is an execution result, not
//! signed approval evidence. Use its strict wire decoder and Matrix's
//! Ed25519 verifier on the original compact JWS signing input.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use cardea_core::authorization as wire;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;
use sha2::{Digest, Sha256};

use super::{DeployApprovalError as Error, DeployAuthorizationRequest, PackManifest};
use crate::netmap::{PackKind, PackOrigin};
use crate::oidc::cardea_v4;

/// Trusted local registration. Supply only a validated, unique, receipt-only
/// Ed25519 pin from the issuer's active key set, never a key from the proof.
pub struct ReceiptProfile {
    pub application_id: String,
    pub audience: String,
    pub subject: String,
    pub environment: String,
    pub policy_revision: String,
    pub principal_generation: u64,
    pub capability_generation: u64,
    pub account_epoch: u64,
    pub kid: String,
    pub public_key: [u8; 32],
}

pub struct CardeaApprovalProof {
    pub intent_id: String,
    pub request_id: String,
    pub revision: i64,
    pub receipt: String,
}

pub struct Consumption {
    pub receipt_id: String,
    pub request_id: String,
    pub intent_id: String,
    pub action_digest: String,
    pub expected_revision: i64,
    pub expires_at: i64,
}

/// Authenticated v4 consumed response and local time at durable confirmation.
pub struct ConsumptionConfirmation {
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
        if response.intent_id != self.intent_id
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    typ: String,
    alg: String,
    kid: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: u8,
    iss: String,
    sub: String,
    aud: String,
    principal_id: String,
    principal_generation: u64,
    capability_generation: u64,
    account_epoch: u64,
    request_id: String,
    kind: String,
    action_digest: String,
    ui_digest: String,
    presentation_mode: String,
    decision: String,
    uv_at: i64,
    jti: String,
    iat: i64,
    exp: i64,
}

// These decoders return fixed reason codes or encoding errors. Never log
// the token, decoded claims or signing input.
fn verification_failure(reason: impl std::fmt::Display) -> Error {
    tracing::debug!(%reason, "Cardea deploy receipt rejected");
    Error::ReceiptVerificationFailed
}

fn decode<T: DeserializeOwned>(segment: &str) -> Result<T, Error> {
    let bytes = B64.decode(segment).map_err(verification_failure)?;
    wire::decode(&bytes).map_err(verification_failure)
}

fn id16(id: &str) -> bool {
    id.len() == 22 && B64.decode(id).is_ok_and(|bytes| bytes.len() == 16)
}

fn digest(bytes: &[u8]) -> String {
    B64.encode(Sha256::digest(bytes))
}

impl ReceiptProfile {
    pub(super) fn validate(&self) -> Result<(), Error> {
        if !id16(&self.application_id)
            || [
                &self.audience,
                &self.subject,
                &self.policy_revision,
                &self.kid,
            ]
            .iter()
            .any(|s| s.trim().is_empty())
            || !matches!(
                self.environment.as_str(),
                "production" | "staging" | "development" | "test"
            )
            || [
                self.principal_generation,
                self.capability_generation,
                self.account_epoch,
            ]
            .contains(&0)
            || cardea_v4::validate_ed25519_public_key(&self.public_key).is_err()
        {
            return Err(Error::InvalidRequest);
        }
        Ok(())
    }

    /// Canonical action for review submission and local recomputation. The
    /// closed JCS subset uses ASCII field names, strings, booleans and small
    /// integers. Capabilities are sorted and unique by construction.
    pub fn action(
        &self,
        request: &DeployAuthorizationRequest,
        intent_id: &str,
    ) -> Result<String, Error> {
        self.validate()?;
        request.validate()?;
        if !id16(intent_id) {
            return Err(Error::InvalidRequest);
        }
        let manifest = match &request.pack_manifest {
            PackManifest::CoreBinary => json!({"kind":"core_binary"}),
            PackManifest::HostConfig => json!({"kind":"host_config"}),
            PackManifest::Pack {
                origin,
                kind,
                capabilities,
            } => {
                let origin = match origin {
                    PackOrigin::FirstParty => "first_party",
                    PackOrigin::ThirdParty => "third_party",
                };
                let kind = match kind {
                    PackKind::TypeScriptActor => "actor_pack",
                    PackKind::Other => "other",
                };
                json!({"origin":origin,"kind":kind,"capabilities":capabilities})
            }
        };
        let mut scope = json!({
            "artifact_digest": request.artifact_digest,
            "expected_current_digest": request.expected_current_digest,
            "manifest": manifest,
            "policy_revision": self.policy_revision,
            "release_id": request.release_id,
        });
        scope.sort_all_objects();
        let mut action = json!({
            "audience":self.audience, "environment":self.environment,
            "idempotency_id":intent_id, "kind":"action.execute",
            "parameters":{
                "amount":1, "destructive":true, "recipient":request.target_host_id,
                "scope":scope.to_string(), "target":request.component_id, "unit":"deployment"
            },
            "principal_id":self.application_id, "resource":"matrix.deploy.v1", "version":4
        });
        action.sort_all_objects();
        let action = action.to_string();
        if action.len() > 16384 {
            return Err(Error::InvalidRequest);
        }
        Ok(action)
    }

    fn signed_receipt(&self, token: &str) -> Result<Receipt, Error> {
        let invalid = Error::ReceiptVerificationFailed;
        if token.len() > 8192 {
            return Err(invalid);
        }
        let (input, signature) = token.rsplit_once('.').ok_or(invalid)?;
        let (header, payload) = input.split_once('.').ok_or(invalid)?;
        let header: Header = decode(header)?;
        if header.typ != "cardea-receipt+jwt" || header.alg != "EdDSA" || header.kid != self.kid {
            return Err(invalid);
        }
        cardea_v4::verify_strict_ed25519_jws(&self.public_key, input.as_bytes(), signature)
            .map_err(verification_failure)?;
        decode(payload)
    }

    pub(super) fn verify(
        &self,
        request: &DeployAuthorizationRequest,
        proof: &CardeaApprovalProof,
        now_ms: i64,
    ) -> Result<Consumption, Error> {
        let r = self.signed_receipt(&proof.receipt)?;
        if r.version != 4
            || r.iss != cardea_v4::ISSUER
            || r.sub != self.subject
            || r.aud != self.audience
            || r.principal_id != self.application_id
            || r.principal_generation != self.principal_generation
            || r.capability_generation != self.capability_generation
            || r.account_epoch != self.account_epoch
            || !wire::opaque_id(&r.request_id)
            || r.request_id != proof.request_id
            || proof.revision < 0
            || !id16(&r.jti)
            || r.kind != "action.execute"
            || r.presentation_mode != "none"
            || r.decision != "approve"
            || r.ui_digest != digest(b"null")
            || r.uv_at <= 0
            || r.uv_at > r.iat
            || r.iat - r.uv_at > 60
            || r.iat.checked_add(60) != Some(r.exp)
        {
            return Err(Error::ReceiptVerificationFailed);
        }
        let now_secs = now_ms / 1000;
        if r.iat > now_secs + cardea_v4::RECEIPT_CLOCK_SKEW_SECS {
            return Err(Error::ReceiptNotYetValid);
        }
        if now_secs >= r.exp {
            return Err(Error::ReceiptExpired);
        }
        if r.action_digest != digest(self.action(request, &proof.intent_id)?.as_bytes()) {
            return Err(Error::TargetMismatch);
        }
        Ok(Consumption {
            receipt_id: r.jti,
            request_id: r.request_id,
            intent_id: proof.intent_id.clone(),
            action_digest: r.action_digest,
            expected_revision: proof.revision,
            expires_at: r.exp,
        })
    }
}
