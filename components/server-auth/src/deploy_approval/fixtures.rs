//! Deterministic Cardea issuer for gate and activator tests.
use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use cardea_core::{
    kernel_v4::{
        audience::ReviewEnvironment,
        hybrid::{
            Context, JOSE_ALG, PublicKey, SEED_LEN, SigningKey as HybridSigningKey, SigningSet,
        },
    },
    review_v4::{
        ActionV2, ConsumerClaims, ConsumerV2, DecisionV2, PresentationMode, PurposeV2, ReceiptBody,
        ReceiptGrant, ReceiptV5, VerdictV4,
    },
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub const NOW: i64 = 1_800_000_000_000;
fn key() -> HybridSigningKey {
    HybridSigningKey::from_seed(&[7; SEED_LEN])
}
pub fn profile() -> ReceiptProfile {
    let sk = key();
    ReceiptProfile {
        application_id: B64.encode([1; 16]),
        audience: "https://matrix.stormbird.xyz".into(),
        subject: "operator".into(),
        environment: ReviewEnvironment::Production,
        policy_revision: "policy-1".into(),
        key_generation: 1,
        capability_generation: 2,
        account_epoch: 3,
        kid: sk.key_id(),
        public_key: PublicKey::from_bytes(sk.alg(), sk.public_key()).unwrap(),
    }
}

pub fn sign(
    request: &mut DeployAuthorizationRequest,
    id: u8,
    change: impl FnOnce(&mut Value, &mut Value),
) {
    let profile = profile();
    let intent_id = B64.encode([id; 16]);
    let bytes = profile.action(request, &intent_id).unwrap();
    let (action, canonical) = ActionV2::parse(bytes.as_bytes()).unwrap();
    let approved = action.as_approved();
    let decision = DecisionV2 {
        purpose: PurposeV2::ActionAuthorize,
        account_epoch: 3,
        request_id: [id; 32],
        requester_id: [1; 16],
        requester_key_generation: 1,
        requester_capability_generation: 2,
        consumer: Some(ConsumerV2 {
            id: [1; 16],
            key_generation: 1,
            capability_generation: 2,
            catalog_digest: [11; 32],
            operation_digest: [22; 32],
        }),
        environment: profile.environment,
        pending_deadline: NOW as u64 / 1000 + 300,
        action_digest: Sha256::digest(canonical).into(),
        ui_digest: Sha256::digest(b"null").into(),
        approved_digest: approved.digest().unwrap(),
        presentation_mode: PresentationMode::None,
        decision: VerdictV4::Approve,
    };
    let grant = ReceiptGrant {
        subject: &profile.subject,
        audience: &profile.audience,
        uv_at: NOW / 1000 - 1,
        approval_time: NOW / 1000,
        lifetime_secs: 120,
        jti: [id + 1; 16],
    };
    let body = ReceiptBody::ActionAuthorize {
        consumer: ConsumerClaims {
            id: profile.application_id,
            key_generation: 1,
            capability_generation: 2,
            catalog_digest: B64.encode([11; 32]),
            operation_digest: B64.encode([22; 32]),
        },
        operation: action.operation,
        resource: None,
        approved,
    };
    let receipt = ReceiptV5::issue(&decision, &grant, body).unwrap();
    let mut claims = json!(receipt);
    let mut header = json!({"typ":SigningSet::Receipt.typ(),"alg":JOSE_ALG,"kid":profile.kid});
    change(&mut header, &mut claims);
    claims.sort_all_objects();
    let input = format!(
        "{}.{}",
        B64.encode(header.to_string()),
        B64.encode(claims.to_string())
    );
    let sig = key().sign(Context::Jws, input.as_bytes(), &[id; 32]);
    request.approval_proof = Some(CardeaApprovalProof {
        intent_id,
        request_id: receipt.request_id,
        revision: 5,
        receipt: format!("{input}.{}", B64.encode(sig)),
    });
}
