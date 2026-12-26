//! Read-only versioned store readers for P10-A shadow admission.
//!
//! Every query is strictly read-only, dual-backend (`PostgreSQL` and `SQLite`),
//! and scoped to an explicit `owner_user_id`. Session creation cohorts are read
//! directly from `sessions.required_policy_schema` and never fabricated as SQL
//! `NULL` through an outer join on `session_agents`.

use super::policy_profiles::{EffectivePolicy, Floor, Input, registry::Resource, snapshot::Scope};
use super::provider_accounts::Registry;
use super::supply::dispatch::Holds;
use super::supply::{Card, Evidence, Lineage, Pin, Protocol, Task};
use super::{StorageBackend, Store, observed_sql as sql};
use anyhow::{Context as _, Result, ensure};
use serde_json::Value;
use std::collections::BTreeMap;

/// Authoritative creation cohort read from `sessions.required_policy_schema`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionCohort {
    PreP7,
    P7SchemaV1,
    Unsupported(i64),
}

/// Active `session_agents` projection row for a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveSessionAgent {
    pub agent_no: i32,
    pub provider: String,
    pub provider_account_id: String,
    pub provider_version: String,
    pub provider_generation_digest: String,
    pub provider_auth_generation: Option<i64>,
    pub execution_binding: Option<Value>,
    pub agent_id: Option<String>,
    pub agent_revision: Option<i64>,
    pub backend_id: Option<String>,
    pub policy_digest: Option<String>,
    pub policy_snapshot: Option<String>,
}

/// Authoritative session row paired with its active agent projection and
/// pending-intent status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionShadowRecord {
    pub session_id: String,
    pub owner_user_id: String,
    pub cohort: SessionCohort,
    pub required_policy_schema: Option<i64>,
    pub machine_id: String,
    pub provider: String,
    pub provider_account_id: String,
    pub provider_version: String,
    pub provider_generation_digest: String,
    pub provider_auth_generation: Option<i64>,
    pub execution_binding: Option<Value>,
    pub incarnation: i64,
    pub pending_policy_intent: bool,
    pub active_agent: Option<ActiveSessionAgent>,
}

impl SessionShadowRecord {
    /// Construct the P7 recovery scope from the authoritative session row and
    /// active `session_agents` projection when all P7 scope fields are present.
    pub fn p7_scope(&self) -> Option<Scope> {
        let agent = self.active_agent.as_ref()?;
        Some(Scope {
            owner: self.owner_user_id.clone(),
            session: self.session_id.clone(),
            incarnation: self.incarnation,
            agent_no: agent.agent_no,
            agent: agent.agent_id.clone()?,
            revision: agent.agent_revision?,
            placement: self.machine_id.clone(),
        })
    }
}

/// Verified versioned row from `policy_profiles`, paired with its head's
/// archive flag (`MAX(revision)`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyProfileFloorRecord {
    pub owner_user_id: String,
    pub id: String,
    pub revision: i64,
    pub digest: String,
    pub archived: bool,
    pub head_archived: bool,
    pub policy: EffectivePolicy,
}

impl PolicyProfileFloorRecord {
    /// Convert this verified profile revision into a P7 [`Floor`].
    pub fn to_floor(&self, kind: Input) -> Result<Floor> {
        let revision = u64::try_from(self.revision).context("negative policy profile revision")?;
        ensure!(revision > 0, "policy profile revision must be positive");
        Ok(Floor {
            kind,
            id: self.id.clone(),
            revision,
            policy: self.policy.clone(),
        })
    }
}

/// Verified `agent_policy_profiles` binding joined to its exact `policy_profiles` revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentPolicyProfileRecord {
    pub profile: PolicyProfileFloorRecord,
    pub constraints: Option<EffectivePolicy>,
}

impl AgentPolicyProfileRecord {
    /// Convert this bound profile and any narrow constraints into a P7 [`Floor`].
    pub fn to_floor(&self) -> Result<Floor> {
        let mut floor = self.profile.to_floor(Input::Profile)?;
        if let Some(limits) = &self.constraints {
            floor.policy.restrict(limits);
        }
        Ok(floor)
    }
}

/// Read-only view of a single account inside `provider_account_registries`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountShadowRecord {
    pub owner_user_id: String,
    pub registry_revision: i64,
    pub expected_revision: i64,
    pub account_id: String,
    pub provider_id: String,
    pub enabled: bool,
    pub revoking: bool,
    pub portable_credentials: bool,
    pub admission_revision: Option<i64>,
}

impl AccountShadowRecord {
    /// Whether the current registry revision equals the exact requested revision.
    pub fn revision_matches(&self) -> bool {
        self.registry_revision == self.expected_revision
    }

    /// Whether this account is enabled, not revoking, and matches the exact
    /// requested registry revision.
    pub fn is_admissible_at_exact_revision(&self) -> bool {
        self.revision_matches() && self.enabled && !self.revoking
    }

    /// Whether the account's admission revision allows a binding captured at
    /// `expected_revision` under the current `registry_revision`.
    pub fn admits_binding(&self) -> bool {
        self.expected_revision >= 0
            && self.expected_revision <= self.registry_revision
            && self
                .admission_revision
                .map_or(self.expected_revision == self.registry_revision, |rev| {
                    rev >= 0 && rev <= self.expected_revision
                })
    }
}

/// Exact revision from `providers`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderShadowRecord {
    pub owner_user_id: String,
    pub pin: Pin,
    pub provider_key: String,
    pub descriptor_digest: String,
    pub label: String,
    pub endpoint: String,
}

/// Exact revision from `models`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelShadowRecord {
    pub owner_user_id: String,
    pub pin: Pin,
    pub canonical_id: String,
    pub maker: String,
    pub lineage: Lineage,
}

/// Exact revision from `offerings` joined with its pinned `providers` and `models` revisions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SupplyOfferingShadowRecord {
    pub owner_user_id: String,
    pub pin: Pin,
    pub provider: ProviderShadowRecord,
    pub model: ModelShadowRecord,
    pub remote_id: String,
    pub endpoint: String,
    pub protocol: Protocol,
    pub pricing_revision: i64,
    pub context_window: u32,
    pub data_policy: String,
    pub capabilities: BTreeMap<String, Evidence>,
    pub task: Task,
}

/// Exact row from `pi_dispatch_reservations` scoped by `(owner_user_id, operation_id)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PiDispatchReservationShadowRecord {
    pub owner_user_id: String,
    pub operation_id: String,
    pub recipient_digest: String,
    pub dispatch_digest: String,
}

/// Composite read-only query for capturing one owner's authoritative state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShadowReadQuery {
    pub owner_user_id: String,
    pub session_id: Option<String>,
    pub policy_profiles: Vec<(String, i64)>,
    pub agent_policy_pin: Option<(String, i64)>,
    pub account: Option<(String, i64)>,
    pub offering: Option<Pin>,
    pub pi_dispatch_operation_id: Option<String>,
}

