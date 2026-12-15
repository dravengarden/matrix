//! Extensions to owner-scoped Model Supply storage:
//! - Offering-embedded `ServingHostPin` persistence (zero new migrations)
//! - Durable Entitlement ID resolution (`provider_accounts` + `entitlements`)
//! - Owner-scoped Custom Endpoint portable Account + Entitlement provisioning
//! - Deterministic `operation_id` idempotency for specialized tool grants
//! - Full-ledger SQL passive spend aggregation

use super::{
    BillingMode, Card, ChargeKind, CostProvenance, Evidence, Facet, Lineage, NewToolGrant,
    PassiveSpendRecord, Pin, Protocol, SpecializedToolGrant, StorageBackend, Store, Task,
    valid_text,
};
use crate::model::short_id::{self, TIER_L, TIER_M, is_prefixed_crockford, mint_m};
use crate::provider_account::ProviderAccountId;
use crate::store::observed_sql as sql;
use crate::store::provider_accounts::{Account, Registry};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const PASSIVE_SPEND_AGGREGATE_LIMIT: usize = 2000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServingHostPin {
    #[serde(default)]
    pub pinned_hosts: Vec<String>,
    #[serde(default)]
    pub allow_fallbacks: bool,
    #[serde(default)]
    pub require_zdr: bool,
    #[serde(default)]
    pub data_collection_deny: bool,
}

impl ServingHostPin {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.pinned_hosts.is_empty() && !self.require_zdr && !self.data_collection_deny
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum CardWire {
    Provider {
        provider_key: String,
        descriptor_digest: String,
        label: String,
        endpoint: String,
    },
    Model {
        canonical_id: String,
        maker: String,
        lineage: Lineage,
    },
    Offering {
        provider: Pin,
        model: Pin,
        remote_id: String,
        endpoint: String,
        protocol: Protocol,
        pricing_revision: i64,
        context_window: u32,
        data_policy: String,
        capabilities: BTreeMap<String, Evidence>,
        task: Task,
        #[serde(default)]
        serving_hosts: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        serving_host_pin: Option<ServingHostPin>,
    },
}

impl CardWire {
    pub(super) fn into_parts(self) -> (Card, Option<ServingHostPin>) {
        match self {
            Self::Provider {
                provider_key,
                descriptor_digest,
                label,
                endpoint,
            } => (
                Card::Provider {
                    provider_key,
                    descriptor_digest,
                    label,
                    endpoint,
                },
                None,
            ),
            Self::Model {
                canonical_id,
                maker,
                lineage,
            } => (
                Card::Model {
                    canonical_id,
                    maker,
                    lineage,
                },
                None,
            ),
            Self::Offering {
                provider,
                model,
                remote_id,
                endpoint,
                protocol,
                pricing_revision,
                context_window,
                data_policy,
                capabilities,
                task,
                serving_hosts,
                serving_host_pin,
            } => (
                Card::Offering {
                    provider,
                    model,
                    remote_id,
                    endpoint,
                    protocol,
                    pricing_revision,
                    context_window,
                    data_policy,
                    capabilities,
                    task,
                    serving_hosts,
                },
                serving_host_pin,
            ),
        }
    }

