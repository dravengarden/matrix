//! HomeAdmission v1 on the runtime's already-open writer. Keep the wire
//! bytes identical to HomeAdmissionService, including on cross-API retries.
use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{ActorRuntimeHost, now_ms};
use crate::actor_ledger::{EffectClass, EffectIntent, Transition, TransitionPriority};
use crate::home_admission::{
    AdmissionError, AdmissionOrigin, SessionAdmissionReceipt, SessionCreateRequest,
};

fn canonical(home_id: &str, request: &SessionCreateRequest<'_>) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec(&(
        "matrix.session-create.v1",
        home_id,
        request,
    ))?)
}

impl<B, E> ActorRuntimeHost<B, E> {
    /// Trusted SessionHome ingress supplies the configured Home ID, never
    /// a peer-selected scope. Use the receipt's home_id as the turn scope.
    pub fn admit_session(
        &self,
        home_id: &str,
        request: &SessionCreateRequest<'_>,
        origin: AdmissionOrigin<'_>,
    ) -> Result<SessionAdmissionReceipt> {
        let mut home = self.home.lock();
        ensure!(!home.resources_fenced, "reopen Home after K3 failure");
        let now = now_ms();
        let authority = home.admission.authorize(home_id, &origin, now)?;
        ensure!(
            [
                request.create_request_id,
                request.actor_id,
                request.workspace,
                request.day_key
            ]
            .iter()
            .all(|s| !s.trim().is_empty())
                && request.budget_minor >= 0,
            AdmissionError::InvalidRequest
        );
        ensure!(
            request.created_at_ms <= now.saturating_add(5 * 60 * 1000),
            AdmissionError::ClockSkewExceeded
        );

        let payload = canonical(home_id, request)?;
        let request_digest: [u8; 32] = Sha256::digest(&payload).into();
        let op_id = format!("session-create:{}", request.create_request_id);
        let epoch = home.writer.epoch()?;
        let receipt = home.writer.commit(&Transition {
            priority: TransitionPriority::Foreground,
            authority,
            actor: request.actor_id,
            home_epoch: epoch,
            expected_revision: 0,
            op_id: &op_id,
            request_digest,
            created_at_ms: request.created_at_ms.min(now),
            state: &serde_json::to_vec(&(request_digest, request))?,
            messages: &[],
            wakes: &[],
            objects: &[],
            effects: &[EffectIntent {
                effect_id: &op_id,
                class: EffectClass::Unverifiable,
                payload: &payload,
                reservation: request.budget_minor,
            }],
        })?;
        Ok(SessionAdmissionReceipt {
            home_id: home_id.into(),
            actor_id: request.actor_id.into(),
            op_id,
            receipt_id: receipt.id,
            revision: receipt.revision,
            replayed: receipt.replay,
        })
    }
}

// SessionCreateRequest borrows its strings and implements Serialize only.
// Decode the stored tuple, then verify it against the canonical creation
// request before exposing the initial context as the Pack's state.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InitialSession {
    create_request_id: String,
    actor_id: String,
    workspace: String,
    day_key: String,
    budget_minor: i64,
    created_at_ms: i64,
}

pub(super) fn initial_state(bytes: &[u8], home_id: &str, actor: &str) -> Result<Value> {
    let (digest, initial): ([u8; 32], InitialSession) = serde_json::from_slice(bytes)?;
    let request = SessionCreateRequest {
        create_request_id: &initial.create_request_id,
        actor_id: &initial.actor_id,
        workspace: &initial.workspace,
        day_key: &initial.day_key,
        budget_minor: initial.budget_minor,
        created_at_ms: initial.created_at_ms,
    };
    let expected: [u8; 32] = Sha256::digest(canonical(home_id, &request)?).into();
    ensure!(
        request.actor_id == actor && expected == digest,
        "invalid initial session state"
    );
    Ok(serde_json::to_value(request)?)
}