/// Composite snapshot returned by [`Store::read_shadow_snapshot`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShadowStoreSnapshot {
    pub owner_user_id: String,
    pub requested_session_id: Option<String>,
    pub session: Option<SessionShadowRecord>,
    pub requested_policy_profiles: Vec<(String, i64)>,
    pub policy_profiles: Vec<PolicyProfileFloorRecord>,
    pub missing_policy_profiles: Vec<(String, i64)>,
    pub requested_agent_policy_pin: Option<(String, i64)>,
    pub agent_policy_profiles: Vec<AgentPolicyProfileRecord>,
    pub requested_account: Option<(String, i64)>,
    pub account: Option<AccountShadowRecord>,
    pub requested_offering: Option<Pin>,
    pub offering: Option<SupplyOfferingShadowRecord>,
    pub requested_pi_dispatch_operation_id: Option<String>,
    pub pi_dispatch_reservation: Option<PiDispatchReservationShadowRecord>,
}

#[derive(sqlx::FromRow)]
struct SessionRow {
    id: String,
    owner_user_id: Option<String>,
    required_policy_schema: Option<i64>,
    machine_id: String,
    provider: String,
    provider_account_id: String,
    provider_version: String,
    provider_generation_digest: String,
    provider_auth_generation: Option<i64>,
    execution_binding: Option<String>,
    created_at_ms: i64,
}

#[derive(sqlx::FromRow)]
struct ActiveAgentRow {
    agent_no: i32,
    provider: String,
    provider_account_id: String,
    provider_version: String,
    provider_generation_digest: String,
    provider_auth_generation: Option<i64>,
    execution_binding: Option<String>,
    agent_id: Option<String>,
    agent_revision: Option<i64>,
    backend_id: Option<String>,
    policy_digest: Option<String>,
    policy_snapshot: Option<String>,
}

#[derive(sqlx::FromRow)]
struct PolicyProfileRow {
    payload: String,
    digest: String,
    archived: bool,
    head_archived: bool,
}

#[derive(sqlx::FromRow)]
struct AgentPolicyProfileRow {
    resource_id: String,
    resource_revision: i64,
    constraints: Option<String>,
    payload: String,
    digest: String,
    archived: bool,
    head_archived: bool,
}

#[derive(sqlx::FromRow)]
struct OfferingJoinRow {
    offering_id: String,
    offering_revision: i64,
    offering_payload: String,
    provider_id: String,
    provider_revision: i64,
    provider_key: String,
    descriptor_digest: String,
    provider_payload: String,
    model_id: String,
    model_revision: i64,
    model_payload: String,
}

macro_rules! read_backend {
    ($store:expr, $db:ident, $body:expr) => {
        match &$store.backend {
            StorageBackend::Postgres($db) => $body,
            StorageBackend::Sqlite($db) => $body,
        }
    };
}

fn ensure_owner(owner: &str) -> Result<()> {
    ensure!(!owner.is_empty(), "missing owner_user_id");
    Ok(())
}

fn is_hex_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn parse_optional_json(raw: Option<String>, label: &str) -> Result<Option<Value>> {
    raw.map(|text| {
        serde_json::from_str::<Value>(&text).with_context(|| format!("invalid JSON in {label}"))
    })
    .transpose()
}

fn decode_policy_profile(
    owner: &str,
    id: &str,
    revision: i64,
    payload: &str,
    digest: String,
    archived: bool,
    head_archived: bool,
) -> Result<PolicyProfileFloorRecord> {
    ensure!(revision > 0, "policy profile revision must be positive");
    ensure!(is_hex_digest(&digest), "invalid policy profile digest");
    let (version, resource): (u8, Resource) =
        serde_json::from_str(payload).context("decoding policy_profiles payload")?;
    ensure!(
        version == 1 && resource.table().0 == "policy_profiles",
        "invalid policy_profiles resource payload"
    );
    let (expected_digest, expected_payload) = resource.payload()?;
    ensure!(
        expected_digest == digest && expected_payload == payload,
        "policy_profiles digest or canonical payload mismatch"
    );
    let (Resource::Profile(policy) | Resource::Defaults { policy, .. }) = resource else {
        anyhow::bail!("unexpected policy_profiles resource variant");
    };
    Ok(PolicyProfileFloorRecord {
        owner_user_id: owner.to_owned(),
        id: id.to_owned(),
        revision,
        digest,
        archived,
        head_archived,
        policy,
    })
}

fn decode_provider(
    owner: &str,
    pin: Pin,
    provider_key: &str,
    descriptor_digest: &str,
    payload: &str,
) -> Result<ProviderShadowRecord> {
    ensure!(pin.revision > 0, "provider revision must be positive");
    ensure!(
        is_hex_digest(descriptor_digest),
        "invalid provider descriptor digest"
    );
    let card: Card = serde_json::from_str(payload).context("decoding providers payload")?;
    let Card::Provider {
        provider_key: card_key,
        descriptor_digest: card_digest,
        label,
        endpoint,
    } = card
    else {
        anyhow::bail!("unexpected card kind in providers table");
    };
    ensure!(
        card_key == provider_key && card_digest == descriptor_digest,
        "providers row metadata does not match payload"
    );
    Ok(ProviderShadowRecord {
        owner_user_id: owner.to_owned(),
        pin,
        provider_key: card_key,
        descriptor_digest: card_digest,
        label,
        endpoint,
    })
}

fn decode_model(owner: &str, pin: Pin, payload: &str) -> Result<ModelShadowRecord> {
    ensure!(pin.revision > 0, "model revision must be positive");
    let card: Card = serde_json::from_str(payload).context("decoding models payload")?;
    let Card::Model {
        canonical_id,
        maker,
        lineage,
    } = card
    else {
        anyhow::bail!("unexpected card kind in models table");
    };
    Ok(ModelShadowRecord {
        owner_user_id: owner.to_owned(),
        pin,
        canonical_id,
        maker,
        lineage,
    })
}

const PG_SESSION_SQL: &str = "SELECT id, owner_user_id, required_policy_schema, machine_id, \
    provider, provider_account_id, provider_version, provider_generation_digest, \
    provider_auth_generation, execution_binding::text AS execution_binding, \
    round(extract(epoch FROM created_at) * 1000)::bigint AS created_at_ms \
    FROM sessions \
    WHERE id = $1 AND (($2 = 'local' AND owner_user_id IS NULL) OR owner_user_id = $2)";

const SQLITE_SESSION_SQL: &str = "SELECT id, owner_user_id, required_policy_schema, machine_id, \
    provider, provider_account_id, provider_version, provider_generation_digest, \
    provider_auth_generation, execution_binding, created_at_ms \
    FROM sessions \
    WHERE id = $1 AND (($2 = 'local' AND owner_user_id IS NULL) OR owner_user_id = $2)";

