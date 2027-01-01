//! Shared Operation Catalog and approval journal for both Cardea interfaces.
use super::*;
use cardea_core::{
    kernel_v4::catalog::{Value as CatalogValue, Values as CatalogValues},
    review_v4::{
        ActionKindV2, ActionV2, FulfillmentRequest, PresentationMode, VerdictV4, digest_v4,
    },
};
use cardea_oidc_client::actions::{
    ActionConsumeRequest, ActionConsumeResponse, ActionOutcome, ActionPhase,
    ActionReconcileRequest, ActionReconcileResponse, ActionStatusResponse, Decision,
    VerifiedActionReceipt, build_action_create_body, verify_action_status_receipt,
};

pub(super) type PollSlot = std::sync::Arc<tokio::sync::Mutex<tokio::time::Instant>>;

// Keep the lock through proof journaling, signing and the entire HTTP call.
// Even an error or cancellation starts a fresh cooldown before unlocking.
struct PollGuard(tokio::sync::OwnedMutexGuard<tokio::time::Instant>);
impl Drop for PollGuard {
    fn drop(&mut self) {
        *self.0 = tokio::time::Instant::now() + Duration::from_secs(3);
    }
}

pub const OP_DEPLOY_ACTIVATE: &str = "deploy.activate";
pub const OP_PLUGIN_INSTALL: &str = "plugin.install";
pub const OP_PREFERENCE_UPDATE: &str = "preference.update";
pub const OP_BLUEPRINT_COMMIT: &str = "blueprint.commit";
pub const OP_AGENT_REPLACE: &str = "agent.replace";
pub const OP_AGENT_PATCH: &str = "agent.patch";

/// Active registration only. A retiring key cannot authorize new deployments.
pub struct ReceiptPins<'a> {
    pub application_id: &'a str,
    pub audience: &'a str,
    pub subject: &'a str,
    pub environment: ReviewEnvironment,
    pub key_generation: u64,
    pub capability_generation: u64,
    pub account_epoch: u64,
    pub public_key: &'a cardea_core::kernel_v4::hybrid::PublicKey,
}

/// The host gate has already verified the receipt and durably fenced this intent.
pub struct DeployConsumption<'a> {
    pub request_id: &'a str,
    pub intent_id: &'a str,
    pub receipt_jti: &'a str,
    pub approved_digest: &'a str,
    pub expected_revision: u64,
    pub receipt_exp: i64,
}

pub struct Action {
    action: ActionV2,
    body: Vec<u8>,
    action_digest: String,
    journal_binding: String,
    approved_digest: String,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub request_id: String,
    #[serde(default)]
    pub revision: Option<u64>,
    #[serde(default)]
    pub receipt: Option<String>,
}

pub struct Admission {
    pub deadline: i64,
}

impl Action {
    pub fn binding(&self) -> &str {
        &self.journal_binding
    }

    pub fn approved_digest(&self) -> &str {
        &self.approved_digest
    }

    pub fn operation(&self) -> &str {
        &self.action.operation
    }

    pub fn action_v2(&self) -> &ActionV2 {
        &self.action
    }
}

/// Convert a 64-char hex SHA-256 string (optionally prefixed with `sha256:`)
/// or an existing 43-char canonical base64url SHA-256 digest into the 43-char
/// base64url digest format required by Cardea v4 `ParameterType::Digest`.
pub fn sha256_digest_b64url(input: &str) -> Result<String> {
    if input.len() == 43 {
        raw::<32>(input)?;
        return Ok(input.to_owned());
    }
    let hex = input.strip_prefix("sha256:").unwrap_or(input);
    ensure!(hex.len() == 64, INVALID);
    let mut bytes = [0u8; 32];
    for (dst, pair) in bytes.iter_mut().zip(hex.as_bytes().as_chunks::<2>().0) {
        *dst = (decode_hex_nibble(pair[0])? << 4) | decode_hex_nibble(pair[1])?;
    }
    Ok(B64.encode(bytes))
}

