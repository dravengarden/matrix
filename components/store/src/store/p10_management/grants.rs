//! Scoped Account Grant persistence (`p10_account_grants`, `req-v2a106`).

use super::types::{
    NewP10AccountGrant, P10AccountGrantLimits, P10AccountGrantRecord, P10AccountGrantScope,
    P10GranteeGrantView, valid_id, validate_grant_input, validate_stored_grant_authority,
};
use crate::store::provider_accounts::identities::rows;
use crate::store::provider_accounts::registry_rows::RegistryRows as _;
use crate::store::{StorageBackend, Store, observed_sql as sql};
use anyhow::{Context as _, Result, ensure};

const GRANT_COLS: &str = "owner_user_id,grant_id,grantee_principal,account_id,credential_id,\
    entitlement_id,credential_schema,allowed_tasks_json,allowed_agents_json,\
    allowed_offerings_json,scope_json,limits_json,expires_at_ms,revoked_at_ms,\
    revision,created_at_ms,updated_at_ms";

#[derive(sqlx::FromRow)]
struct GrantRow {
    owner_user_id: String,
    grant_id: String,
    grantee_principal: String,
    account_id: String,
    credential_id: String,
    entitlement_id: String,
    credential_schema: String,
    allowed_tasks_json: String,
    allowed_agents_json: String,
    allowed_offerings_json: String,
    scope_json: String,
    limits_json: String,
    expires_at_ms: i64,
    revoked_at_ms: Option<i64>,
    revision: i64,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl GrantRow {
    fn into_record(self) -> Result<P10AccountGrantRecord> {
        Ok(P10AccountGrantRecord {
            owner_user_id: self.owner_user_id,
            grant_id: self.grant_id,
            grantee_principal: self.grantee_principal,
            account_id: self.account_id,
            credential_id: self.credential_id,
            entitlement_id: self.entitlement_id,
            credential_schema: self.credential_schema,
            allowed_tasks: serde_json::from_str(&self.allowed_tasks_json)?,
            allowed_agents: serde_json::from_str(&self.allowed_agents_json)?,
            allowed_offerings: serde_json::from_str(&self.allowed_offerings_json)?,
            scope: serde_json::from_str::<P10AccountGrantScope>(&self.scope_json)?,
            limits: serde_json::from_str::<P10AccountGrantLimits>(&self.limits_json)?,
            expires_at_ms: self.expires_at_ms,
            revoked_at_ms: self.revoked_at_ms,
            revision: self.revision,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        })
    }
}

macro_rules! read_backend {
    ($store:expr, $db:ident, $body:expr) => {
        match &$store.backend {
            StorageBackend::Postgres($db) => $body,
            StorageBackend::Sqlite($db) => $body,
        }
    };
}

macro_rules! write_backend {
    ($store:expr, $label:literal, $tx:ident, $is_pg:ident, $body:block) => {
        match &$store.backend {
            StorageBackend::Postgres(db) => {
                let mut $tx = sql::begin(&db.pool).await?;
                sql::query("SET LOCAL synchronous_commit = on")
                    .execute(&mut *$tx)
                    .await
                    .context("SET LOCAL synchronous_commit = on")?;
                let $is_pg = true;
                let out = { $body };
                sql::commit($tx).await?;
                out
            }
            StorageBackend::Sqlite(db) => {
                let mut $tx = sql::immediate(&db.pool, $label).await?;
                let $is_pg = false;
                let out = { $body };
                sql::commit($tx).await?;
                out
            }
        }
    };
}

#[derive(sqlx::FromRow)]
struct AuthoritativeAccountMeta {
    vendor: String,
    kind: String,
    credential_schema: String,
    custody: String,
    credential_lifecycle: String,
    identity_scope: String,
}

#[derive(sqlx::FromRow)]
struct AuthoritativeEntitlement {
    entitlement_id: String,
    vendor: String,
    kind: String,
    source_account_id: String,
}

fn verify_registry_account(registry_json: &str, account_id: &str) -> Result<String> {
    let reg: serde_json::Value =
        serde_json::from_str(registry_json).context("invalid_provider_account_registry")?;
    let accounts = reg
        .get("accounts")
        .and_then(serde_json::Value::as_array)
        .context("missing_registry_accounts")?;
    let entry = accounts
        .iter()
        .find(|a| a.get("id").and_then(serde_json::Value::as_str) == Some(account_id))
        .context("account_not_found_in_registry")?;
    let enabled = entry
        .get("enabled")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let revoking = entry
        .get("revoking")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    ensure!(enabled && !revoking, "account_disabled_or_revoking");
    let provider_id = entry
        .get("provider_id")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .context("account_missing_provider_id")?;
    Ok(provider_id.to_owned())
}

fn derive_stored_realm(vendor: &str, schema: &str) -> &'static str {
    let v = vendor.trim().to_ascii_lowercase();
    let s = schema.trim().to_ascii_lowercase();
    if v == "anthropic" || s.contains("anthropic") || s.contains("claude") {
        "anthropic"
    } else if s.contains("oauth")
        || s.contains("antigravity")
        || s.contains("ultra")
        || s.contains("subscription")
    {
        "restricted"
    } else {
        "ordinary"
    }
}

