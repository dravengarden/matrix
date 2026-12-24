//! The grants of specialized tools, their holds, and the passive spend. All SQL
//! on these rows is here (`specs/changes/chg-n24pzc-hub-sunset`, "Moving
//! accounts, auth and Machines").

use sha2::{Digest, Sha256};

use super::extensions::{parse_offering_payload, read_backend, write_backend};
use super::{
    BillingMode, Card, ChargeKind, Context, CostProvenance, Evidence, HoldState, NewToolGrant,
    PassiveSpendAggregate, PassiveSpendAggregateBucket, PassiveSpendRecord, Result,
    SpecializedToolGrant, StorageBackend, Store, ToolGrantHold, ToolGrantHoldRequest,
    ToolGrantSettlement, ensure, short_id, sql, valid_text,
};
use crate::model::short_id::TIER_L;

const GRANT_COLS: &str = "grant_id,agent_id,agent_revision,tool_id,tool_revision,task,offering_id,offering_revision,account_id,credential_generation,entitlement_id,expires_at_ms,cap_usd_micros,spent_usd_micros,held_usd_micros,revoked,created_at_ms,revoked_at_ms";
const PASSIVE_SPEND_AGGREGATE_LIMIT: usize = 2000;

fn deterministic_grant_id(owner: &str, operation_id: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"matrix:supply:tool-grant-op:v1\0");
    hasher.update(owner.as_bytes());
    hasher.update(b"\0");
    hasher.update(operation_id.as_bytes());
    let digest = hasher.finalize();
    short_id::mint_deterministic("stg", &digest, TIER_L)
}

fn validate_idempotent_grant_request(owner: &str, op_id: &str, req: &NewToolGrant) -> Result<()> {
    ensure!(
        req.owner_confirmed,
        "specialized tool grant requires explicit owner confirmation"
    );
    ensure!(
        valid_text(owner)
            && valid_text(op_id)
            && op_id.len() <= 128
            && valid_text(&req.agent.id)
            && req.agent.revision > 0
            && valid_text(&req.tool_id)
            && req.tool_revision > 0
            && valid_text(&req.offering.id)
            && req.offering.revision > 0
            && valid_text(&req.account_id)
            && req.credential_generation > 0
            && valid_text(&req.entitlement_id)
            && req.now_ms > 0
            && req.expires_at_ms > req.now_ms
            && req.cap_usd_micros > 0,
        "invalid specialized tool grant"
    );
    Ok(())
}

fn verify_grant_offering_payload(payload: &str, req: &NewToolGrant) -> Result<()> {
    let (card, _) = parse_offering_payload(payload)?;
    let Card::Offering {
        task,
        protocol,
        capabilities,
        ..
    } = card
    else {
        anyhow::bail!("invalid offering");
    };
    ensure!(
        task == req.task.offering_task()
            && protocol == req.task.required_protocol()
            && capabilities.get(req.task.as_str()) == Some(&Evidence::Verified),
        "offering does not match verified specialized task"
    );
    Ok(())
}

fn grant_matches_request(existing: &SpecializedToolGrant, req: &NewToolGrant) -> bool {
    existing.agent == req.agent
        && existing.tool_id == req.tool_id
        && existing.tool_revision == req.tool_revision
        && existing.task == req.task
        && existing.offering == req.offering
        && existing.account_id == req.account_id
        && existing.credential_generation == req.credential_generation
        && existing.entitlement_id == req.entitlement_id
        && existing.expires_at_ms == req.expires_at_ms
        && existing.cap_usd_micros == req.cap_usd_micros
}