fn check_text_param(value: &str, max_bytes: usize) -> Result<CatalogValue> {
    ensure!(
        !value.is_empty() && value.len() <= max_bytes && value.trim() == value,
        INVALID
    );
    Ok(CatalogValue::Text(value.to_owned()))
}

fn check_digest_param(value: &str) -> Result<CatalogValue> {
    raw::<32>(value)?;
    Ok(CatalogValue::Text(value.to_owned()))
}

impl Profile {
    pub fn receipt_pins(&self) -> ReceiptPins<'_> {
        let c = &self.config;
        ReceiptPins {
            application_id: &c.client_id,
            audience: &c.action_audience,
            subject: &c.subject,
            environment: self.environment,
            key_generation: c.key_generation,
            capability_generation: c.capability_generation,
            account_epoch: c.account_epoch,
            // Pin::parse always places the active key first in the nonempty set.
            public_key: match &self.sets {
                Sets::Hybrid(h) => &h.receipt_jwks.keys()[0],
                Sets::Standard { pin, .. } => pin,
            },
        }
    }

    /// Reuse the gate's canonical action so submission and verification bind
    /// the same manifest, policy revision and target.
    pub fn deploy_activate_action(&self, canonical: &[u8]) -> Result<Action> {
        let (action, _) = ActionV2::parse(canonical).map_err(invalid)?;
        // ActionV2 checks the envelope, but does not enforce catalog parameters.
        ensure!(action.parameters.len() == 7, INVALID);
        for name in [
            "target_host_id",
            "component_id",
            "artifact_digest",
            "expected_current_digest",
            "manifest_digest",
            "policy_revision",
            "release_id",
        ] {
            let Some(CatalogValue::Text(value)) = action.parameters.get(name) else {
                anyhow::bail!(INVALID);
            };
            match name {
                "expected_current_digest" if value == "initial" => {}
                "expected_current_digest" | "manifest_digest" | "artifact_digest" => {
                    raw::<32>(value)?;
                }
                _ => ensure!(!value.trim().is_empty(), INVALID),
            }
        }
        let expected = self.build_action(
            &action.idempotency_id,
            OP_DEPLOY_ACTIVATE,
            action.parameters.clone(),
        )?;
        ensure!(action == expected.action, INVALID);
        Ok(expected)
    }

    fn build_action(&self, id: &str, operation: &str, parameters: CatalogValues) -> Result<Action> {
        raw::<16>(id)?;
        let action = ActionV2 {
            version: 2,
            kind: ActionKindV2::Authorize,
            principal_id: self.config.client_id.clone(),
            audience: self.config.action_audience.clone(),
            operation: operation.to_owned(),
            resource: None,
            summary: None,
            parameters,
            fulfillment: FulfillmentRequest::Once,
            pending_secs: None,
            idempotency_id: id.to_owned(),
        };
        let raw_action = serde_json::to_vec(&action)?;
        let (_, canonical) = ActionV2::parse(&raw_action).map_err(invalid)?;
        let action_digest = digest_v4(&canonical);
        let approved_digest = B64.encode(action.as_approved().digest().map_err(invalid)?);
        let body = build_action_create_body(&action, None).map_err(invalid)?;
        Ok(Action {
            action,
            body,
            journal_binding: match self.key.interface() {
                Interface::V4 => action_digest.clone(),
                Interface::V1 => {
                    digest_v4(format!("v1:{}:{action_digest}", self.config.kid).as_bytes())
                }
            },
            action_digest,
            approved_digest,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn plugin_install_action(
        &self,
        id: &str,
        machine: &str,
        plugin: &str,
        version: &str,
        artifact_digest: &str,
        envelope_digest: &str,
        policy_digest: &str,
    ) -> Result<Action> {
        let mut params = CatalogValues::new();
        params.insert("machine".into(), check_text_param(machine, 128)?);
        params.insert("plugin".into(), check_text_param(plugin, 128)?);
        params.insert("version".into(), check_text_param(version, 128)?);
        params.insert(
            "artifact_digest".into(),
            check_digest_param(artifact_digest)?,
        );
        params.insert(
            "envelope_digest".into(),
            check_digest_param(envelope_digest)?,
        );
        params.insert("policy_digest".into(), check_digest_param(policy_digest)?);
        self.build_action(id, OP_PLUGIN_INSTALL, params)
    }

    pub fn preference_update_action(
        &self,
        id: &str,
        scope: &str,
        approval_digest: &str,
    ) -> Result<Action> {
        let mut params = CatalogValues::new();
        params.insert("scope".into(), check_text_param(scope, 64)?);
        params.insert(
            "approval_digest".into(),
            check_digest_param(approval_digest)?,
        );
        self.build_action(id, OP_PREFERENCE_UPDATE, params)
    }

    pub fn blueprint_commit_action(&self, id: &str, plan_digest: &str) -> Result<Action> {
        let mut params = CatalogValues::new();
        params.insert("plan_digest".into(), check_digest_param(plan_digest)?);
        self.build_action(id, OP_BLUEPRINT_COMMIT, params)
    }

    pub fn agent_replace_action(
        &self,
        id: &str,
        agent: &str,
        approval_digest: &str,
    ) -> Result<Action> {
        let mut params = CatalogValues::new();
        params.insert("agent".into(), check_text_param(agent, 128)?);
        params.insert(
            "approval_digest".into(),
            check_digest_param(approval_digest)?,
        );
        self.build_action(id, OP_AGENT_REPLACE, params)
    }

    pub fn agent_patch_action(
        &self,
        id: &str,
        agent: &str,
        approval_digest: &str,
    ) -> Result<Action> {
        let mut params = CatalogValues::new();
        params.insert("agent".into(), check_text_param(agent, 128)?);
        params.insert(
            "approval_digest".into(),
            check_digest_param(approval_digest)?,
        );
        self.build_action(id, OP_AGENT_PATCH, params)
    }

    /// The page on which the owner decides.
    // Cardea's owner-facing browser page is shared. Only the machine API
    // uses the Principal's versioned action paths.
    pub fn review_url(request_id: &str) -> String {
        format!("{}/v4/review/{request_id}", super::ORIGIN)
    }

    pub async fn submit(&self, store: &Store, id: &str, action: &Action) -> Result<String> {
        let row = store.reserve_v4_intent(id, action.binding()).await?;
        ensure!(row.receipt_jti.is_none(), INVALID);
        if let Some(request) = row.request_id {
            return Ok(request);
        }
        let raw_reply = self
            .post_raw(
                store,
                &self.key.interface().path("/actions"),
                action.body.clone(),
            )
            .await?;
        let Decision::Known(created) = self
            .key
            .interface()
            .action_create(&raw_reply)
            .map_err(invalid)?
        else {
            anyhow::bail!(INVALID)
        };
        ensure!(
            matches!(created.phase, ActionPhase::Pending | ActionPhase::Approved),
            INVALID
        );
        store
            .bind_v4_request(id, action.binding(), &created.request_id)
            .await?;
        Ok(created.request_id)
    }

    pub(super) fn verify_status_receipt(
        &self,
        action: &Action,
        request_id: &str,
        status: &ActionStatusResponse,
        now: i64,
    ) -> Result<VerifiedActionReceipt> {
        let c = &self.config;
        let verified = match &self.sets {
            Sets::Hybrid(h) => verify_action_status_receipt(
                status,
                &h.receipt_jwks,
                &c.action_audience,
                request_id,
                now,
            ),
            Sets::Standard { receipt, .. } => {
                verify_action_status_receipt(status, receipt, &c.action_audience, request_id, now)
            }
        }
        .map_err(invalid)?;
        let r = &verified.receipt;
        ensure!(
            r.sub == c.subject
                && r.requester.id == c.client_id
                && r.requester.key_generation == c.key_generation
                && r.requester.capability_generation == c.capability_generation
                && verified.consumer.id == c.client_id
                && verified.consumer.key_generation == c.key_generation
                && verified.consumer.capability_generation == c.capability_generation
                && r.account_epoch == c.account_epoch
                && r.environment == self.environment
                && verified.operation == action.operation()
                && verified.resource == action.action.resource
                && r.action_digest == action.action_digest
                && r.approved_digest == action.approved_digest()
                && verified.approved == action.action.as_approved()
                && r.ui_digest == digest_v4(b"null")
                && r.presentation_mode == PresentationMode::None
                && r.decision == VerdictV4::Approve
                && r.uv_at > 0
                && r.uv_at <= r.iat
                && r.iat - r.uv_at <= 60
                && r.iat <= now + RECEIPT_CLOCK_SKEW_SECS
                && r.exp > now,
            INVALID
        );
        Ok(verified)
    }

    async fn pace_status(&self, request_id: &str) -> Result<PollGuard> {
        let slot = {
            let mut polls = self.polls.lock();
            let now = tokio::time::Instant::now();
            // A waiter owns a reference even before acquiring the per-ID lock.
            polls.retain(|_, slot| {
                std::sync::Arc::strong_count(slot) > 1
                    || slot.try_lock().map_or(true, |next| *next > now)
            });
            if polls.len() >= MAX_TRANSACTIONS && !polls.contains_key(request_id) {
                return Err(anyhow::anyhow!("poll pending").context(Unavailable));
            }
            polls
                .entry(request_id.to_owned())
                .or_insert_with(|| std::sync::Arc::new(tokio::sync::Mutex::new(now)))
                .clone()
        };
        let next = slot.lock_owned().await;
        tokio::time::sleep_until(*next).await;
        Ok(PollGuard(next))
    }

    async fn poll_status(&self, store: &Store, request_id: &str) -> Result<ActionStatusResponse> {
        let path = self
            .key
            .interface()
            .action_status_path(request_id)
            .map_err(invalid)?;
        let _poll = match self.key.interface() {
            Interface::V1 => Some(self.pace_status(request_id).await?),
            Interface::V4 => None,
        };
        let raw_reply = self.post_raw(store, &path, b"{}".to_vec()).await?;
        let Decision::Known(status) = self
            .key
            .interface()
            .action_status(&raw_reply)
            .map_err(invalid)?
        else {
            anyhow::bail!(INVALID)
        };
        Ok(status)
    }

    async fn send_consume(
        &self,
        store: &Store,
        request_id: &str,
        verified: &VerifiedActionReceipt,
        intent_bytes: [u8; 16],
    ) -> Result<ActionConsumeResponse> {
        let path = self
            .key
            .interface()
            .action_consume_path(request_id)
            .map_err(invalid)?;
        let body = verified
            .consume_request(intent_bytes)
            .to_canonical_bytes()
            .map_err(invalid)?;
        let raw_reply = self.post_raw(store, &path, body).await?;
        self.key
            .interface()
            .action_consume(&raw_reply)
            .map_err(invalid)
    }

    async fn send_reconcile(
        &self,
        store: &Store,
        request_id: &str,
        intent_id: &str,
        receipt_jti: &str,
    ) -> Result<ActionReconcileResponse> {
        let path = self
            .key
            .interface()
            .action_reconcile_path(request_id)
            .map_err(invalid)?;
        let req = ActionReconcileRequest {
            intent_id: intent_id.to_owned(),
            receipt_jti: receipt_jti.to_owned(),
        };
        let body = req.to_canonical_bytes().map_err(invalid)?;
        let raw_reply = self.post_raw(store, &path, body).await?;
        self.key
            .interface()
            .action_reconcile(&raw_reply)
            .map_err(invalid)
    }

    async fn obtain_verified_receipt(
        &self,
        store: &Store,
        action: &Action,
        approval: &Approval,
        now: i64,
    ) -> Result<VerifiedActionReceipt> {
        // The signature does not cover the revision, so only Cardea's answer
        // may be journaled, also when the caller supplies a receipt.
        let status = self.poll_status(store, &approval.request_id).await?;
        let now = now.max(i64::try_from(now_seconds()?)?);
        let live = self.verify_status_receipt(action, &approval.request_id, &status, now)?;
        self.check_supplied(
            action,
            approval,
            &live.receipt.jti,
            live.expected_revision,
            now,
        )?;
        Ok(live)
    }

    /// A supplied receipt must be the same approval. Its revision is a hint
    /// that nothing signs, so it is not compared.
    fn check_supplied(
        &self,
        action: &Action,
        approval: &Approval,
        jti: &str,
        revision: u64,
        now: i64,
    ) -> Result<()> {
        let receipt = match (approval.revision, approval.receipt.as_deref()) {
            (Some(_), Some(receipt)) => receipt,
            (None, None) => return Ok(()),
            _ => anyhow::bail!(INVALID),
        };
        let supplied = self.verify_status_receipt(
            action,
            &approval.request_id,
            &ActionStatusResponse {
                phase: ActionPhase::Approved,
                revision,
                outcome: Some(ActionOutcome::Once),
                deadline: None,
                lease_id: None,
                receipt: Some(receipt.to_owned()),
            },
            now,
        )?;
        ensure!(supplied.receipt.jti == jti, INVALID);
        Ok(())
    }

    /// Whether the owner has still to decide. A journaled receipt means they
    /// have, and `consume` recovers from there.
    pub(super) async fn awaiting_decision(
        &self,
        store: &Store,
        id: &str,
        action: &Action,
        approval: &Approval,
    ) -> Result<bool> {
        raw::<32>(&approval.request_id)?;
        let intent = store.v4_intent(id).await?;
        ensure!(
            intent.binding == action.binding()
                && intent.request_id.as_ref() == Some(&approval.request_id),
            INVALID
        );
        if intent.receipt_jti.is_some() {
            return Ok(false);
        }
        let status = self.poll_status(store, &approval.request_id).await?;
        Ok(!status.phase.is_terminal())
    }

    /// Admit an approved action, or `None` while there is nothing to act on
    /// yet. When Cardea gives no answer at any step, the next call resumes from
    /// the journal, so the owner never has to approve twice.
    pub async fn admit(
        &self,
        store: &Store,
        id: &str,
        action: &Action,
        approval: &Approval,
    ) -> Result<Option<Admission>> {
        let admitted = match self.awaiting_decision(store, id, action, approval).await {
            Ok(true) => return Ok(None),
            Ok(false) => self.consume(store, id, action, approval).await.map(Some),
            Err(cause) => Err(cause),
        };
        match admitted {
            Err(cause) if cause.is::<super::Unavailable>() => {
                tracing::warn!("Cardea gave no answer; the approval stays open");
                Ok(None)
            }
            settled => settled,
        }
    }

    fn verify_consumed_reply(
        approved_digest: &str,
        id: &str,
        receipt_jti: &str,
        expected_revision: u64,
        receipt_exp: i64,
        consumed: &ActionConsumeResponse,
        now: i64,
    ) -> Result<()> {
        ensure!(
            consumed.consumed
                && consumed.phase == ActionPhase::Consumed
                && consumed.intent_id == id
                && consumed.receipt_jti == receipt_jti
                && consumed.approved_digest == approved_digest
                && expected_revision.checked_add(2) == Some(consumed.revision)
                && receipt_exp == consumed.deadline
                && now < consumed.deadline,
            INVALID
        );
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn reconcile_prepared(
        &self,
        store: &Store,
        id: &str,
        intent_bytes: [u8; 16],
        action: &Action,
        approval: &Approval,
        saved_jti: &str,
        expected_rev: u64,
        saved_exp: i64,
        saved_deadline: Option<i64>,
        now: i64,
    ) -> Result<Admission> {
        self.check_supplied(action, approval, saved_jti, expected_rev, now)?;
        let consumed = match self
            .send_reconcile(store, &approval.request_id, id, saved_jti)
            .await?
        {
            ActionReconcileResponse::Consumed(consumed) => {
                Self::verify_consumed_reply(
                    action.approved_digest(),
                    id,
                    saved_jti,
                    expected_rev,
                    saved_exp,
                    &consumed,
                    i64::try_from(now_seconds()?)?,
                )?;
                consumed
            }
            ActionReconcileResponse::NotConsumed => {
                ensure!(saved_deadline.is_none(), INVALID);
                let status = self.poll_status(store, &approval.request_id).await?;
                let live = self.verify_status_receipt(
                    action,
                    &approval.request_id,
                    &status,
                    i64::try_from(now_seconds()?)?,
                )?;
                ensure!(
                    live.receipt.jti == saved_jti
                        && live.expected_revision == expected_rev
                        && live.receipt.exp == saved_exp,
                    INVALID
                );
                let consumed = self
                    .send_consume(store, &approval.request_id, &live, intent_bytes)
                    .await?;
                Self::verify_consumed_reply(
                    action.approved_digest(),
                    id,
                    saved_jti,
                    expected_rev,
                    saved_exp,
                    &consumed,
                    i64::try_from(now_seconds()?)?,
                )?;
                consumed
            }
        };
        if let Some(deadline) = saved_deadline {
            ensure!(deadline == consumed.deadline, INVALID);
        } else {
            store
                .confirm_v4_consume(id, action.binding(), saved_jti, consumed.deadline)
                .await?;
        }
        Ok(Admission {
            deadline: consumed.deadline,
        })
    }

    pub async fn consume(
        &self,
        store: &Store,
        id: &str,
        action: &Action,
        approval: &Approval,
    ) -> Result<Admission> {
        let intent_bytes = raw::<16>(id)?;
        raw::<32>(&approval.request_id)?;
        let pending = store.v4_intent(id).await?;
        ensure!(
            pending.binding == action.binding()
                && pending.request_id.as_ref() == Some(&approval.request_id)
                && pending.started == 0,
            INVALID
        );
        self.check_sets().await?;
        let now = i64::try_from(now_seconds()?)?;
        if let (Some(saved_jti), Some(saved_rev)) =
            (&pending.receipt_jti, pending.expected_revision)
        {
            let expected_rev = u64::try_from(saved_rev).map_err(invalid)?;
            return self
                .reconcile_prepared(
                    store,
                    id,
                    intent_bytes,
                    action,
                    approval,
                    saved_jti,
                    expected_rev,
                    pending
                        .receipt_exp
                        .ok_or_else(|| anyhow::anyhow!(INVALID))?,
                    pending.deadline,
                    now,
                )
                .await;
        }
        let verified = self
            .obtain_verified_receipt(store, action, approval, now)
            .await?;
        let expected_rev_i64 = i64::try_from(verified.expected_revision)?;
        let first = store
            .prepare_v4_consume(
                id,
                action.binding(),
                &verified.receipt.request_id,
                &verified.receipt.jti,
                expected_rev_i64,
                verified.receipt.exp,
            )
            .await?;
        let journal = store.v4_intent(id).await?;
        ensure!(
            journal.receipt_jti.as_ref() == Some(&verified.receipt.jti)
                && journal.expected_revision == Some(expected_rev_i64)
                && journal.receipt_exp == Some(verified.receipt.exp)
                && journal.started == 0,
            INVALID
        );
        if !first {
            return self
                .reconcile_prepared(
                    store,
                    id,
                    intent_bytes,
                    action,
                    approval,
                    &verified.receipt.jti,
                    verified.expected_revision,
                    verified.receipt.exp,
                    journal.deadline,
                    now,
                )
                .await;
        }
        let consumed = self
            .send_consume(store, &verified.receipt.request_id, &verified, intent_bytes)
            .await?;
        Self::verify_consumed_reply(
            action.approved_digest(),
            id,
            &verified.receipt.jti,
            verified.expected_revision,
            verified.receipt.exp,
            &consumed,
            i64::try_from(now_seconds()?)?,
        )?;
        store
            .confirm_v4_consume(
                id,
                action.binding(),
                &verified.receipt.jti,
                consumed.deadline,
            )
            .await?;
        Ok(Admission {
            deadline: consumed.deadline,
        })
    }
}

impl Profile {
    /// Before the deployment gate fences a fresh consume, check the pinned
    /// receipt key against the live v1 sets. Reconciliation needs no refresh.
    pub async fn preflight_deploy(&self) -> Result<()> {
        if self.key.interface() == Interface::V1 {
            self.check_machine_sets().await?;
        }
        Ok(())
    }

    pub async fn consume_deploy(
        &self,
        store: &Store,
        c: &DeployConsumption<'_>,
    ) -> cardea_authorization::Result<ActionConsumeResponse> {
        c.check_deadline()?;
        let path = self
            .key
            .interface()
            .action_consume_path(c.request_id)
            .map_err(invalid_deploy_request)?;
        let body = ActionConsumeRequest {
            intent_id: c.intent_id.into(),
            receipt_jti: c.receipt_jti.into(),
            approved_digest: c.approved_digest.into(),
            expected_revision: c.expected_revision,
        }
        .to_canonical_bytes()
        .map_err(invalid_deploy_request)?;
        let raw = self
            .post_raw(store, &path, body)
            .await
            .map_err(deploy_error)?;
        c.verify(
            self.key
                .interface()
                .action_consume(&raw)
                .map_err(invalid_deploy_reply)?,
        )
    }

    pub async fn reconcile_deploy(
        &self,
        store: &Store,
        c: &DeployConsumption<'_>,
    ) -> cardea_authorization::Result<ActionConsumeResponse> {
        c.check_deadline()?;
        match self
            .send_reconcile(store, c.request_id, c.intent_id, c.receipt_jti)
            .await
            .map_err(deploy_error)?
        {
            ActionReconcileResponse::Consumed(reply) => c.verify(reply),
            ActionReconcileResponse::NotConsumed => {
                Err(cardea_authorization::Error::OutcomeUnknown)
            }
        }
    }
}

fn invalid_deploy_request(cause: impl std::fmt::Debug) -> cardea_authorization::Error {
    tracing::debug!(?cause, "invalid Cardea deployment consume request");
    cardea_authorization::Error::InvalidContract
}

fn invalid_deploy_reply(cause: impl std::fmt::Debug) -> cardea_authorization::Error {
    tracing::debug!(?cause, "unverified Cardea deployment confirmation");
    cardea_authorization::Error::OutcomeUnknown
}

fn deploy_error(error: anyhow::Error) -> cardea_authorization::Error {
    error
        .downcast()
        .unwrap_or(cardea_authorization::Error::Unavailable)
}

impl DeployConsumption<'_> {
    fn check_deadline(&self) -> cardea_authorization::Result<i64> {
        let now = chrono::Utc::now().timestamp();
        if now >= self.receipt_exp {
            return Err(cardea_authorization::Error::Expired);
        }
        Ok(now)
    }

    fn verify(
        &self,
        reply: ActionConsumeResponse,
    ) -> cardea_authorization::Result<ActionConsumeResponse> {
        let now = self.check_deadline()?;
        if now >= reply.deadline {
            return Err(cardea_authorization::Error::Expired);
        }
        Profile::verify_consumed_reply(
            self.approved_digest,
            self.intent_id,
            self.receipt_jti,
            self.expected_revision,
            self.receipt_exp,
            &reply,
            now,
        )
        .map_err(invalid_deploy_reply)?;
        Ok(reply)
    }
}