macro_rules! resolve_stored_grant_tx {
    ($tx:expr, $req:expr) => {{
        let registry_json = $tx
            .registry_row(&$req.owner_user_id)
            .await?
            .context("owner_account_registry_not_found")?
            .value;
        let registry_provider_id = verify_registry_account(&registry_json, &$req.account_id)?;

        let meta: AuthoritativeAccountMeta =
            rows::grant_metadata!(&mut *$tx, &$req.owner_user_id, &$req.account_id)
                .context("account_metadata_not_found")?;
        ensure!(meta.credential_lifecycle == "ready", "account_not_ready");
        ensure!(
            meta.kind == "api_key" && meta.custody == "portable",
            "account_not_shareable"
        );

        let ent: AuthoritativeEntitlement =
            rows::grant_entitlement!(&mut *$tx, &$req.owner_user_id, &$req.account_id)
                .context("account_entitlement_not_found")?;
        ensure!(
            ent.entitlement_id == $req.entitlement_id
                && ent.source_account_id == $req.account_id
                && ent.kind == "api_key"
                && ent.vendor.eq_ignore_ascii_case(&meta.vendor),
            "entitlement_mismatch"
        );

        let stored_runtime = if !meta.identity_scope.trim().is_empty() {
            meta.identity_scope.as_str()
        } else {
            registry_provider_id.as_str()
        };
        let stored_realm = derive_stored_realm(&meta.vendor, &meta.credential_schema);
        for offering_id in &$req.allowed_offerings {
            let provider_key: String = sql::query_scalar(
                "SELECT p.provider_key \
                 FROM offerings o \
                 JOIN providers p \
                   ON p.owner_user_id = o.owner_user_id \
                  AND p.id = o.provider_id \
                  AND p.revision = o.provider_revision \
                 WHERE o.owner_user_id=$1 AND o.id=$2 \
                 ORDER BY o.revision DESC LIMIT 1",
            )
            .bind(&$req.owner_user_id)
            .bind(offering_id)
            .fetch_optional(&mut *$tx)
            .await?
            .context("grant_offering_not_found")?;
            ensure!(
                provider_key.eq_ignore_ascii_case(&meta.vendor),
                "grant_offering_provider_mismatch"
            );
        }
        validate_stored_grant_authority(
            $req,
            &meta.credential_schema,
            &meta.vendor,
            stored_runtime,
            stored_realm,
        )?
    }};
}