const PG_ACTIVE_AGENT_SQL: &str = "SELECT agent_no, provider, provider_account_id, \
    provider_version, provider_generation_digest, provider_auth_generation, \
    execution_binding::text AS execution_binding, agent_id, agent_revision, backend_id, \
    policy_digest, policy_snapshot \
    FROM session_agents WHERE session_id = $1 AND state = 'active'";

const SQLITE_ACTIVE_AGENT_SQL: &str = "SELECT agent_no, provider, provider_account_id, \
    provider_version, provider_generation_digest, provider_auth_generation, \
    execution_binding, agent_id, agent_revision, backend_id, \
    policy_digest, policy_snapshot \
    FROM session_agents WHERE session_id = $1 AND state = 'active'";

const POLICY_PROFILE_SQL: &str = "SELECT r.payload, r.digest, r.archived, \
    h.archived AS head_archived \
    FROM policy_profiles r \
    JOIN policy_profiles h \
      ON h.owner_user_id = r.owner_user_id \
     AND h.id = r.id \
     AND h.revision = ( \
         SELECT MAX(m.revision) FROM policy_profiles m \
         WHERE m.owner_user_id = r.owner_user_id AND m.id = r.id \
     ) \
    WHERE r.owner_user_id = $1 AND r.id = $2 AND r.revision = $3 AND r.schema_version = 1";

const AGENT_POLICY_PROFILES_SQL: &str = "SELECT b.resource_id, b.resource_revision, \
    b.constraints, p.payload, p.digest, p.archived, h.archived AS head_archived \
    FROM agent_policy_profiles b \
    JOIN policy_profiles p \
      ON p.owner_user_id = b.owner_user_id \
     AND p.id = b.resource_id \
     AND p.revision = b.resource_revision \
    JOIN policy_profiles h \
      ON h.owner_user_id = p.owner_user_id \
     AND h.id = p.id \
     AND h.revision = ( \
         SELECT MAX(m.revision) FROM policy_profiles m \
         WHERE m.owner_user_id = p.owner_user_id AND m.id = p.id \
     ) \
    WHERE b.owner_user_id = $1 \
      AND b.agent_id = $2 \
      AND b.agent_revision = $3 \
      AND p.schema_version = 1 \
    ORDER BY b.resource_id";

const ACCOUNT_REGISTRY_SQL: &str =
    "SELECT revision, value FROM provider_account_registries WHERE owner_user_id = $1";

const PROVIDER_SQL: &str = "SELECT provider_key, descriptor_digest, payload FROM providers \
    WHERE owner_user_id = $1 AND id = $2 AND revision = $3";

const MODEL_SQL: &str =
    "SELECT payload FROM models WHERE owner_user_id = $1 AND id = $2 AND revision = $3";

const OFFERING_JOIN_SQL: &str = "SELECT o.id AS offering_id, o.revision AS offering_revision, \
    o.payload AS offering_payload, \
    p.id AS provider_id, p.revision AS provider_revision, p.provider_key, \
    p.descriptor_digest, p.payload AS provider_payload, \
    m.id AS model_id, m.revision AS model_revision, m.payload AS model_payload \
    FROM offerings o \
    JOIN providers p \
      ON p.owner_user_id = o.owner_user_id \
     AND p.id = o.provider_id \
     AND p.revision = o.provider_revision \
    JOIN models m \
      ON m.owner_user_id = o.owner_user_id \
     AND m.id = o.model_id \
     AND m.revision = o.model_revision \
    WHERE o.owner_user_id = $1 AND o.id = $2 AND o.revision = $3";

const PI_DISPATCH_ONE_SQL: &str = "SELECT recipient_digest, dispatch_digest \
    FROM pi_dispatch_reservations \
    WHERE owner_user_id = $1 AND operation_id = $2";

const PI_DISPATCH_LIST_SQL: &str = "SELECT operation_id, recipient_digest, dispatch_digest \
    FROM pi_dispatch_reservations \
    WHERE owner_user_id = $1 \
    ORDER BY operation_id \
    LIMIT $2";

fn decode_active_agent(agent: ActiveAgentRow) -> Result<ActiveSessionAgent> {
    Ok(ActiveSessionAgent {
        agent_no: agent.agent_no,
        provider: agent.provider,
        provider_account_id: agent.provider_account_id,
        provider_version: agent.provider_version,
        provider_generation_digest: agent.provider_generation_digest,
        provider_auth_generation: agent.provider_auth_generation,
        execution_binding: parse_optional_json(
            agent.execution_binding,
            "session_agents.execution_binding",
        )?,
        agent_id: agent.agent_id,
        agent_revision: agent.agent_revision,
        backend_id: agent.backend_id,
        policy_digest: agent.policy_digest,
        policy_snapshot: agent.policy_snapshot,
    })
}

fn decode_session_record(
    row: SessionRow,
    pending_policy_intent: bool,
    agent_row: Option<ActiveAgentRow>,
) -> Result<SessionShadowRecord> {
    let active_agent = agent_row.map(decode_active_agent).transpose()?;
    let cohort = match row.required_policy_schema {
        None => SessionCohort::PreP7,
        Some(1) => SessionCohort::P7SchemaV1,
        Some(other) => SessionCohort::Unsupported(other),
    };
    Ok(SessionShadowRecord {
        session_id: row.id,
        owner_user_id: row.owner_user_id.unwrap_or_else(|| "local".to_owned()),
        cohort,
        required_policy_schema: row.required_policy_schema,
        machine_id: row.machine_id,
        provider: row.provider,
        provider_account_id: row.provider_account_id,
        provider_version: row.provider_version,
        provider_generation_digest: row.provider_generation_digest,
        provider_auth_generation: row.provider_auth_generation,
        execution_binding: parse_optional_json(
            row.execution_binding,
            "sessions.execution_binding",
        )?,
        incarnation: row.created_at_ms,
        pending_policy_intent,
        active_agent,
    })
}

fn decode_agent_policy_rows(
    owner: &str,
    rows: Vec<AgentPolicyProfileRow>,
) -> Result<Vec<AgentPolicyProfileRecord>> {
    rows.into_iter()
        .map(|r| {
            let profile = decode_policy_profile(
                owner,
                &r.resource_id,
                r.resource_revision,
                &r.payload,
                r.digest,
                r.archived,
                r.head_archived,
            )?;
            let constraints = r
                .constraints
                .map(|raw| {
                    serde_json::from_str::<EffectivePolicy>(&raw)
                        .context("decoding agent_policy_profiles.constraints")
                })
                .transpose()?;
            Ok(AgentPolicyProfileRecord {
                profile,
                constraints,
            })
        })
        .collect()
}