    pub(super) fn from_offering(card: &Card, pin: Option<ServingHostPin>) -> Result<Self> {
        let Card::Offering {
            provider,
            model,
            remote_id,
            endpoint,
            protocol,
            pricing_revision,
            context_window,
            data_policy,
            capabilities,
            task,
            serving_hosts,
        } = card
        else {
            bail!("expected offering card");
        };
        Ok(Self::Offering {
            provider: provider.clone(),
            model: model.clone(),
            remote_id: remote_id.clone(),
            endpoint: endpoint.clone(),
            protocol: *protocol,
            pricing_revision: *pricing_revision,
            context_window: *context_window,
            data_policy: data_policy.clone(),
            capabilities: capabilities.clone(),
            task: *task,
            serving_hosts: serving_hosts.clone(),
            serving_host_pin: pin,
        })
    }
}

pub(super) fn parse_offering_payload(raw: &str) -> Result<(Card, Option<ServingHostPin>)> {
    let wire: CardWire = serde_json::from_str(raw)?;
    let (card, pin) = wire.into_parts();
    ensure!(
        card.validate()?.table() == Facet::Offering.table(),
        "wrong catalog kind"
    );
    Ok((card, pin))
}

pub(super) fn validate_pin_against_offering(card: &Card, pin: &ServingHostPin) -> Result<()> {
    let Card::Offering {
        data_policy,
        serving_hosts,
        ..
    } = card
    else {
        bail!("expected offering card");
    };
    let mut seen = BTreeSet::new();
    ensure!(pin.pinned_hosts.len() <= 64, "too many pinned hosts");
    if !pin.pinned_hosts.is_empty() {
        ensure!(!pin.allow_fallbacks, "serving_host_pin_relaxation_refused");
        for host in &pin.pinned_hosts {
            ensure!(
                !host.is_empty()
                    && host.len() <= 64
                    && host.bytes().all(|b| {
                        b.is_ascii_lowercase()
                            || b.is_ascii_digit()
                            || matches!(b, b'-' | b'_' | b'.')
                    })
                    && seen.insert(host.as_str())
                    && serving_hosts.iter().any(|h| h == host),
                "unenforceable_serving_host_pin"
            );
        }
    }
    if pin.require_zdr {
        ensure!(data_policy == "zdr", "unenforceable_zdr_pin");
        ensure!(!pin.allow_fallbacks, "zdr_pin_relaxation_refused");
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnsuredCustomAccount {
    pub account_id: String,
    pub entitlement_id: String,
    pub created: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PassiveSpendAggregateBucket {
    pub account_id: String,
    pub entitlement_id: Option<String>,
    pub provider_key: Option<String>,
    pub model_id: Option<String>,
    pub agent_id: Option<String>,
    pub downstream_host: Option<String>,
    pub billing_mode: BillingMode,
    pub charge_kind: ChargeKind,
    pub cost_provenance: CostProvenance,
    pub row_count: i64,
    pub total_cost_usd_micros: Option<i64>,
    pub earliest_recorded_at_ms: i64,
    pub latest_recorded_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PassiveSpendAggregate {
    pub buckets: Vec<PassiveSpendAggregateBucket>,
    pub total_rows: i64,
    pub truncated: bool,
    pub earliest_recorded_at_ms: Option<i64>,
    pub latest_recorded_at_ms: Option<i64>,
}

macro_rules! read_backend {
    ($s:expr, $db:ident, $body:expr) => {
        match &$s.backend {
            StorageBackend::Postgres($db) => $body,
            StorageBackend::Sqlite($db) => $body,
        }
    };
}

macro_rules! write_backend {
    ($s:expr, $tx:ident, $origin:literal, $body:block) => {
        match &$s.backend {
            StorageBackend::Postgres(db) => {
                let mut $tx = sql::begin(&db.pool).await?;
                $body
                sql::commit($tx).await?;
            }
            StorageBackend::Sqlite(db) => {
                let mut $tx = sql::immediate(&db.pool, $origin).await?;
                $body
                sql::commit($tx).await?;
            }
        }
    };
}

fn deterministic_custom_account_id_attempt(
    owner: &str,
    provider_key: &str,
    attempt: u32,
) -> Result<ProviderAccountId> {
    let mut hasher = Sha256::new();
    hasher.update(b"matrix:supply:custom-endpoint-account:v1\0");
    hasher.update(owner.as_bytes());
    hasher.update(b"\0");
    hasher.update(provider_key.as_bytes());
    if attempt > 0 {
        hasher.update(b"\0");
        hasher.update(attempt.to_string().as_bytes());
    }
    let digest = hasher.finalize();
    let mut b = [0u8; 16];
    b.copy_from_slice(&digest[..16]);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let raw = format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0],
        b[1],
        b[2],
        b[3],
        b[4],
        b[5],
        b[6],
        b[7],
        b[8],
        b[9],
        b[10],
        b[11],
        b[12],
        b[13],
        b[14],
        b[15]
    );
    Ok(serde_json::from_value(serde_json::Value::String(raw))?)
}

fn deterministic_grant_id(owner: &str, operation_id: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"matrix:supply:tool-grant-op:v1\0");
    hasher.update(owner.as_bytes());
    hasher.update(b"\0");
    hasher.update(operation_id.as_bytes());
    let digest = hasher.finalize();
    short_id::mint_deterministic("stg", &digest, TIER_L)
}

fn append_new_custom_account(
    registry: &mut Registry,
    owner: &str,
    provider_key: &str,
    label: &str,
) -> Result<(String, i64, String)> {
    let mut chosen = None;
    for attempt in 0..128_u32 {
        let candidate = deterministic_custom_account_id_attempt(owner, provider_key, attempt)?;
        match registry.accounts.iter().find(|a| a.id == candidate) {
            None => {
                chosen = Some(candidate);
                break;
            }
            Some(existing) if existing.revoking => {}
            Some(_) => bail!("account_unavailable"),
        }
    }
    let candidate_id = chosen.context("account_unavailable")?;
    let account_id_str = candidate_id.as_str().to_owned();
    let next_rev = registry
        .revision
        .checked_add(1)
        .context("revision overflow")?;
    registry.revision = next_rev;
    registry.accounts.push(Account {
        id: candidate_id,
        provider_id: "matrix-pi".to_owned(),
        label: label.to_owned(),
        enabled: true,
        revoking: false,
        identity_fingerprint: None,
        admission_revision: Some(next_rev),
        browser_enabled: false,
        portable_credentials: true,
    });
    Ok((account_id_str, next_rev, serde_json::to_string(registry)?))
}

fn has_disabled_non_revoking_account(registry: &Registry, matching_ids: &[String]) -> bool {
    matching_ids.iter().any(|id| {
        registry.accounts.iter().any(|a| {
            a.id.as_str() == id && a.provider_id == "matrix-pi" && !a.enabled && !a.revoking
        })
    })
}

fn find_reusable_custom_account<'a>(
    registry: &'a Registry,
    matching_ids: &[String],
) -> Option<&'a Account> {
    matching_ids.iter().find_map(|id| {
        registry.accounts.iter().find(|a| {
            a.id.as_str() == id
                && a.provider_id == "matrix-pi"
                && a.available()
                && a.portable_credentials
        })
    })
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
        bail!("invalid offering");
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

macro_rules! ensure_account_entitlement_tx {
    ($tx:expr, $owner:expr, $account_id:expr, $provider_key:expr, $label:expr) => {{
        sql::query(
            "INSERT INTO provider_accounts(owner_user_id,account_id) VALUES($1,$2) ON CONFLICT DO NOTHING",
        )
        .bind($owner)
        .bind($account_id)
        .execute(&mut *$tx)
        .await?;
        let existing_ent: Option<String> = sql::query_scalar(
            "SELECT entitlement_id FROM provider_accounts WHERE owner_user_id=$1 AND account_id=$2",
        )
        .bind($owner)
        .bind($account_id)
        .fetch_optional(&mut *$tx)
        .await?
        .flatten();
        if let Some(ent) = existing_ent {
            ent
        } else {
            let identity_id = loop {
                let existing: Option<(String, bool)> = sql::query_as(
                    "SELECT identity_id, vendor=$3 FROM identities WHERE owner_user_id=$1 AND source_account_id=$2",
                )
                .bind($owner)
                .bind($account_id)
                .bind($provider_key)
                .fetch_optional(&mut *$tx)
                .await?;
                if let Some((idn, ok)) = existing {
                    ensure!(ok && is_prefixed_crockford(&idn, "idn", TIER_M), "inconsistent account identity");
                    break idn;
                }
                let idn = mint_m("idn");
                if sql::query(
                    "INSERT INTO identities(owner_user_id,identity_id,vendor,handle,display_label,source_account_id,revision) VALUES($1,$2,$3,$4,$4,$5,1) ON CONFLICT DO NOTHING",
                )
                .bind($owner)
                .bind(&idn)
                .bind($provider_key)
                .bind($label)
                .bind($account_id)
                .execute(&mut *$tx)
                .await?
                .rows_affected()
                    == 1
                {
                    break idn;
                }
            };
            let entitlement_id = loop {
                let existing: Option<(String, bool)> = sql::query_as(
                    "SELECT entitlement_id, (vendor=$3 AND identity_id=$4 AND kind='api_key') FROM entitlements WHERE owner_user_id=$1 AND source_account_id=$2",
                )
                .bind($owner)
                .bind($account_id)
                .bind($provider_key)
                .bind(&identity_id)
                .fetch_optional(&mut *$tx)
                .await?;
                if let Some((ent, ok)) = existing {
                    ensure!(ok && is_prefixed_crockford(&ent, "ent", TIER_M), "inconsistent account entitlement");
                    break ent;
                }
                let ent = mint_m("ent");
                if sql::query(
                    "INSERT INTO entitlements(owner_user_id,entitlement_id,identity_id,vendor,kind,source_account_id,revision) VALUES($1,$2,$3,$4,'api_key',$5,1) ON CONFLICT DO NOTHING",
                )
                .bind($owner)
                .bind(&ent)
                .bind(&identity_id)
                .bind($provider_key)
                .bind($account_id)
                .execute(&mut *$tx)
                .await?
                .rows_affected()
                    == 1
                {
                    break ent;
                }
            };
            let qpl_exists: Option<String> = sql::query_scalar(
                "SELECT quota_pool_id FROM quota_pools WHERE owner_user_id=$1 AND entitlement_id=$2 AND meter_kind='unknown'",
            )
            .bind($owner)
            .bind(&entitlement_id)
            .fetch_optional(&mut *$tx)
            .await?;
            if qpl_exists.is_none() {
                let qpl = mint_m("qpl");
                sql::query(
                    "INSERT INTO quota_pools(owner_user_id,quota_pool_id,entitlement_id,meter_kind,revision) VALUES($1,$2,$3,'unknown',1) ON CONFLICT DO NOTHING",
                )
                .bind($owner)
                .bind(&qpl)
                .bind(&entitlement_id)
                .execute(&mut *$tx)
                .await?;
            }
            sql::query(
                "UPDATE provider_accounts SET entitlement_id=$3 WHERE owner_user_id=$1 AND account_id=$2 AND entitlement_id IS NULL",
            )
            .bind($owner)
            .bind($account_id)
            .bind(&entitlement_id)
            .execute(&mut *$tx)
            .await?;
            entitlement_id
        }
    }};
}

impl Store {
    pub async fn supply_offering_revision_with_pin(
        &self,
        owner: &str,
        pin: &Pin,
    ) -> Result<(Card, Option<ServingHostPin>)> {
        let raw: String = read_backend!(
            self,
            db,
            sql::query_scalar(
                "SELECT payload FROM offerings WHERE owner_user_id=$1 AND id=$2 AND revision=$3",
            )
            .bind(owner)
            .bind(&pin.id)
            .bind(pin.revision)
            .fetch_one(&db.pool)
            .await?
        );
        parse_offering_payload(&raw)
    }