impl Store {
    /// Issue a person-authorized, revocable non-owner Account Grant for an
    /// explicitly shareable credential schema (`req-v2a106`).
    ///
    /// Authoritative schema, vendor, runtime, and realm are derived strictly
    /// from the owner's stored `provider_account_registries`, `account_metadata`,
    /// `provider_accounts`, and `entitlements` inside the write transaction.
    pub async fn p10_issue_account_grant(
        &self,
        req: &NewP10AccountGrant,
    ) -> Result<P10AccountGrantRecord> {
        validate_grant_input(req)?;
        let grant_id = req
            .grant_id
            .clone()
            .unwrap_or_else(|| crate::model::short_id::mint_m("grt"));
        let tasks_json = serde_json::to_string(&req.allowed_tasks)?;
        let agents_json = serde_json::to_string(&req.allowed_agents)?;
        let offerings_json = serde_json::to_string(&req.allowed_offerings)?;
        let limits_json = serde_json::to_string(&req.limits)?;
        let row: GrantRow = write_backend!(self, "p10_management::issue_grant", tx, _is_pg, {
            let (derived_schema, derived_scope) = resolve_stored_grant_tx!(tx, req);
            let scope_json = serde_json::to_string(&derived_scope)?;
            sql::query(
                "INSERT INTO p10_account_grants \
                 (owner_user_id,grant_id,grantee_principal,account_id,credential_id,\
                  entitlement_id,credential_schema,allowed_tasks_json,allowed_agents_json,\
                  allowed_offerings_json,scope_json,limits_json,expires_at_ms,revoked_at_ms,\
                  revision,created_at_ms,updated_at_ms) \
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,NULL,1,$14,$14)",
            )
            .bind(&req.owner_user_id)
            .bind(&grant_id)
            .bind(&req.grantee_principal)
            .bind(&req.account_id)
            .bind(&req.credential_id)
            .bind(&req.entitlement_id)
            .bind(&derived_schema)
            .bind(&tasks_json)
            .bind(&agents_json)
            .bind(&offerings_json)
            .bind(&scope_json)
            .bind(&limits_json)
            .bind(req.expires_at_ms)
            .bind(req.now_ms)
            .execute(&mut *tx)
            .await
            .context("INSERT p10_account_grants")?;
            sql::query_as(&format!(
                "SELECT {GRANT_COLS} FROM p10_account_grants WHERE owner_user_id=$1 AND grant_id=$2"
            ))
            .bind(&req.owner_user_id)
            .bind(&grant_id)
            .fetch_one(&mut *tx)
            .await?
        });
        row.into_record()
    }

    /// Load one Account Grant strictly scoped to its owner.
    pub async fn p10_get_account_grant(
        &self,
        owner_user_id: &str,
        grant_id: &str,
    ) -> Result<Option<P10AccountGrantRecord>> {
        ensure!(
            valid_id(owner_user_id) && valid_id(grant_id),
            "invalid_grant_lookup"
        );
        let q = format!(
            "SELECT {GRANT_COLS} FROM p10_account_grants WHERE owner_user_id=$1 AND grant_id=$2"
        );
        let row: Option<GrantRow> = read_backend!(
            self,
            db,
            sql::query_as(&q)
                .bind(owner_user_id)
                .bind(grant_id)
                .fetch_optional(&db.pool)
                .await?
        );
        row.map(GrantRow::into_record).transpose()
    }

    /// List Account Grants issued by `owner_user_id`.
    pub async fn p10_list_owner_account_grants(
        &self,
        owner_user_id: &str,
        include_revoked: bool,
    ) -> Result<Vec<P10AccountGrantRecord>> {
        ensure!(valid_id(owner_user_id), "invalid_owner");
        let filter = if include_revoked {
            ""
        } else {
            " AND revoked_at_ms IS NULL"
        };
        let q = format!(
            "SELECT {GRANT_COLS} FROM p10_account_grants \
             WHERE owner_user_id=$1{filter} ORDER BY created_at_ms ASC, grant_id ASC"
        );
        let rows: Vec<GrantRow> = read_backend!(
            self,
            db,
            sql::query_as(&q)
                .bind(owner_user_id)
                .fetch_all(&db.pool)
                .await?
        );
        rows.into_iter().map(GrantRow::into_record).collect()
    }

    /// List active (non-revoked, non-expired) grants visible to `grantee_principal`.
    /// Returns strictly redacted views carrying no owner secrets, credential IDs,
    /// browsers, residency, Sessions, or owner metrics.
    pub async fn p10_list_grantee_active_grants(
        &self,
        grantee_principal: &str,
        now_ms: i64,
    ) -> Result<Vec<P10GranteeGrantView>> {
        let bindings = self
            .p10_list_grantee_active_grant_bindings(grantee_principal, now_ms)
            .await?;
        Ok(bindings.into_iter().map(|(_, _, view)| view).collect())
    }