fn decode_account_row(
    owner: &str,
    expected_revision: i64,
    account_id: &str,
    row: Option<(i64, String)>,
) -> Result<Option<AccountShadowRecord>> {
    let Some((row_revision, value)) = row else {
        return Ok(None);
    };
    let registry: Registry =
        serde_json::from_str(&value).context("decoding provider_account_registries.value")?;
    ensure!(
        registry.revision == row_revision,
        "provider_account_registries revision column disagrees with payload"
    );
    let Some(account) = registry
        .accounts
        .into_iter()
        .find(|a| a.id.as_str() == account_id)
    else {
        return Ok(None);
    };
    Ok(Some(AccountShadowRecord {
        owner_user_id: owner.to_owned(),
        registry_revision: row_revision,
        expected_revision,
        account_id: account.id.as_str().to_owned(),
        provider_id: account.provider_id,
        enabled: account.enabled,
        revoking: account.revoking,
        portable_credentials: account.portable_credentials,
        admission_revision: account.admission_revision,
    }))
}

fn decode_offering_row(owner: &str, row: OfferingJoinRow) -> Result<SupplyOfferingShadowRecord> {
    let provider = decode_provider(
        owner,
        Pin {
            id: row.provider_id,
            revision: row.provider_revision,
        },
        &row.provider_key,
        &row.descriptor_digest,
        &row.provider_payload,
    )?;
    let model = decode_model(
        owner,
        Pin {
            id: row.model_id,
            revision: row.model_revision,
        },
        &row.model_payload,
    )?;
    let card: Card =
        serde_json::from_str(&row.offering_payload).context("decoding offerings payload")?;
    let Card::Offering {
        provider: card_provider,
        model: card_model,
        remote_id,
        endpoint,
        protocol,
        pricing_revision,
        context_window,
        data_policy,
        capabilities,
        task,
        ..
    } = card
    else {
        anyhow::bail!("unexpected card kind in offerings table");
    };
    ensure!(
        card_provider == provider.pin
            && card_model == model.pin
            && pricing_revision > 0
            && context_window > 0,
        "offerings row references disagree with payload"
    );
    Ok(SupplyOfferingShadowRecord {
        owner_user_id: owner.to_owned(),
        pin: Pin {
            id: row.offering_id,
            revision: row.offering_revision,
        },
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
    })
}

fn decode_pi_dispatch_row(
    owner: &str,
    operation_id: &str,
    recipient_digest: String,
    dispatch_digest: String,
) -> Result<PiDispatchReservationShadowRecord> {
    ensure!(
        is_hex_digest(&recipient_digest) && is_hex_digest(&dispatch_digest),
        "invalid pi_dispatch_reservations digest"
    );
    Ok(PiDispatchReservationShadowRecord {
        owner_user_id: owner.to_owned(),
        operation_id: operation_id.to_owned(),
        recipient_digest,
        dispatch_digest,
    })
}

macro_rules! read_snapshot_tx {
    ($tx:expr, $query:expr, $session_sql:expr, $agent_sql:expr) => {{
        let owner = $query.owner_user_id.as_str();
        let session = if let Some(session_id) = &$query.session_id {
            ensure!(!session_id.is_empty(), "missing session_id");
            let session_row: Option<SessionRow> = sql::query_as($session_sql)
                .bind(session_id)
                .bind(owner)
                .fetch_optional(&mut *$tx)
                .await?;
            match session_row {
                Some(row) => {
                    let pending: bool = sql::query_scalar(
                        "SELECT EXISTS(SELECT 1 FROM session_policy_intents WHERE session_id = $1)",
                    )
                    .bind(session_id)
                    .fetch_one(&mut *$tx)
                    .await?;
                    let agent_row: Option<ActiveAgentRow> = sql::query_as($agent_sql)
                        .bind(session_id)
                        .fetch_optional(&mut *$tx)
                        .await?;
                    Some(decode_session_record(row, pending, agent_row)?)
                }
                None => None,
            }
        } else {
            None
        };

        let mut policy_profiles = Vec::with_capacity($query.policy_profiles.len());
        let mut missing_policy_profiles = Vec::new();
        for (id, revision) in &$query.policy_profiles {
            ensure!(
                !id.is_empty() && *revision > 0,
                "invalid policy profile key"
            );
            let row: Option<PolicyProfileRow> = sql::query_as(POLICY_PROFILE_SQL)
                .bind(owner)
                .bind(id)
                .bind(*revision)
                .fetch_optional(&mut *$tx)
                .await?;
            if let Some(r) = row {
                policy_profiles.push(decode_policy_profile(
                    owner,
                    id,
                    *revision,
                    &r.payload,
                    r.digest,
                    r.archived,
                    r.head_archived,
                )?);
            } else {
                missing_policy_profiles.push((id.clone(), *revision));
            }
        }

        let agent_policy_profiles = if let Some((agent_id, revision)) = &$query.agent_policy_pin {
            ensure!(
                !agent_id.is_empty() && *revision > 0,
                "invalid agent policy binding key"
            );
            let rows: Vec<AgentPolicyProfileRow> = sql::query_as(AGENT_POLICY_PROFILES_SQL)
                .bind(owner)
                .bind(agent_id)
                .bind(*revision)
                .fetch_all(&mut *$tx)
                .await?;
            decode_agent_policy_rows(owner, rows)?
        } else {
            Vec::new()
        };

        let account = if let Some((account_id, expected_revision)) = &$query.account {
            ensure!(
                *expected_revision >= 0 && !account_id.is_empty(),
                "invalid account lookup key"
            );
            let row: Option<(i64, String)> = sql::query_as(ACCOUNT_REGISTRY_SQL)
                .bind(owner)
                .fetch_optional(&mut *$tx)
                .await?;
            decode_account_row(owner, *expected_revision, account_id, row)?
        } else {
            None
        };

        let offering = if let Some(pin) = &$query.offering {
            ensure!(
                !pin.id.is_empty() && pin.revision > 0,
                "invalid offering pin"
            );
            let row: Option<OfferingJoinRow> = sql::query_as(OFFERING_JOIN_SQL)
                .bind(owner)
                .bind(&pin.id)
                .bind(pin.revision)
                .fetch_optional(&mut *$tx)
                .await?;
            row.map(|r| decode_offering_row(owner, r)).transpose()?
        } else {
            None
        };

        let pi_dispatch_reservation = if let Some(op) = &$query.pi_dispatch_operation_id {
            ensure!(!op.is_empty(), "missing operation_id");
            let row: Option<(String, String)> = sql::query_as(PI_DISPATCH_ONE_SQL)
                .bind(owner)
                .bind(op)
                .fetch_optional(&mut *$tx)
                .await?;
            row.map(|(r, d)| decode_pi_dispatch_row(owner, op, r, d))
                .transpose()?
        } else {
            None
        };

        ShadowStoreSnapshot {
            owner_user_id: owner.to_owned(),
            requested_session_id: $query.session_id.clone(),
            session,
            requested_policy_profiles: $query.policy_profiles.clone(),
            policy_profiles,
            missing_policy_profiles,
            requested_agent_policy_pin: $query.agent_policy_pin.clone(),
            agent_policy_profiles,
            requested_account: $query.account.clone(),
            account,
            requested_offering: $query.offering.clone(),
            offering,
            requested_pi_dispatch_operation_id: $query.pi_dispatch_operation_id.clone(),
            pi_dispatch_reservation,
        }
    }};
}