impl Store {
    /// Issue a person-only revocable specialized tool grant (`req-v2p906`).
    /// Never modifies `account_metadata.agent_initiated_use`.
    pub async fn issue_tool_grant(
        &self,
        owner: &str,
        req: &NewToolGrant,
    ) -> Result<SpecializedToolGrant> {
        ensure!(
            req.owner_confirmed,
            "specialized tool grant requires explicit owner confirmation"
        );
        ensure!(
            valid_text(owner)
                && valid_text(&req.agent.id)
                && req.agent.revision > 0
                && valid_text(&req.tool_id)
                && req.tool_revision > 0
                && valid_text(&req.offering.id)
                && req.offering.revision > 0
                && valid_text(&req.account_id)
                && req.credential_generation > 0
                && valid_text(&req.entitlement_id)
                && req.now_ms > 0
                && req.expires_at_ms > req.now_ms
                && req.cap_usd_micros > 0,
            "invalid specialized tool grant"
        );
        let grant_id = short_id::mint_m("stg");
        let _copy = self.catalog_copy().await?;
        write!(self, tx, {
            let active: i64 = sql::query_scalar(
                "SELECT COUNT(*) FROM agent_revisions r JOIN agents a ON a.owner_user_id=r.owner_user_id AND a.id=r.agent_id AND a.current_revision=r.revision WHERE r.owner_user_id=$1 AND r.agent_id=$2 AND r.revision=$3 AND NOT a.archived AND a.alias_of IS NULL",
            ).bind(owner).bind(&req.agent.id).bind(req.agent.revision).fetch_one(&mut *tx).await?;
            ensure!(active == 1, "missing or archived agent revision");
            let payload: String = sql::query_scalar(
                "SELECT o.payload FROM offerings o JOIN providers p ON p.owner_user_id=o.owner_user_id AND p.id=o.provider_id AND p.revision=o.provider_revision JOIN account_metadata m ON m.owner_user_id=p.owner_user_id AND m.vendor=p.provider_key WHERE o.owner_user_id=$1 AND o.id=$2 AND o.revision=$3 AND m.account_id=$4",
            ).bind(owner).bind(&req.offering.id).bind(req.offering.revision).bind(&req.account_id).fetch_one(&mut *tx).await?;
            let Card::Offering {
                task,
                protocol,
                capabilities,
                ..
            } = serde_json::from_str(&payload)?
            else {
                anyhow::bail!("invalid offering");
            };
            ensure!(
                task == req.task.offering_task()
                    && protocol == req.task.required_protocol()
                    && capabilities.get(req.task.as_str()) == Some(&Evidence::Verified),
                "offering does not match verified specialized task"
            );
            sql::query("INSERT INTO specialized_tool_grants(owner_user_id,grant_id,agent_id,agent_revision,tool_id,tool_revision,task,offering_id,offering_revision,account_id,credential_generation,entitlement_id,expires_at_ms,cap_usd_micros,spent_usd_micros,held_usd_micros,revoked,created_at_ms,revoked_at_ms) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,0,0,FALSE,$15,NULL)")
                .bind(owner).bind(&grant_id).bind(&req.agent.id).bind(req.agent.revision)
                .bind(&req.tool_id).bind(req.tool_revision).bind(req.task.as_str())
                .bind(&req.offering.id).bind(req.offering.revision).bind(&req.account_id)
                .bind(req.credential_generation).bind(&req.entitlement_id)
                .bind(req.expires_at_ms).bind(req.cap_usd_micros).bind(req.now_ms)
                .execute(&mut *tx).await?;
        });
        self.load_tool_grant(owner, &grant_id).await
    }