    /// Return the latest `(revision, card, serving_host_pin)` for an owner's Offering.
    pub async fn latest_offering_revision_with_pin(
        &self,
        owner: &str,
        offering_id: &str,
    ) -> Result<(i64, Card, Option<ServingHostPin>)> {
        let (revision, raw): (i64, String) = read_backend!(
            self,
            db,
            sql::query_as(
                "SELECT revision, payload FROM offerings WHERE owner_user_id=$1 AND id=$2 ORDER BY revision DESC LIMIT 1",
            )
            .bind(owner)
            .bind(offering_id)
            .fetch_one(&db.pool)
            .await?
        );
        let (card, pin) = parse_offering_payload(&raw)?;
        Ok((revision, card, pin))
    }

    pub async fn append_offering_with_pin(
        &self,
        owner: &str,
        expected: Option<&Pin>,
        card: &Card,
        pin: Option<&ServingHostPin>,
    ) -> Result<Pin> {
        ensure!(
            card.validate()?.table() == Facet::Offering.table(),
            "expected offering card"
        );
        ensure!(!owner.is_empty(), "missing owner");
        let normalized_pin = pin.filter(|p| !p.is_empty()).cloned();
        if let Some(p) = &normalized_pin {
            validate_pin_against_offering(card, p)?;
        }
        let Card::Offering {
            provider, model, ..
        } = card
        else {
            bail!("expected offering card");
        };
        let (id, prior) = match expected {
            Some(p) => {
                ensure!(p.revision > 0, "invalid head");
                (p.id.clone(), p.revision)
            }
            None => (short_id::mint_m(Facet::Offering.prefix()), 0),
        };
        let revision = prior.checked_add(1).context("revision overflow")?;
        let payload = serde_json::to_string(&CardWire::from_offering(card, normalized_pin)?)?;
        write_backend!(self, tx, "supply::append_offering_with_pin", {
            let current: i64 = sql::query_scalar(
                "SELECT COALESCE(MAX(revision),0) FROM offerings WHERE owner_user_id=$1 AND id=$2",
            )
            .bind(owner)
            .bind(&id)
            .fetch_one(&mut *tx)
            .await?;
            ensure!(current == prior, "catalog conflict");
            sql::query("INSERT INTO offerings VALUES($1,$2,$3,$4,$5,$6,$7,$8)")
                .bind(owner)
                .bind(&id)
                .bind(revision)
                .bind(&provider.id)
                .bind(provider.revision)
                .bind(&model.id)
                .bind(model.revision)
                .bind(&payload)
                .execute(&mut *tx)
                .await?;
        });
        Ok(Pin { id, revision })
    }