impl Store {
    /// Read a session's authoritative creation cohort (`sessions.required_policy_schema`),
    /// pending policy-intent status, and active `session_agents` projection for one owner.
    ///
    /// Returns `Ok(None)` when the session does not exist or belongs to another owner,
    /// without fabricating a `NULL` cohort via an outer join.
    pub async fn read_shadow_session(
        &self,
        owner: &str,
        session_id: &str,
    ) -> Result<Option<SessionShadowRecord>> {
        let snap = self
            .read_shadow_snapshot(&ShadowReadQuery {
                owner_user_id: owner.to_owned(),
                session_id: Some(session_id.to_owned()),
                policy_profiles: Vec::new(),
                agent_policy_pin: None,
                account: None,
                offering: None,
                pi_dispatch_operation_id: None,
            })
            .await?;
        Ok(snap.session)
    }

    /// Read one exact revision of an owner's `policy_profiles` floor and verify its digest.
    pub async fn read_shadow_policy_profile(
        &self,
        owner: &str,
        id: &str,
        revision: i64,
    ) -> Result<Option<PolicyProfileFloorRecord>> {
        ensure_owner(owner)?;
        ensure!(!id.is_empty() && revision > 0, "invalid policy profile key");
        let row: Option<PolicyProfileRow> = read_backend!(
            self,
            db,
            sql::query_as(POLICY_PROFILE_SQL)
                .bind(owner)
                .bind(id)
                .bind(revision)
                .fetch_optional(&db.pool)
                .await?
        );
        row.map(|r| {
            decode_policy_profile(
                owner,
                id,
                revision,
                &r.payload,
                r.digest,
                r.archived,
                r.head_archived,
            )
        })
        .transpose()
    }

    /// Read all `policy_profiles` bound to an exact `(owner_user_id, agent_id, agent_revision)`.
    pub async fn read_shadow_agent_policy_profiles(
        &self,
        owner: &str,
        agent_id: &str,
        agent_revision: i64,
    ) -> Result<Vec<AgentPolicyProfileRecord>> {
        ensure_owner(owner)?;
        ensure!(
            !agent_id.is_empty() && agent_revision > 0,
            "invalid agent policy binding key"
        );
        let rows: Vec<AgentPolicyProfileRow> = read_backend!(
            self,
            db,
            sql::query_as(AGENT_POLICY_PROFILES_SQL)
                .bind(owner)
                .bind(agent_id)
                .bind(agent_revision)
                .fetch_all(&db.pool)
                .await?
        );
        decode_agent_policy_rows(owner, rows)
    }

    /// Read an owner's account from `provider_account_registries` and compare its exact revision.
    pub async fn read_shadow_provider_account(
        &self,
        owner: &str,
        expected_revision: i64,
        account_id: &str,
    ) -> Result<Option<AccountShadowRecord>> {
        ensure_owner(owner)?;
        ensure!(
            expected_revision >= 0 && !account_id.is_empty(),
            "invalid account lookup key"
        );
        let row: Option<(i64, String)> = read_backend!(
            self,
            db,
            sql::query_as(ACCOUNT_REGISTRY_SQL)
                .bind(owner)
                .fetch_optional(&db.pool)
                .await?
        );
        decode_account_row(owner, expected_revision, account_id, row)
    }

    /// Read one exact revision from `providers` scoped to `owner`.
    pub async fn read_shadow_provider(
        &self,
        owner: &str,
        pin: &Pin,
    ) -> Result<Option<ProviderShadowRecord>> {
        ensure_owner(owner)?;
        ensure!(
            !pin.id.is_empty() && pin.revision > 0,
            "invalid provider pin"
        );
        let row: Option<(String, String, String)> = read_backend!(
            self,
            db,
            sql::query_as(PROVIDER_SQL)
                .bind(owner)
                .bind(&pin.id)
                .bind(pin.revision)
                .fetch_optional(&db.pool)
                .await?
        );
        row.map(|(provider_key, descriptor_digest, payload)| {
            decode_provider(
                owner,
                pin.clone(),
                &provider_key,
                &descriptor_digest,
                &payload,
            )
        })
        .transpose()
    }

    /// Read one exact revision from `models` scoped to `owner`.
    pub async fn read_shadow_model(
        &self,
        owner: &str,
        pin: &Pin,
    ) -> Result<Option<ModelShadowRecord>> {
        ensure_owner(owner)?;
        ensure!(!pin.id.is_empty() && pin.revision > 0, "invalid model pin");
        let row: Option<String> = read_backend!(
            self,
            db,
            sql::query_scalar(MODEL_SQL)
                .bind(owner)
                .bind(&pin.id)
                .bind(pin.revision)
                .fetch_optional(&db.pool)
                .await?
        );
        row.map(|payload| decode_model(owner, pin.clone(), &payload))
            .transpose()
    }

    /// Read one exact revision from `offerings` joined to its exact `providers` and `models`
    /// revisions, all strictly scoped to `owner`.
    pub async fn read_shadow_supply_offering(
        &self,
        owner: &str,
        pin: &Pin,
    ) -> Result<Option<SupplyOfferingShadowRecord>> {
        ensure_owner(owner)?;
        ensure!(
            !pin.id.is_empty() && pin.revision > 0,
            "invalid offering pin"
        );
        let row: Option<OfferingJoinRow> = read_backend!(
            self,
            db,
            sql::query_as(OFFERING_JOIN_SQL)
                .bind(owner)
                .bind(&pin.id)
                .bind(pin.revision)
                .fetch_optional(&db.pool)
                .await?
        );
        row.map(|r| decode_offering_row(owner, r)).transpose()
    }