    /// Issue a person-only specialized tool grant with optional deterministic
    /// `operation_id` deduplication (`(owner, operation_id)` -> stable `grant_id`).
    /// Identical retries return `(existing, true)`; conflicting payloads fail
    /// with `"operation_id_conflict"`.
    pub async fn issue_tool_grant_idempotent(
        &self,
        owner: &str,
        operation_id: Option<&str>,
        req: &NewToolGrant,
    ) -> Result<(SpecializedToolGrant, bool)> {
        let Some(op_id) = operation_id else {
            return Ok((self.issue_tool_grant(owner, req).await?, false));
        };
        validate_idempotent_grant_request(owner, op_id, req)?;
        let grant_id = deterministic_grant_id(owner, op_id);
        let existing_sql = format!(
            "SELECT {GRANT_COLS} FROM specialized_tool_grants WHERE owner_user_id=$1 AND grant_id=$2"
        );
        let mut replayed = false;
        write_backend!(self, tx, "supply::issue_tool_grant_idempotent", {
            let existing: Option<SpecializedToolGrant> = sql::query_as(&existing_sql)
                .bind(owner)
                .bind(&grant_id)
                .fetch_optional(&mut *tx)
                .await?;
            if let Some(found) = existing {
                ensure!(grant_matches_request(&found, req), "operation_id_conflict");
                replayed = true;
            } else {
                let active: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM agent_revisions r JOIN agents a ON a.owner_user_id=r.owner_user_id AND a.id=r.agent_id AND a.current_revision=r.revision WHERE r.owner_user_id=$1 AND r.agent_id=$2 AND r.revision=$3 AND NOT a.archived AND a.alias_of IS NULL",
                )
                .bind(owner)
                .bind(&req.agent.id)
                .bind(req.agent.revision)
                .fetch_one(&mut *tx)
                .await?;
                ensure!(active == 1, "missing or archived agent revision");
                let payload: String = sql::query_scalar(
                    "SELECT o.payload FROM offerings o JOIN providers p ON p.owner_user_id=o.owner_user_id AND p.id=o.provider_id AND p.revision=o.provider_revision JOIN account_metadata m ON m.owner_user_id=p.owner_user_id AND m.vendor=p.provider_key WHERE o.owner_user_id=$1 AND o.id=$2 AND o.revision=$3 AND m.account_id=$4",
                )
                .bind(owner)
                .bind(&req.offering.id)
                .bind(req.offering.revision)
                .bind(&req.account_id)
                .fetch_one(&mut *tx)
                .await?;
                verify_grant_offering_payload(&payload, req)?;
                let inserted = sql::query(
                    "INSERT INTO specialized_tool_grants(owner_user_id,grant_id,agent_id,agent_revision,tool_id,tool_revision,task,offering_id,offering_revision,account_id,credential_generation,entitlement_id,expires_at_ms,cap_usd_micros,spent_usd_micros,held_usd_micros,revoked,created_at_ms,revoked_at_ms) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,0,0,FALSE,$15,NULL) ON CONFLICT(owner_user_id,grant_id) DO NOTHING",
                )
                .bind(owner)
                .bind(&grant_id)
                .bind(&req.agent.id)
                .bind(req.agent.revision)
                .bind(&req.tool_id)
                .bind(req.tool_revision)
                .bind(req.task.as_str())
                .bind(&req.offering.id)
                .bind(req.offering.revision)
                .bind(&req.account_id)
                .bind(req.credential_generation)
                .bind(&req.entitlement_id)
                .bind(req.expires_at_ms)
                .bind(req.cap_usd_micros)
                .bind(req.now_ms)
                .execute(&mut *tx)
                .await?;
                if inserted.rows_affected() == 0 {
                    let raced: SpecializedToolGrant = sql::query_as(&existing_sql)
                        .bind(owner)
                        .bind(&grant_id)
                        .fetch_one(&mut *tx)
                        .await?;
                    ensure!(grant_matches_request(&raced, req), "operation_id_conflict");
                    replayed = true;
                }
            }
        });
        Ok((self.load_tool_grant(owner, &grant_id).await?, replayed))
    }

    pub async fn revoke_tool_grant(
        &self,
        owner: &str,
        grant_id: &str,
        owner_confirmed: bool,
        now_ms: i64,
    ) -> Result<()> {
        ensure!(
            owner_confirmed && valid_text(owner) && valid_text(grant_id) && now_ms > 0,
            "invalid revocation request"
        );
        write!(self, tx, {
            let res = sql::query("UPDATE specialized_tool_grants SET revoked=TRUE,revoked_at_ms=$3 WHERE owner_user_id=$1 AND grant_id=$2 AND NOT revoked")
                .bind(owner).bind(grant_id).bind(now_ms).execute(&mut *tx).await?;
            ensure!(res.rows_affected() == 1, "grant missing or already revoked");
        });
        Ok(())
    }

    pub async fn load_tool_grant(&self, owner: &str, id: &str) -> Result<SpecializedToolGrant> {
        let q = format!(
            "SELECT {GRANT_COLS} FROM specialized_tool_grants WHERE owner_user_id=$1 AND grant_id=$2"
        );
        Ok(read!(
            self,
            db,
            sql::query_as(&q)
                .bind(owner)
                .bind(id)
                .fetch_one(&db.pool)
                .await?
        ))
    }

    pub async fn list_tool_grants(&self, owner: &str) -> Result<Vec<SpecializedToolGrant>> {
        let q = format!(
            "SELECT {GRANT_COLS} FROM specialized_tool_grants WHERE owner_user_id=$1 ORDER BY created_at_ms DESC, grant_id ASC"
        );
        Ok(read!(
            self,
            db,
            sql::query_as(&q).bind(owner).fetch_all(&db.pool).await?
        ))
    }

    /// Atomically lock Account registry, verify active current Agent revision
    /// and grant scope, and reserve worst-case cost by operation ID before dispatch.
    pub async fn hold_tool_grant_cost(
        &self,
        owner: &str,
        req: &ToolGrantHoldRequest,
    ) -> Result<ToolGrantHold> {
        ensure!(
            !req.explicit_block,
            "explicit block denies specialized tool dispatch"
        );
        let worst_case = req
            .worst_case_usd_micros
            .filter(|v| *v > 0)
            .context("unknown or non-positive worst-case cost bound")?;
        ensure!(
            valid_text(owner) && valid_text(&req.operation_id) && req.now_ms > 0,
            "invalid hold request"
        );
        let is_pg = matches!(&self.backend, StorageBackend::Postgres(_));
        let lock = if is_pg { " FOR UPDATE" } else { "" };
        let reg_sql =
            format!("SELECT value FROM provider_account_registries WHERE owner_user_id=$1{lock}");
        let grant_sql = format!(
            "SELECT {GRANT_COLS} FROM specialized_tool_grants WHERE owner_user_id=$1 AND grant_id=$2{lock}"
        );
        write!(self, tx, {
            if is_pg {
                sql::query("SET LOCAL synchronous_commit = on")
                    .execute(&mut *tx)
                    .await?;
            }
            let reg_raw: String = sql::query_scalar(&reg_sql)
                .bind(owner)
                .fetch_one(&mut *tx)
                .await?;
            let registry: crate::store::provider_accounts::Registry =
                serde_json::from_str(&reg_raw)?;
            ensure!(
                registry
                    .accounts
                    .iter()
                    .any(|a| a.id.as_str() == req.account_id
                        && a.provider_id == "matrix-pi"
                        && a.available()
                        && a.portable_credentials),
                "specialized tool account unavailable"
            );
            let active_agent: i64 = sql::query_scalar(
                "SELECT COUNT(*) FROM agents WHERE owner_user_id=$1 AND id=$2 AND current_revision=$3 AND NOT archived AND alias_of IS NULL",
            ).bind(owner).bind(&req.agent.id).bind(req.agent.revision).fetch_one(&mut *tx).await?;
            ensure!(active_agent == 1, "grant agent archived or superseded");
            let grant: SpecializedToolGrant = sql::query_as(&grant_sql)
                .bind(owner)
                .bind(&req.grant_id)
                .fetch_one(&mut *tx)
                .await?;
            ensure!(
                !grant.revoked && req.now_ms < grant.expires_at_ms,
                "specialized tool grant revoked or expired"
            );
            ensure!(
                grant.agent == req.agent
                    && grant.tool_id == req.tool_id
                    && grant.tool_revision == req.tool_revision
                    && grant.task == req.task
                    && grant.offering == req.offering
                    && grant.account_id == req.account_id
                    && grant.credential_generation == req.credential_generation
                    && grant.entitlement_id == req.entitlement_id,
                "specialized tool grant scope mismatch"
            );
            let effective_cap = req
                .narrower_cap_usd_micros
                .map_or(grant.cap_usd_micros, |c| grant.cap_usd_micros.min(c));
            let next_committed = grant
                .spent_usd_micros
                .checked_add(grant.held_usd_micros)
                .and_then(|v| v.checked_add(worst_case))
                .context("cost cap overflow")?;
            ensure!(
                effective_cap > 0 && next_committed <= effective_cap,
                "specialized tool grant cap exceeded"
            );
            let inserted = sql::query("INSERT INTO specialized_tool_holds(owner_user_id,operation_id,grant_id,task,reserved_usd_micros,settled_usd_micros,state,receipt_id,created_at_ms,updated_at_ms) VALUES($1,$2,$3,$4,$5,NULL,'held',NULL,$6,$6) ON CONFLICT(owner_user_id,operation_id) DO NOTHING")
                .bind(owner).bind(&req.operation_id).bind(&req.grant_id).bind(req.task.as_str()).bind(worst_case).bind(req.now_ms)
                .execute(&mut *tx).await?;
            ensure!(
                inserted.rows_affected() == 1,
                "specialized tool operation requires reconciliation"
            );
            sql::query("UPDATE specialized_tool_grants SET held_usd_micros=held_usd_micros+$3 WHERE owner_user_id=$1 AND grant_id=$2")
                .bind(owner).bind(&req.grant_id).bind(worst_case).execute(&mut *tx).await?;
        });
        self.load_tool_grant_hold(owner, &req.operation_id).await
    }

    pub async fn finalize_tool_grant_cost(
        &self,
        owner: &str,
        operation_id: &str,
        settlement: ToolGrantSettlement,
        now_ms: i64,
    ) -> Result<ToolGrantHold> {
        type HoldStateRow = (String, i64, String, Option<String>, Option<i64>);
        type GrantKeyRow = (String, String, i64, String, String);
        ensure!(
            valid_text(owner) && valid_text(operation_id) && now_ms > 0,
            "invalid settlement request"
        );
        let is_pg = matches!(&self.backend, StorageBackend::Postgres(_));
        let lock = if is_pg { " FOR UPDATE" } else { "" };
        let hold_sql = format!(
            "SELECT grant_id,reserved_usd_micros,state,receipt_id,settled_usd_micros FROM specialized_tool_holds WHERE owner_user_id=$1 AND operation_id=$2{lock}"
        );
        let grant_sql = format!(
            "SELECT agent_id,offering_id,offering_revision,account_id,entitlement_id FROM specialized_tool_grants WHERE owner_user_id=$1 AND grant_id=$2{lock}"
        );
        write!(self, tx, {
            if is_pg {
                sql::query("SET LOCAL synchronous_commit = on")
                    .execute(&mut *tx)
                    .await?;
            }
            let (grant_id, reserved, raw_state, prev_rcpt, prev_amt): HoldStateRow =
                sql::query_as(&hold_sql)
                    .bind(owner)
                    .bind(operation_id)
                    .fetch_one(&mut *tx)
                    .await?;
            let state = HoldState::parse(&raw_state)?;
            match settlement {
                ToolGrantSettlement::Settled {
                    receipt_id,
                    actual_usd_micros,
                    spend,
                } => {
                    if state == HoldState::Settled {
                        ensure!(
                            prev_rcpt.as_deref() == Some(receipt_id.as_str())
                                && prev_amt == Some(actual_usd_micros),
                            "conflicting specialized tool settlement replay"
                        );
                    } else {
                        ensure!(
                            matches!(state, HoldState::Held | HoldState::Uncertain)
                                && valid_text(&receipt_id)
                                && (0..=reserved).contains(&actual_usd_micros),
                            "invalid specialized tool settlement"
                        );
                        let (agent_id, offering_id, offering_rev, account_id, entitlement_id): GrantKeyRow =
                            sql::query_as(&grant_sql).bind(owner).bind(&grant_id).fetch_one(&mut *tx).await?;
                        sql::query("UPDATE specialized_tool_holds SET state='settled',settled_usd_micros=$3,receipt_id=$4,updated_at_ms=$5 WHERE owner_user_id=$1 AND operation_id=$2")
                            .bind(owner).bind(operation_id).bind(actual_usd_micros).bind(&receipt_id).bind(now_ms).execute(&mut *tx).await?;
                        sql::query("UPDATE specialized_tool_grants SET held_usd_micros=held_usd_micros-$3,spent_usd_micros=spent_usd_micros+$4 WHERE owner_user_id=$1 AND grant_id=$2")
                            .bind(owner).bind(&grant_id).bind(reserved).bind(actual_usd_micros).execute(&mut *tx).await?;
                        if let Some(meta) = spend {
                            ensure!(meta.pricing_revision > 0, "invalid pricing revision");
                            let (provider_key, model_id): (String, String) = sql::query_as(
                                "SELECT p.provider_key,o.model_id FROM offerings o JOIN providers p ON p.owner_user_id=o.owner_user_id AND p.id=o.provider_id AND p.revision=o.provider_revision WHERE o.owner_user_id=$1 AND o.id=$2 AND o.revision=$3",
                            ).bind(owner).bind(&offering_id).bind(offering_rev).fetch_one(&mut *tx).await?;
                            sql::query("INSERT INTO passive_spend_ledger(owner_user_id,receipt_id,contribution_key,account_id,entitlement_id,provider_key,offering_id,offering_revision,model_id,runtime,agent_id,pricing_revision,downstream_host,cost_provenance,cost_usd_micros,billing_mode,charge_kind,input_tokens,output_tokens,recorded_at_ms) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,'pi',$10,$11,NULL,'estimated',$12,'api_usd','tool',$13,$14,$15) ON CONFLICT(owner_user_id,receipt_id,contribution_key) DO NOTHING")
                                .bind(owner).bind(&receipt_id).bind(format!("tool:{operation_id}"))
                                .bind(&account_id).bind(&entitlement_id).bind(&provider_key)
                                .bind(&offering_id).bind(offering_rev).bind(&model_id)
                                .bind(&agent_id).bind(meta.pricing_revision).bind(actual_usd_micros)
                                .bind(meta.input_tokens).bind(meta.output_tokens).bind(now_ms)
                                .execute(&mut *tx).await?;
                        }
                    }
                }
                ToolGrantSettlement::Uncertain => {
                    ensure!(
                        state == HoldState::Held,
                        "only held operation can become uncertain"
                    );
                    sql::query("UPDATE specialized_tool_holds SET state='uncertain',updated_at_ms=$3 WHERE owner_user_id=$1 AND operation_id=$2")
                        .bind(owner).bind(operation_id).bind(now_ms).execute(&mut *tx).await?;
                }
                ToolGrantSettlement::ProvenNotDispatched => {
                    ensure!(
                        state == HoldState::Held,
                        "cannot release uncertain or settled hold"
                    );
                    sql::query("UPDATE specialized_tool_holds SET state='released',updated_at_ms=$3 WHERE owner_user_id=$1 AND operation_id=$2")
                        .bind(owner).bind(operation_id).bind(now_ms).execute(&mut *tx).await?;
                    sql::query("UPDATE specialized_tool_grants SET held_usd_micros=held_usd_micros-$3 WHERE owner_user_id=$1 AND grant_id=$2")
                        .bind(owner).bind(&grant_id).bind(reserved).execute(&mut *tx).await?;
                }
            }
        });
        self.load_tool_grant_hold(owner, operation_id).await
    }

    pub async fn load_tool_grant_hold(&self, owner: &str, op_id: &str) -> Result<ToolGrantHold> {
        Ok(read!(
            self,
            db,
            sql::query_as("SELECT operation_id,grant_id,task,reserved_usd_micros,settled_usd_micros,state,receipt_id,created_at_ms,updated_at_ms FROM specialized_tool_holds WHERE owner_user_id=$1 AND operation_id=$2")
                .bind(owner).bind(op_id).fetch_one(&db.pool).await?
        ))
    }

    /// Append a passive spend contribution keyed by (owner, receipt, contribution).
    /// Retries deduplicate cleanly; Unknown provenance never persists $0.
    pub async fn append_passive_spend(&self, owner: &str, r: &PassiveSpendRecord) -> Result<bool> {
        let cost_ok = match r.cost_provenance {
            CostProvenance::Unknown => r.cost_usd_micros.is_none(),
            CostProvenance::Reported | CostProvenance::Estimated => {
                r.cost_usd_micros.is_some_and(|v| v >= 0)
            }
        };
        ensure!(
            valid_text(owner)
                && valid_text(&r.receipt_id)
                && valid_text(&r.contribution_key)
                && valid_text(&r.account_id)
                && r.recorded_at_ms > 0
                && cost_ok,
            "invalid passive spend record"
        );
        let inserted;
        write_backend!(self, tx, "supply::append_passive_spend", {
            let res = sql::query("INSERT INTO passive_spend_ledger(owner_user_id,receipt_id,contribution_key,account_id,entitlement_id,provider_key,offering_id,offering_revision,model_id,runtime,agent_id,pricing_revision,downstream_host,cost_provenance,cost_usd_micros,billing_mode,charge_kind,input_tokens,output_tokens,recorded_at_ms) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20) ON CONFLICT(owner_user_id,receipt_id,contribution_key) DO NOTHING")
                .bind(owner).bind(&r.receipt_id).bind(&r.contribution_key).bind(&r.account_id)
                .bind(r.entitlement_id.as_deref()).bind(r.provider_key.as_deref())
                .bind(r.offering_id.as_deref()).bind(r.offering_revision)
                .bind(r.model_id.as_deref()).bind(r.runtime.as_deref())
                .bind(r.agent_id.as_deref()).bind(r.pricing_revision)
                .bind(r.downstream_host.as_deref()).bind(r.cost_provenance.as_str())
                .bind(r.cost_usd_micros).bind(r.billing_mode.as_str())
                .bind(r.charge_kind.as_str()).bind(r.input_tokens)
                .bind(r.output_tokens).bind(r.recorded_at_ms)
                .execute(&mut *tx).await?;
            inserted = res.rows_affected() == 1;
        });
        Ok(inserted)
    }

    pub async fn list_passive_spend(
        &self,
        owner: &str,
        limit: u16,
    ) -> Result<Vec<PassiveSpendRecord>> {
        ensure!((1..=500).contains(&limit), "invalid passive spend limit");
        Ok(read_backend!(
            self,
            db,
            sql::query_as("SELECT receipt_id,contribution_key,account_id,entitlement_id,provider_key,offering_id,offering_revision,model_id,runtime,agent_id,pricing_revision,downstream_host,cost_provenance,cost_usd_micros,billing_mode,charge_kind,input_tokens,output_tokens,recorded_at_ms FROM passive_spend_ledger WHERE owner_user_id=$1 ORDER BY recorded_at_ms DESC, receipt_id ASC, contribution_key ASC LIMIT $2")
                .bind(owner).bind(i64::from(limit)).fetch_all(&db.pool).await?
        ))
    }

    /// Aggregate passive spend in SQL over the full owner `passive_spend_ledger`
    /// grouped by `(account_id, entitlement_id, provider_key, model_id, agent_id,
    /// downstream_host, billing_mode, charge_kind, cost_provenance)` so totals
    /// never silently truncate at 500 raw rows while preserving `$0.00` reported
    /// cost vs `estimated` vs `unknown`.
    pub async fn aggregate_passive_spend(&self, owner: &str) -> Result<PassiveSpendAggregate> {
        type AggRow = (
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            BillingMode,
            ChargeKind,
            CostProvenance,
            i64,
            i64,
            i64,
            i64,
        );
        ensure!(valid_text(owner), "invalid owner");
        let (total_rows, earliest, latest): (i64, Option<i64>, Option<i64>) = read_backend!(
            self,
            db,
            sql::query_as(
                "SELECT COUNT(*), MIN(recorded_at_ms), MAX(recorded_at_ms) FROM passive_spend_ledger WHERE owner_user_id=$1",
            )
            .bind(owner)
            .fetch_one(&db.pool)
            .await?
        );
        if total_rows == 0 {
            return Ok(PassiveSpendAggregate {
                buckets: Vec::new(),
                total_rows: 0,
                truncated: false,
                earliest_recorded_at_ms: None,
                latest_recorded_at_ms: None,
            });
        }
        let limit = i64::try_from(PASSIVE_SPEND_AGGREGATE_LIMIT + 1)?;
        let rows: Vec<AggRow> = read_backend!(
            self,
            db,
            sql::query_as(
                "SELECT account_id, entitlement_id, provider_key, model_id, agent_id, downstream_host, billing_mode, charge_kind, cost_provenance, COUNT(*), CAST(COALESCE(SUM(CASE WHEN cost_provenance IN ('reported','estimated') THEN COALESCE(cost_usd_micros, 0) ELSE 0 END), 0) AS BIGINT), MIN(recorded_at_ms), MAX(recorded_at_ms) FROM passive_spend_ledger WHERE owner_user_id=$1 GROUP BY account_id, entitlement_id, provider_key, model_id, agent_id, downstream_host, billing_mode, charge_kind, cost_provenance ORDER BY MAX(recorded_at_ms) DESC, account_id ASC LIMIT $2",
            )
            .bind(owner)
            .bind(limit)
            .fetch_all(&db.pool)
            .await?
        );
        let truncated = rows.len() > PASSIVE_SPEND_AGGREGATE_LIMIT;
        let buckets = rows
            .into_iter()
            .take(PASSIVE_SPEND_AGGREGATE_LIMIT)
            .map(
                |(
                    account_id,
                    entitlement_id,
                    provider_key,
                    model_id,
                    agent_id,
                    downstream_host,
                    billing_mode,
                    charge_kind,
                    cost_provenance,
                    row_count,
                    sum_cost_micros,
                    earliest_recorded_at_ms,
                    latest_recorded_at_ms,
                )| PassiveSpendAggregateBucket {
                    account_id,
                    entitlement_id,
                    provider_key,
                    model_id,
                    agent_id,
                    downstream_host,
                    billing_mode,
                    charge_kind,
                    cost_provenance,
                    row_count,
                    total_cost_usd_micros: match cost_provenance {
                        CostProvenance::Unknown => None,
                        CostProvenance::Reported | CostProvenance::Estimated => {
                            Some(sum_cost_micros)
                        }
                    },
                    earliest_recorded_at_ms,
                    latest_recorded_at_ms,
                },
            )
            .collect();
        Ok(PassiveSpendAggregate {
            buckets,
            total_rows,
            truncated,
            earliest_recorded_at_ms: earliest,
            latest_recorded_at_ms: latest,
        })
    }
}
