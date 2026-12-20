//! Worker b86a1501 accepts only ExecuteFacts and a string-valued canonical action.
use super::*;
#[derive(Serialize)]
pub struct Action {
    action: String,
    action_digest: String,
    ui_digest: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    request_id: String,
    revision: i64,
    receipt: String,
}

pub struct Admission {
    pub deadline: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Created {
    request_id: String,
    revision: i64,
    phase: String,
}
#[derive(Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case", deny_unknown_fields)]
enum ReviewStatus {
    Approved {
        revision: i64,
        receipt: String,
    },
    Consumed {
        revision: i64,
        intent_id: String,
        consume_until: i64,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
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

impl Action {
    pub fn binding(&self) -> &str {
        &self.action_digest
    }
}

impl Profile {
    pub fn action(
        &self,
        id: &str,
        resource: &str,
        target: &str,
        scope: &str,
        recipient: &str,
    ) -> Result<Action> {
        raw::<16>(id)?;
        let c = &self.config;
        // Closed JCS subset: lexicographic ASCII member names, only strings,
        // booleans and small unsigned integers. No normalization or floating point.
        let mut facts = json!({"audience":c.action_audience,"environment":c.environment,"idempotency_id":id,
            "kind":"action.execute","parameters":{"amount":1,"destructive":true,"recipient":recipient,
                "scope":scope,"target":target,"unit":"plugin installation"},
            "principal_id":c.client_id,"resource":resource,"version":4});
        facts.sort_all_objects();
        let action = serde_json::to_string(&facts)?;
        ensure!(action.len() <= 16384, INVALID);
        Ok(Action {
            action_digest: digest(action.as_bytes()),
            action,
            ui_digest: digest(b"null"),
        })
    }

    pub async fn submit(&self, store: &Store, id: &str, action: &Action) -> Result<String> {
        let row = store.reserve_v4_intent(id, action.binding()).await?;
        ensure!(row.receipt_jti.is_none(), INVALID);
        if let Some(request) = row.request_id {
            return Ok(request);
        }
        let r: Created = self
            .post(store, "/v4/actions", serde_json::to_value(action)?)
            .await?;
        raw::<32>(&r.request_id)?;
        ensure!(
            r.revision >= 0 && matches!(r.phase.as_str(), "pending" | "approved"),
            INVALID
        );
        store
            .bind_v4_request(id, action.binding(), &r.request_id)
            .await?;
        Ok(r.request_id)
    }

    pub(super) fn receipt(&self, a: &Action, approval: &Approval, now: i64) -> Result<Receipt> {
        let c = &self.config;
        let r: Receipt = verify(&c.receipt_jwks, "cardea-receipt+jwt", &approval.receipt)?;
        raw::<16>(&r.jti)?;
        raw::<32>(&r.request_id)?;
        ensure!(
            r.version == 4
                && r.iss == ISSUER
                && r.sub == c.subject
                && r.aud == c.action_audience
                && r.principal_id == c.client_id
                && r.principal_generation == c.key_generation
                && r.capability_generation == c.capability_generation
                && r.account_epoch == c.account_epoch
                && r.request_id == approval.request_id
                && r.kind == "action.execute"
                && r.presentation_mode == "none"
                && r.decision == "approve"
                && r.uv_at > 0
                && r.uv_at <= r.iat
                && r.iat - r.uv_at <= 60
                && r.iat <= now + RECEIPT_CLOCK_SKEW_SECS
                && r.exp > now
                && r.exp == r.iat + 60
                && r.action_digest == digest(a.action.as_bytes())
                && r.ui_digest == digest(b"null"),
            INVALID
        );
        Ok(r)
    }

    pub async fn consume(
        &self,
        store: &Store,
        id: &str,
        a: &Action,
        approval: &Approval,
    ) -> Result<Admission> {
        let pending = store.v4_intent(id).await?;
        ensure!(
            pending.binding == a.binding()
                && pending.request_id.as_ref() == Some(&approval.request_id)
                && pending.started == 0
                && approval.revision >= 0,
            INVALID
        );
        self.check_sets().await?;
        let r = self.receipt(a, approval, i64::try_from(now_seconds()?)?)?;
        let first = store
            .prepare_v4_consume(id, a.binding(), &r.request_id, &r.jti, approval.revision)
            .await?;
        let journal = store.v4_intent(id).await?;
        ensure!(
            journal.receipt_jti.as_ref() == Some(&r.jti)
                && journal.expected_revision == Some(approval.revision)
                && journal.started == 0,
            INVALID
        );
        let body =
            json!({"expected_revision":approval.revision,"receipt_jti":r.jti,"intent_id":id});
        let send = |op: &'static str| {
            let body = body.clone();
            let path = format!("/v4/review/{}/{op}", r.request_id);
            async move { self.post::<ReviewStatus>(store, &path, body).await }
        };
        let answer = if first {
            send("consume").await?
        } else {
            match send("status").await? {
                ReviewStatus::Approved { revision, receipt } => {
                    // The original POST may never have reached Cardea. Only the
                    // same verified receipt and revision permit that exact CAS.
                    ensure!(
                        journal.deadline.is_none()
                            && revision == approval.revision
                            && receipt == approval.receipt
                            && i64::try_from(now_seconds()?)? < r.exp,
                        INVALID
                    );
                    send("consume").await?
                }
                consumed @ ReviewStatus::Consumed { .. } => consumed,
            }
        };
        let ReviewStatus::Consumed {
            revision,
            intent_id,
            consume_until,
        } = answer
        else {
            anyhow::bail!(INVALID)
        };
        // The Worker increments once on reservation and once on reconciliation.
        ensure!(
            intent_id == id
                && approval.revision.checked_add(2) == Some(revision)
                && consume_until == r.exp
                && i64::try_from(now_seconds()?)? < r.exp,
            INVALID
        );
        if let Some(deadline) = journal.deadline {
            ensure!(deadline == r.exp, INVALID)
        } else {
            store
                .confirm_v4_consume(id, a.binding(), &r.jti, r.exp)
                .await?
        }
        Ok(Admission { deadline: r.exp })
    }
}