    pub async fn page_offerings_with_pins(
        &self,
        owner: &str,
        provider_id: Option<&str>,
        task_filter: Option<Task>,
        after: &str,
        limit: u16,
    ) -> Result<Vec<(Pin, Card, Option<ServingHostPin>)>> {
        ensure!((1..=100).contains(&limit), "page size");
        let mut cursor = after.to_owned();
        let mut out = Vec::new();
        let target = usize::from(limit);
        let q = "SELECT id,revision,payload FROM offerings c WHERE owner_user_id=$1 AND ($2 IS NULL OR provider_id=$2) AND id>$3 AND revision=(SELECT MAX(revision) FROM offerings h WHERE h.owner_user_id=c.owner_user_id AND h.id=c.id) AND NOT EXISTS (SELECT 1 FROM custom_endpoints ce JOIN providers p ON p.owner_user_id=c.owner_user_id AND p.id=c.provider_id AND p.revision=c.provider_revision WHERE ce.owner_user_id=c.owner_user_id AND ce.provider_key=p.provider_key AND c.provider_revision < (SELECT MAX(p2.revision) FROM providers p2 WHERE p2.owner_user_id=c.owner_user_id AND p2.id=c.provider_id)) ORDER BY id LIMIT $4";
        while out.len() < target {
            let batch: Vec<(String, i64, String)> = read_backend!(
                self,
                db,
                sql::query_as(q)
                    .bind(owner)
                    .bind(provider_id)
                    .bind(&cursor)
                    .bind(100_i64)
                    .fetch_all(&db.pool)
                    .await?
            );
            if batch.is_empty() {
                break;
            }
            for (id, revision, payload) in batch {
                cursor.clone_from(&id);
                let (card, pin) = parse_offering_payload(&payload)?;
                if let Some(expected_task) = task_filter {
                    let Card::Offering { task, .. } = &card else {
                        bail!("invalid offering row");
                    };
                    if *task != expected_task {
                        continue;
                    }
                }
                out.push((Pin { id, revision }, card, pin));
                if out.len() == target {
                    break;
                }
            }
        }
        Ok(out)
    }