    /// Read one P9 dispatch hold from `pi_dispatch_reservations` by exact
    /// `(owner_user_id, operation_id)`.
    pub async fn read_shadow_pi_dispatch_reservation(
        &self,
        owner: &str,
        operation_id: &str,
    ) -> Result<Option<PiDispatchReservationShadowRecord>> {
        ensure_owner(owner)?;
        ensure!(!operation_id.is_empty(), "missing operation_id");
        let stay = self.stay::<Holds>().await?;
        if let Some(home) = stay.home() {
            let (id, op) = (owner.to_owned(), operation_id.to_owned());
            let row: Option<(String, String)> = home
                .read::<Holds, _>(move |db| {
                    use rusqlite::OptionalExtension as _;
                    Ok(db
                        .query_row(
                            "SELECT recipient_digest,dispatch_digest FROM core_dispatch_holds
                    WHERE owner_user_id=? AND operation_id=?",
                            [id, op],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?)
                })
                .await?;
            return row
                .map(|(r, d)| decode_pi_dispatch_row(owner, operation_id, r, d))
                .transpose();
        }
        let row: Option<(String, String)> = read_backend!(
            self,
            db,
            sql::query_as(PI_DISPATCH_ONE_SQL)
                .bind(owner)
                .bind(operation_id)
                .fetch_optional(&db.pool)
                .await?
        );
        if matches!(self.backend, StorageBackend::Sqlite(_)) {
            self.still_in_main::<Holds>().await?;
        }
        row.map(|(r, d)| decode_pi_dispatch_row(owner, operation_id, r, d))
            .transpose()
    }

    /// List one owner's P9 dispatch holds in deterministic `operation_id` order.
    pub async fn read_shadow_pi_dispatch_reservations_for_owner(
        &self,
        owner: &str,
        limit: u16,
    ) -> Result<Vec<PiDispatchReservationShadowRecord>> {
        ensure_owner(owner)?;
        ensure!((1..=1000).contains(&limit), "invalid reservation page size");
        let stay = self.stay::<Holds>().await?;
        if let Some(home) = stay.home() {
            let id = owner.to_owned();
            let rows:Vec<(String,String,String)> = home.read::<Holds,_>(move |db| {
                let mut query = db.prepare("SELECT operation_id,recipient_digest,dispatch_digest FROM core_dispatch_holds
                    WHERE owner_user_id=? ORDER BY operation_id LIMIT ?")?;
                Ok(query.query_map(rusqlite::params![id,i64::from(limit)],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?
                    .collect::<rusqlite::Result<_>>()?)
            }).await?;
            return rows
                .into_iter()
                .map(|(op, r, d)| decode_pi_dispatch_row(owner, &op, r, d))
                .collect();
        }
        let rows: Vec<(String, String, String)> = read_backend!(
            self,
            db,
            sql::query_as(PI_DISPATCH_LIST_SQL)
                .bind(owner)
                .bind(i64::from(limit))
                .fetch_all(&db.pool)
                .await?
        );
        if matches!(self.backend, StorageBackend::Sqlite(_)) {
            self.still_in_main::<Holds>().await?;
        }
        rows.into_iter()
            .map(|(op, r, d)| decode_pi_dispatch_row(owner, &op, r, d))
            .collect()
    }

    /// Capture one owner's complete read-only shadow snapshot inside a single
    /// atomic read-only transaction (`REPEATABLE READ READ ONLY` on `PostgreSQL`,
    /// deferred read transaction on `SQLite`).
    pub async fn read_shadow_snapshot(
        &self,
        query: &ShadowReadQuery,
    ) -> Result<ShadowStoreSnapshot> {
        ensure_owner(&query.owner_user_id)?;
        match &self.backend {
            StorageBackend::Postgres(db) => {
                let mut tx = sql::begin(&db.pool).await?;
                sql::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
                    .execute(&mut *tx)
                    .await?;
                let snapshot = read_snapshot_tx!(tx, query, PG_SESSION_SQL, PG_ACTIVE_AGENT_SQL);
                sql::commit(tx).await?;
                Ok(snapshot)
            }
            StorageBackend::Sqlite(db) => {
                let mut tx = sql::begin(&db.pool).await?;
                let snapshot =
                    read_snapshot_tx!(tx, query, SQLITE_SESSION_SQL, SQLITE_ACTIVE_AGENT_SQL);
                sql::commit(tx).await?;
                // A single main-Store snapshot cannot include holds from another database.
                if query.pi_dispatch_operation_id.is_some() {
                    self.still_in_main::<Holds>().await?;
                }
                Ok(snapshot)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider_account::ProviderAccountId;
    use crate::store::fixtures::session as fixture_session;
    use crate::store::policy_profiles::{
        Floor, Input,
        snapshot::{Scope, Snapshot},
    };
    use crate::store::provider_accounts::{Account, Registry};
    use std::collections::BTreeSet;

    fn test_postgres_url() -> String {
        std::env::var("MATRIX_TEST_POSTGRES_URL")
            .ok()
            .or_else(|| {
                std::env::vars()
                    .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
                    .map(|(_, value)| value)
            })
            .expect("isolated PostgreSQL fixture URL required")
    }

    fn base_floors() -> Vec<Floor> {
        use Input::{
            Agent, Credential, Global, Grant, Identity, Runtime, RuntimeCapabilities,
            RuntimeMachine, User, Vendor, Workspace, WorkspaceCapabilities, WorkspaceMachine,
        };
        [
            Global,
            Vendor,
            Identity,
            Credential,
            Grant,
            RuntimeMachine,
            WorkspaceMachine,
            RuntimeCapabilities,
            WorkspaceCapabilities,
            Runtime,
            User,
            Agent,
            Workspace,
        ]
        .into_iter()
        .map(|kind| Floor {
            kind,
            id: format!("{kind:?}"),
            revision: 1,
            policy: EffectivePolicy::default(),
        })
        .collect()
    }

    macro_rules! exec_backend {
        ($store:expr, $db:ident, $body:expr) => {
            match &$store.backend {
                StorageBackend::Postgres($db) => {
                    let _ = $body;
                }
                StorageBackend::Sqlite($db) => {
                    let _ = $body;
                }
            }
        };
    }

    async fn seed_owner_user(store: &Store, user_id: &str) -> Result<()> {
        const QUERY: &str = "INSERT INTO users(id, username, password_algo, password_hash) \
                             VALUES($1, $2, 'argon2id', 'hash')";
        exec_backend!(
            store,
            db,
            sql::query(QUERY)
                .bind(user_id)
                .bind(format!("user_{user_id}"))
                .execute(&db.pool)
                .await?
        );
        Ok(())
    }

    async fn seed_machine(store: &Store, machine_id: &str) -> Result<()> {
        const QUERY: &str = "INSERT INTO machines(id, display_name, connection_mode, platform, architecture) \
                             VALUES($1, $1, 'outbound_wss', 'linux', 'x86_64') ON CONFLICT DO NOTHING";
        exec_backend!(
            store,
            db,
            sql::query(QUERY).bind(machine_id).execute(&db.pool).await?
        );
        Ok(())
    }

    async fn populate_sessions_and_profile(store: &Store, alice: &str) -> Result<()> {
        let mut pre_p7 = fixture_session("sess-prep7");
        pre_p7.owner_user_id = Some(alice.to_owned());
        pre_p7.machine_id = "ovh".to_owned();
        pre_p7.provider = "claude-code".to_owned();
        store.insert_session(&pre_p7).await?;

        let mut p7 = fixture_session("sess-p7");
        p7.owner_user_id = Some(alice.to_owned());
        p7.machine_id = "ovh".to_owned();
        p7.provider = "matrix-pi".to_owned();
        p7.provider_account_id = "12345678-1234-1234-1234-123456789abc"
            .parse()
            .map_err(anyhow::Error::msg)?;
        store.insert_session(&p7).await?;

        let p7_row = store
            .read_shadow_session(alice, "sess-p7")
            .await?
            .expect("inserted p7 session");
        let scope = Scope {
            owner: alice.to_owned(),
            session: "sess-p7".to_owned(),
            incarnation: p7_row.incarnation,
            agent_no: 1,
            agent: "agt-00000001".to_owned(),
            revision: 1,
            placement: "ovh".to_owned(),
        };
        let mut floors = base_floors();
        floors[0].policy.tools = Some(BTreeSet::from([
            "read".to_owned(),
            "calls.start".to_owned(),
        ]));
        let snapshot = Snapshot::admit(scope, BTreeSet::new(), floors)?;
        let (digest, snapshot_json) = snapshot.encode()?;

        exec_backend!(
            store,
            db,
            sql::query("UPDATE sessions SET required_policy_schema = 1 WHERE id = $1")
                .bind("sess-p7")
                .execute(&db.pool)
                .await?
        );
        exec_backend!(
            store,
            db,
            sql::query(
                "UPDATE session_agents SET agent_id = $2, agent_revision = $3, backend_id = $4, \
                 policy_digest = $5, policy_snapshot = $6 WHERE session_id = $1 AND state = 'active'",
            )
            .bind("sess-p7")
            .bind("agt-00000001")
            .bind(1_i64)
            .bind("pi.anthropic_messages")
            .bind(&digest)
            .bind(&snapshot_json)
            .execute(&db.pool)
            .await?
        );

        populate_profiles_and_agent(store, alice).await?;
        Ok(())
    }

    async fn populate_profiles_and_agent(store: &Store, alice: &str) -> Result<()> {
        let profile_resource = Resource::Profile(EffectivePolicy {
            tools: Some(BTreeSet::from(["read".to_owned()])),
            concurrency: Some(2),
            ..Default::default()
        });
        let (profile_digest, profile_payload) = profile_resource.payload()?;
        exec_backend!(
            store,
            db,
            sql::query(
                "INSERT INTO policy_profiles(owner_user_id, id, revision, schema_version, payload, digest, archived) \
                 VALUES($1, $2, $3, 1, $4, $5, FALSE)",
            )
            .bind(alice)
            .bind("pol-00000001")
            .bind(1_i64)
            .bind(&profile_payload)
            .bind(&profile_digest)
            .execute(&db.pool)
            .await?
        );
        for (rev, archived) in [(1_i64, false), (2_i64, true)] {
            exec_backend!(
                store,
                db,
                sql::query(
                    "INSERT INTO policy_profiles(owner_user_id, id, revision, schema_version, payload, digest, archived) \
                     VALUES($1, $2, $3, 1, $4, $5, $6)",
                )
                .bind(alice)
                .bind("pol-archived")
                .bind(rev)
                .bind(&profile_payload)
                .bind(&profile_digest)
                .bind(archived)
                .execute(&db.pool)
                .await?
            );
        }
        exec_backend!(
            store,
            db,
            sql::query(
                "INSERT INTO agents(owner_user_id, id, name, archived, current_revision) \
                 VALUES($1, $2, 'Primary Agent', FALSE, 1)",
            )
            .bind(alice)
            .bind("agt-00000001")
            .execute(&db.pool)
            .await?
        );
        exec_backend!(
            store,
            db,
            sql::query(
                "INSERT INTO agent_revisions(owner_user_id, agent_id, revision, schema_version, payload) \
                 VALUES($1, $2, 1, 1, '{}')",
            )
            .bind(alice)
            .bind("agt-00000001")
            .execute(&db.pool)
            .await?
        );
        exec_backend!(
            store,
            db,
            sql::query(
                "INSERT INTO agent_policy_profiles(owner_user_id, agent_id, agent_revision, resource_id, resource_revision, constraints) \
                 VALUES($1, $2, 1, $3, 1, NULL)",
            )
            .bind(alice)
            .bind("agt-00000001")
            .bind("pol-00000001")
            .execute(&db.pool)
            .await?
        );
        Ok(())
    }

    async fn populate_supply_and_reservation(
        store: &Store,
        alice: &str,
        account_id: &str,
    ) -> Result<Pin> {
        let provider_pin = store
            .append_supply(
                alice,
                None,
                &Card::Provider {
                    provider_key: "anthropic".to_owned(),
                    descriptor_digest: "a".repeat(64),
                    label: "Anthropic".to_owned(),
                    endpoint: "https://api.anthropic.com".to_owned(),
                },
            )
            .await?;
        let model_pin = store
            .append_supply(
                alice,
                None,
                &Card::Model {
                    canonical_id: "claude-sonnet-4".to_owned(),
                    maker: "anthropic".to_owned(),
                    lineage: Lineage::Exact,
                },
            )
            .await?;
        let offering_pin = store
            .append_supply(
                alice,
                None,
                &Card::Offering {
                    provider: provider_pin,
                    model: model_pin,
                    remote_id: "claude-sonnet-4".to_owned(),
                    endpoint: "/v1/messages".to_owned(),
                    protocol: Protocol::AnthropicMessages,
                    pricing_revision: 1,
                    context_window: 200_000,
                    data_policy: "standard".to_owned(),
                    capabilities: BTreeMap::from([("tools".to_owned(), Evidence::Verified)]),
                    task: Task::Agentic,
                    serving_hosts: Vec::new(),
                },
            )
            .await?;
        store
            .reserve_pi_dispatch(
                alice,
                3,
                account_id,
                "op-shadow-01",
                &"1".repeat(64),
                &"2".repeat(64),
            )
            .await?;
        Ok(offering_pin)
    }

    async fn populate_shadow_fixture(store: &Store) -> Result<ShadowReadQuery> {
        let alice = "0123456789abcdef0123456789abcdef";
        let bob = "fedcba9876543210fedcba9876543210";
        seed_owner_user(store, alice).await?;
        seed_owner_user(store, bob).await?;
        seed_machine(store, "ovh").await?;
        populate_sessions_and_profile(store, alice).await?;

        let account_id: ProviderAccountId = "12345678-1234-1234-1234-123456789abc"
            .parse()
            .map_err(anyhow::Error::msg)?;
        let registry = Registry {
            revision: 3,
            accounts: vec![Account {
                id: account_id.clone(),
                provider_id: "matrix-pi".to_owned(),
                label: "Primary Pi".to_owned(),
                enabled: true,
                revoking: false,
                identity_fingerprint: None,
                admission_revision: Some(2),
                browser_enabled: false,
                portable_credentials: true,
            }],
            defaults: BTreeMap::new(),
        };
        let registry_json = serde_json::to_string(&registry)?;
        exec_backend!(
            store,
            db,
            sql::query(
                "INSERT INTO provider_account_registries(owner_user_id, revision, value) \
                 VALUES($1, $2, $3)",
            )
            .bind(alice)
            .bind(3_i64)
            .bind(&registry_json)
            .execute(&db.pool)
            .await?
        );

        let offering_pin =
            populate_supply_and_reservation(store, alice, account_id.as_str()).await?;

        Ok(ShadowReadQuery {
            owner_user_id: alice.to_owned(),
            session_id: Some("sess-p7".to_owned()),
            policy_profiles: vec![
                ("pol-00000001".to_owned(), 1),
                ("pol-archived".to_owned(), 1),
                ("pol-missing".to_owned(), 9),
            ],
            agent_policy_pin: Some(("agt-00000001".to_owned(), 1)),
            account: Some((account_id.as_str().to_owned(), 3)),
            offering: Some(offering_pin),
            pi_dispatch_operation_id: Some("op-shadow-01".to_owned()),
        })
    }

    #[tokio::test]
    async fn sqlite_shadow_readers_enforce_cohorts_revisions_and_owner_isolation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::connect("sqlite::memory:", dir.path().join("artifacts")).await?;
        store.migrate().await?;
        let query = populate_shadow_fixture(&store).await?;
        let alice = &query.owner_user_id;
        let bob = "fedcba9876543210fedcba9876543210";

        let snapshot = store.read_shadow_snapshot(&query).await?;
        let p7 = snapshot.session.as_ref().expect("alice p7 session");
        assert_eq!(p7.cohort, SessionCohort::P7SchemaV1);
        assert_eq!(p7.required_policy_schema, Some(1));
        assert!(!p7.pending_policy_intent);
        assert!(p7.p7_scope().is_some());
        assert_eq!(snapshot.policy_profiles.len(), 2);
        assert!(!snapshot.policy_profiles[0].head_archived);
        assert!(!snapshot.policy_profiles[1].archived);
        assert!(snapshot.policy_profiles[1].head_archived);
        assert_eq!(
            snapshot.missing_policy_profiles,
            vec![("pol-missing".to_owned(), 9)]
        );
        assert_eq!(snapshot.agent_policy_profiles.len(), 1);
        assert!(!snapshot.agent_policy_profiles[0].profile.head_archived);
        let acct = snapshot.account.as_ref().expect("alice account");
        assert!(acct.is_admissible_at_exact_revision());
        assert!(acct.portable_credentials);
        assert_eq!(acct.provider_id, "matrix-pi");
        assert!(snapshot.offering.is_some());
        assert!(snapshot.pi_dispatch_reservation.is_some());

        let pre_p7 = store
            .read_shadow_session(alice, "sess-prep7")
            .await?
            .expect("alice pre-p7 session");
        assert_eq!(pre_p7.cohort, SessionCohort::PreP7);
        assert_eq!(pre_p7.required_policy_schema, None);

        // Missing session returns None rather than fabricating a PreP7 cohort.
        assert!(
            store
                .read_shadow_session(alice, "sess-missing")
                .await?
                .is_none()
        );

        // Cross-owner isolation: bob sees nothing of alice's state.
        let bob_query = ShadowReadQuery {
            owner_user_id: bob.to_owned(),
            ..query.clone()
        };
        let bob_snap = store.read_shadow_snapshot(&bob_query).await?;
        assert!(bob_snap.session.is_none());
        assert!(bob_snap.policy_profiles.is_empty());
        assert!(bob_snap.account.is_none());
        assert!(bob_snap.offering.is_none());
        assert!(bob_snap.pi_dispatch_reservation.is_none());

        // Stale revision is explicitly flagged on the account reader.
        let stale = store
            .read_shadow_provider_account(alice, 2, &acct.account_id)
            .await?
            .expect("account present");
        assert!(!stale.revision_matches());
        assert!(!stale.is_admissible_at_exact_revision());

        // Deleting session_agents never downgrades a P7-required session to PreP7.
        store
            .execute_for_test("DELETE FROM session_agents WHERE session_id = 'sess-p7'")
            .await?;
        let missing_agent = store
            .read_shadow_session(alice, "sess-p7")
            .await?
            .expect("session row still exists");
        assert_eq!(missing_agent.cohort, SessionCohort::P7SchemaV1);
        assert!(missing_agent.active_agent.is_none());
        assert!(missing_agent.p7_scope().is_none());

        // Corrupted policy profile digest fails closed.
        store
            .execute_for_test(
                "UPDATE policy_profiles SET digest = '0000000000000000000000000000000000000000000000000000000000000000' WHERE id = 'pol-00000001'",
            )
            .await?;
        assert!(
            store
                .read_shadow_policy_profile(alice, "pol-00000001", 1)
                .await
                .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
    async fn postgres_admission_shadow_copy_parity() -> Result<()> {
        let pg_url = test_postgres_url();
        let dir = tempfile::tempdir()?;
        let artifacts = dir.path().join("artifacts");
        let pg_store = Store::connect(&pg_url, artifacts.clone()).await?;
        pg_store.migrate().await?;

        let query = populate_shadow_fixture(&pg_store).await?;
        let bob = "fedcba9876543210fedcba9876543210";
        let pg_snap = pg_store.read_shadow_snapshot(&query).await?;
        let pg_prep7 = pg_store
            .read_shadow_session(&query.owner_user_id, "sess-prep7")
            .await?;
        let pg_holds = pg_store
            .read_shadow_pi_dispatch_reservations_for_owner(&query.owner_user_id, 10)
            .await?;
        let pg_bob = pg_store
            .read_shadow_snapshot(&ShadowReadQuery {
                owner_user_id: bob.to_owned(),
                ..query.clone()
            })
            .await?;

        let sqlite_url = format!(
            "sqlite://{}",
            dir.path().join("shadow-copy.sqlite").display()
        );
        let _report =
            crate::store::postgres_to_sqlite(&pg_url, &sqlite_url, artifacts.clone()).await?;

        let sqlite_store = Store::connect(&sqlite_url, artifacts).await?;
        sqlite_store.migrate().await?;

        let sqlite_snap = sqlite_store.read_shadow_snapshot(&query).await?;
        let sqlite_prep7 = sqlite_store
            .read_shadow_session(&query.owner_user_id, "sess-prep7")
            .await?;
        let sqlite_holds = sqlite_store
            .read_shadow_pi_dispatch_reservations_for_owner(&query.owner_user_id, 10)
            .await?;
        let sqlite_bob = sqlite_store
            .read_shadow_snapshot(&ShadowReadQuery {
                owner_user_id: bob.to_owned(),
                ..query
            })
            .await?;

        assert_eq!(pg_snap, sqlite_snap);
        assert_eq!(pg_prep7, sqlite_prep7);
        assert_eq!(pg_holds, sqlite_holds);
        assert_eq!(pg_bob, sqlite_bob);
        assert!(sqlite_bob.session.is_none());
        assert!(sqlite_bob.account.is_none());
        assert!(sqlite_bob.offering.is_none());
        assert!(sqlite_bob.pi_dispatch_reservation.is_none());

        sqlite_store.close_for_test().await;
        pg_store.close_for_test().await;
        Ok(())
    }
}