    /// Server-internal helper returning `(owner_user_id, stored_vendor, P10GranteeGrantView)`
    /// for resolving granted Offering cards and re-verifying provider ownership
    /// without exposing `owner_user_id` to grantees.
    pub async fn p10_list_grantee_active_grant_bindings(
        &self,
        grantee_principal: &str,
        now_ms: i64,
    ) -> Result<Vec<(String, String, P10GranteeGrantView)>> {
        ensure!(
            valid_id(grantee_principal) && now_ms > 0,
            "invalid_grantee_lookup"
        );
        let q = format!(
            "SELECT {GRANT_COLS} FROM p10_account_grants
            WHERE grantee_principal=$1 AND revoked_at_ms IS NULL AND expires_at_ms > $2
            ORDER BY created_at_ms ASC, grant_id ASC"
        );
        let (grants, vendors) = read_backend!(self, db, {
            let mut tx = sql::begin(&db.pool).await?;
            let grants: Vec<GrantRow> = sql::query_as(&q)
                .bind(grantee_principal)
                .bind(now_ms)
                .fetch_all(&mut *tx)
                .await?;
            let keys: Vec<_> = grants
                .iter()
                .map(|g| (&g.owner_user_id, &g.account_id))
                .collect();
            let vendors = rows::ready_vendors!(tx, keys);
            sql::commit(tx).await?;
            (grants, vendors)
        });
        let mut out = Vec::with_capacity(grants.len());
        for grant in grants {
            let Some(vendor) =
                vendors.get(&(grant.owner_user_id.clone(), grant.account_id.clone()))
            else {
                continue;
            };
            let rec = grant.into_record()?;
            let view = P10GranteeGrantView::from(&rec);
            out.push((rec.owner_user_id, vendor.clone(), view));
        }
        Ok(out)
    }

    /// Server-internal lookup of `(provider_id, provider_revision) -> provider_key`
    /// for verifying granted Offering cards belong to the granted Account's provider.
    pub async fn p10_list_owner_provider_keys(
        &self,
        owner_user_id: &str,
    ) -> Result<std::collections::BTreeMap<(String, i64), String>> {
        ensure!(valid_id(owner_user_id), "invalid_owner");
        let rows: Vec<(String, i64, String)> = read_backend!(
            self,
            db,
            sql::query_as(
                "SELECT id, revision, provider_key FROM providers WHERE owner_user_id=$1"
            )
            .bind(owner_user_id)
            .fetch_all(&db.pool)
            .await?
        );
        Ok(rows
            .into_iter()
            .map(|(id, rev, key)| ((id, rev), key))
            .collect())
    }

    /// Revoke an owner-issued Account Grant with optional revision CAS check.
    /// Revoking an already-revoked grant is idempotent (unless `expected_revision` mismatches).
    pub async fn p10_revoke_account_grant(
        &self,
        owner_user_id: &str,
        grant_id: &str,
        expected_revision: Option<i64>,
        now_ms: i64,
    ) -> Result<P10AccountGrantRecord> {
        ensure!(
            valid_id(owner_user_id) && valid_id(grant_id) && now_ms > 0,
            "invalid_revoke_request"
        );
        let row: GrantRow = write_backend!(self, "p10_management::revoke_grant", tx, is_pg, {
            let lock = if is_pg { " FOR UPDATE" } else { "" };
            let existing: GrantRow = sql::query_as(&format!(
                "SELECT {GRANT_COLS} FROM p10_account_grants \
                 WHERE owner_user_id=$1 AND grant_id=$2{lock}"
            ))
            .bind(owner_user_id)
            .bind(grant_id)
            .fetch_optional(&mut *tx)
            .await?
            .context("grant_not_found")?;
            if let Some(exp) = expected_revision {
                ensure!(existing.revision == exp, "revision_conflict");
            }
            if existing.revoked_at_ms.is_none() {
                let next_rev = existing
                    .revision
                    .checked_add(1)
                    .context("revision_overflow")?;
                let updated_ms = now_ms.max(existing.created_at_ms);
                sql::query(
                    "UPDATE p10_account_grants SET revoked_at_ms=$3, updated_at_ms=$4, revision=$5 \
                     WHERE owner_user_id=$1 AND grant_id=$2",
                )
                .bind(owner_user_id)
                .bind(grant_id)
                .bind(now_ms)
                .bind(updated_ms)
                .bind(next_rev)
                .execute(&mut *tx)
                .await?;
            }
            sql::query_as(&format!(
                "SELECT {GRANT_COLS} FROM p10_account_grants WHERE owner_user_id=$1 AND grant_id=$2"
            ))
            .bind(owner_user_id)
            .bind(grant_id)
            .fetch_one(&mut *tx)
            .await?
        });
        row.into_record()
    }
}