    /// Resolve the real durable Entitlement ID bound to `(owner, account_id)`.
    pub async fn account_entitlement_id(
        &self,
        owner: &str,
        account_id: &str,
    ) -> Result<Option<String>> {
        ensure!(
            valid_text(owner) && valid_text(account_id),
            "invalid owner or account_id"
        );
        Ok(read_backend!(
            self,
            db,
            sql::query_scalar(
                "SELECT p.entitlement_id FROM provider_accounts p JOIN entitlements e ON e.owner_user_id=p.owner_user_id AND e.entitlement_id=p.entitlement_id WHERE p.owner_user_id=$1 AND p.account_id=$2 AND p.entitlement_id IS NOT NULL",
            )
            .bind(owner)
            .bind(account_id)
            .fetch_optional(&db.pool)
            .await?
        ))
    }

    /// Resolve all real durable Entitlement IDs for `owner`, keyed by `account_id`.
    pub async fn account_entitlement_ids(&self, owner: &str) -> Result<BTreeMap<String, String>> {
        ensure!(valid_text(owner), "invalid owner");
        let rows: Vec<(String, String)> = read_backend!(
            self,
            db,
            sql::query_as(
                "SELECT p.account_id, p.entitlement_id FROM provider_accounts p JOIN entitlements e ON e.owner_user_id=p.owner_user_id AND e.entitlement_id=p.entitlement_id WHERE p.owner_user_id=$1 AND p.entitlement_id IS NOT NULL ORDER BY p.account_id",
            )
            .bind(owner)
            .fetch_all(&db.pool)
            .await?
        );
        Ok(rows.into_iter().collect())
    }

    /// Verify an explicitly requested owner Account or atomically provision an
    /// owner-scoped `matrix-pi` portable Account + `account_metadata` + durable
    /// `entitlement` for a Tier 3 Custom Endpoint before any vault write.
    pub async fn ensure_custom_endpoint_account(
        &self,
        owner: &str,
        provider_key: &str,
        label: &str,
        explicit_account_id: Option<&str>,
    ) -> Result<EnsuredCustomAccount> {
        ensure!(
            valid_text(owner) && valid_text(provider_key) && valid_text(label),
            "invalid custom endpoint account parameters"
        );
        if let Some(requested_id) = explicit_account_id {
            return self
                .verify_explicit_custom_account(owner, provider_key, requested_id)
                .await;
        }
        self.provision_or_reuse_custom_account(owner, provider_key, label)
            .await
    }

    async fn verify_explicit_custom_account(
        &self,
        owner: &str,
        provider_key: &str,
        requested_id: &str,
    ) -> Result<EnsuredCustomAccount> {
        let is_pg = matches!(&self.backend, StorageBackend::Postgres(_));
        let lock_sql = if is_pg {
            "SELECT revision,value FROM provider_account_registries WHERE owner_user_id=$1 FOR UPDATE"
        } else {
            "SELECT revision,value FROM provider_account_registries WHERE owner_user_id=$1"
        };
        let ensured;
        write_backend!(self, tx, "supply::verify_explicit_custom_account", {
            let row: Option<(i64, String)> = sql::query_as(lock_sql)
                .bind(owner)
                .fetch_optional(&mut *tx)
                .await?;
            let Some((_, raw)) = row else {
                bail!("account_unavailable");
            };
            let registry: Registry = serde_json::from_str(&raw)?;
            let Some(acct) = registry.accounts.iter().find(|a| {
                a.id.as_str() == requested_id
                    && a.provider_id == "matrix-pi"
                    && a.available()
                    && a.portable_credentials
            }) else {
                bail!("account_unavailable");
            };
            let meta_ok: Option<(String, String, String, String, String)> = sql::query_as(
                "SELECT vendor,kind,credential_schema,custody,credential_lifecycle FROM account_metadata WHERE owner_user_id=$1 AND account_id=$2",
            )
            .bind(owner)
            .bind(requested_id)
            .fetch_optional(&mut *tx)
            .await?;
            let Some((vendor, kind, schema, custody, lifecycle)) = meta_ok else {
                bail!("account_provider_mismatch");
            };
            ensure!(
                vendor == provider_key
                    && kind == "api_key"
                    && schema == "ordinary-api-key-v1"
                    && custody == "portable"
                    && lifecycle == "ready",
                "account_provider_mismatch"
            );
            let entitlement_id =
                ensure_account_entitlement_tx!(tx, owner, requested_id, provider_key, &acct.label);
            ensured = EnsuredCustomAccount {
                account_id: requested_id.to_owned(),
                entitlement_id,
                created: false,
            };
        });
        Ok(ensured)
    }

    async fn provision_or_reuse_custom_account(
        &self,
        owner: &str,
        provider_key: &str,
        label: &str,
    ) -> Result<EnsuredCustomAccount> {
        let is_pg = matches!(&self.backend, StorageBackend::Postgres(_));
        let lock_sql = if is_pg {
            "SELECT revision,value FROM provider_account_registries WHERE owner_user_id=$1 FOR UPDATE"
        } else {
            "SELECT revision,value FROM provider_account_registries WHERE owner_user_id=$1"
        };
        let ensured;
        write_backend!(self, tx, "supply::provision_or_reuse_custom_account", {
            let row: Option<(i64, String)> = sql::query_as(lock_sql)
                .bind(owner)
                .fetch_optional(&mut *tx)
                .await?;
            let (mut registry, registry_existed) = match row {
                Some((_, raw)) => (serde_json::from_str::<Registry>(&raw)?, true),
                None => (Registry::default(), false),
            };
            let matching_ids: Vec<String> = sql::query_scalar(
                "SELECT account_id FROM account_metadata WHERE owner_user_id=$1 AND vendor=$2 AND kind='api_key' AND credential_schema='ordinary-api-key-v1' AND custody='portable' AND credential_lifecycle='ready' ORDER BY account_id",
            )
            .bind(owner)
            .bind(provider_key)
            .fetch_all(&mut *tx)
            .await?;
            if let Some(existing) = find_reusable_custom_account(&registry, &matching_ids) {
                let existing_id = existing.id.as_str().to_owned();
                let existing_label = existing.label.clone();
                let entitlement_id = ensure_account_entitlement_tx!(
                    tx,
                    owner,
                    &existing_id,
                    provider_key,
                    &existing_label
                );
                ensured = EnsuredCustomAccount {
                    account_id: existing_id,
                    entitlement_id,
                    created: false,
                };
            } else {
                ensure!(
                    !has_disabled_non_revoking_account(&registry, &matching_ids),
                    "account_unavailable"
                );
                let (account_id_str, next_rev, serialized) =
                    append_new_custom_account(&mut registry, owner, provider_key, label)?;
                if registry_existed {
                    sql::query(
                        "UPDATE provider_account_registries SET revision=$2, value=$3 WHERE owner_user_id=$1",
                    )
                    .bind(owner)
                    .bind(next_rev)
                    .bind(&serialized)
                    .execute(&mut *tx)
                    .await?;
                } else {
                    sql::query(
                        "INSERT INTO provider_account_registries(owner_user_id,revision,value) VALUES($1,$2,$3)",
                    )
                    .bind(owner)
                    .bind(next_rev)
                    .bind(&serialized)
                    .execute(&mut *tx)
                    .await?;
                }
                sql::query(
                    "INSERT INTO account_metadata(owner_user_id,account_id,vendor,kind,credential_schema,custody,credential_lifecycle,identity_version,identity_scope,fingerprint,agent_initiated_use) VALUES($1,$2,$3,'api_key','ordinary-api-key-v1','portable','ready',1,'matrix-pi',NULL,NULL)",
                )
                .bind(owner)
                .bind(&account_id_str)
                .bind(provider_key)
                .execute(&mut *tx)
                .await?;
                let entitlement_id =
                    ensure_account_entitlement_tx!(tx, owner, &account_id_str, provider_key, label);
                ensured = EnsuredCustomAccount {
                    account_id: account_id_str,
                    entitlement_id,
                    created: true,
                };
            }
        });
        Ok(ensured)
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
            "SELECT {} FROM specialized_tool_grants WHERE owner_user_id=$1 AND grant_id=$2",
            super::GRANT_COLS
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
