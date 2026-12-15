//! Owner-scoped immutable catalog and exact Agent choices. Append collisions
//! are CAS failures, never upserts. Catalog edits cannot change old edges.
use super::{StorageBackend, Store, observed_sql as sql};
use crate::model::short_id;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    pub id: String,
    pub revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub offering_id: String,
    pub offering_revision: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    Declared,
    Discovered,
    Verified,
    Unsupported,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lineage {
    Exact,
    Family,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Task {
    Agentic,
    Apply,
    Embed,
    Rerank,
    Search,
    Compact,
    Image,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    Native,
    OpenaiChat,
    OpenaiResponses,
    AnthropicMessages,
    EmbeddingsV1,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Card {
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
    },
}
#[derive(Debug, Clone, Copy)]
pub enum Facet {
    Provider,
    Model,
    Offering,
}
impl Facet {
    fn table(self) -> &'static str {
        match self {
            Self::Provider => "providers",
            Self::Model => "models",
            Self::Offering => "offerings",
        }
    }
    fn prefix(self) -> &'static str {
        match self {
            Self::Provider => "prv",
            Self::Model => "mdl",
            Self::Offering => "off",
        }
    }
}
impl Card {
    fn validate(&self) -> Result<Facet> {
        let field = |v: &str| !v.is_empty() && v.len() <= 256 && !v.chars().any(char::is_control);
        Ok(match self {
            Self::Provider {
                provider_key,
                descriptor_digest,
                label,
                endpoint,
            } => {
                ensure!(
                    field(provider_key)
                        && field(label)
                        && field(endpoint)
                        && descriptor_digest.len() == 64
                        && descriptor_digest.bytes().all(|b| b.is_ascii_hexdigit()),
                    "invalid provider"
                );
                Facet::Provider
            }
            Self::Model {
                canonical_id,
                maker,
                ..
            } => {
                ensure!(field(canonical_id) && field(maker), "invalid model");
                Facet::Model
            }
            Self::Offering {
                remote_id,
                endpoint,
                protocol,
                task,
                context_window,
                pricing_revision,
                capabilities,
                data_policy,
                serving_hosts,
                ..
            } => {
                ensure!(
                    field(remote_id)
                        && field(endpoint)
                        && field(data_policy)
                        && *context_window > 0
                        && *pricing_revision > 0
                        && capabilities.len() <= 64
                        && capabilities.keys().all(|k| field(k))
                        && serving_hosts.len() <= 64
                        && serving_hosts.iter().all(|h| !h.is_empty()
                            && h.len() <= 64
                            && h.bytes().all(|b| b.is_ascii_lowercase()
                                || b.is_ascii_digit()
                                || matches!(b, b'-' | b'_' | b'.')))
                        && (*protocol == Protocol::EmbeddingsV1) == (*task == Task::Embed),
                    "invalid offering"
                );
                Facet::Offering
            }
        })
    }
}
macro_rules! read {
    ($s:expr,$db:ident,$body:expr) => {
        match &$s.backend {
            StorageBackend::Postgres($db) => $body,
            StorageBackend::Sqlite($db) => $body,
        }
    };
}
macro_rules! write {
($s:expr,$tx:ident,$body:block)=>{match &$s.backend{
StorageBackend::Postgres(db)=>{let mut $tx=sql::begin(&db.pool).await?;$body sql::commit($tx).await?;}
StorageBackend::Sqlite(db)=>{let mut $tx=sql::immediate(&db.pool,"supply::append").await?;$body sql::commit($tx).await?;}
}}
}
impl crate::supply_descriptor::Verified {
    /// Advance the provider head in lockstep with the signed revision.
    /// A raced import loses the insert CAS, including first registration.
    pub async fn register(
        &self,
        db: &Store,
        owner: &str,
        head: Option<&Pin>,
        resolver: &impl crate::supply_descriptor::destination::Resolver,
    ) -> Result<Pin> {
        let revision = i64::try_from(self.revision())?;
        ensure!(
            head.map_or(0, |p| p.revision).checked_add(1) == Some(revision),
            "descriptor revision conflict"
        );
        let origin = self.origin_url()?;
        crate::supply_descriptor::destination::pin(&origin, resolver)?;
        db.append_supply(
            owner,
            head,
            &Card::Provider {
                provider_key: self.key().into(),
                descriptor_digest: self.digest().into(),
                label: self.label().into(),
                endpoint: origin.to_string(),
            },
        )
        .await
    }
}

impl Store {
    /// Commit before exposing a signature. Identical retries and conflicting
    /// recipients both fail closed, including after an uncertain commit.
    pub async fn reserve_pi_dispatch(
        &self,
        owner: &str,
        registry_revision: i64,
        account: &str,
        operation: &str,
        recipient: &str,
        proof: &str,
    ) -> Result<()> {
        ensure!(
            !owner.is_empty() && !operation.is_empty() && operation.len() <= 256,
            "invalid dispatch identity"
        );
        write!(self, tx, {
            // Serialize with mutate_provider_accounts on this owner's registry.
            // SQLite holds the writer lock from BEGIN IMMEDIATE.
            let select = if matches!(&self.backend, StorageBackend::Postgres(_)) {
                sql::query("SET LOCAL synchronous_commit = on")
                    .execute(&mut *tx)
                    .await?;
                "SELECT revision,value FROM provider_account_registries WHERE owner_user_id=$1 FOR UPDATE"
            } else {
                "SELECT revision,value FROM provider_account_registries WHERE owner_user_id=$1"
            };
            let (revision, value): (i64, String) = sql::query_as(select)
                .bind(owner)
                .fetch_one(&mut *tx)
                .await?;
            let registry: super::provider_accounts::Registry = serde_json::from_str(&value)?;
            ensure!(
                revision == registry_revision
                    && registry.revision == revision
                    && registry.accounts.iter().any(|a| a.id.as_str() == account
                        && a.provider_id == "matrix-pi"
                        && a.available()
                        && a.portable_credentials),
                "stale or unavailable Pi account"
            );
            let result=sql::query("INSERT INTO pi_dispatch_reservations(owner_user_id,operation_id,recipient_digest,dispatch_digest) VALUES($1,$2,$3,$4) ON CONFLICT(owner_user_id,operation_id) DO NOTHING")
                .bind(owner).bind(operation).bind(recipient).bind(proof).execute(&mut *tx).await?;
            ensure!(
                result.rows_affected() == 1,
                "Pi dispatch requires reconciliation"
            );
        });
        Ok(())
    }

    pub async fn append_supply(
        &self,
        owner: &str,
        expected: Option<&Pin>,
        card: &Card,
    ) -> Result<Pin> {
        let facet = card.validate()?;
        ensure!(!owner.is_empty(), "missing owner");
        let (id, prior) = match expected {
            Some(p) => {
                ensure!(p.revision > 0, "invalid head");
                (p.id.clone(), p.revision)
            }
            None => (short_id::mint_m(facet.prefix()), 0),
        };
        let revision = prior.checked_add(1).context("revision overflow")?;
        let payload = serde_json::to_string(card)?;
        let head = format!(
            "SELECT COALESCE(MAX(revision),0) FROM {} WHERE owner_user_id=$1 AND id=$2",
            facet.table()
        );
        write!(self, tx, {
            let current: i64 = sql::query_scalar(&head)
                .bind(owner)
                .bind(&id)
                .fetch_one(&mut *tx)
                .await?;
            ensure!(current == prior, "catalog conflict");
            match card {
                Card::Provider {
                    provider_key,
                    descriptor_digest,
                    ..
                } => {
                    if prior > 0 {
                        let old:String=sql::query_scalar("SELECT provider_key FROM providers WHERE owner_user_id=$1 AND id=$2 AND revision=$3").bind(owner).bind(&id).bind(prior).fetch_one(&mut *tx).await?;
                        ensure!(old == *provider_key, "immutable provider key");
                    }
                    sql::query("INSERT INTO providers VALUES($1,$2,$3,$4,$5,$6)")
                        .bind(owner)
                        .bind(&id)
                        .bind(revision)
                        .bind(provider_key)
                        .bind(descriptor_digest)
                        .bind(&payload)
                        .execute(&mut *tx)
                        .await?;
                }
                Card::Model { .. } => {
                    sql::query("INSERT INTO models VALUES($1,$2,$3,$4)")
                        .bind(owner)
                        .bind(&id)
                        .bind(revision)
                        .bind(&payload)
                        .execute(&mut *tx)
                        .await?;
                }
                Card::Offering {
                    provider, model, ..
                } => {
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
                }
            }
        });
        Ok(Pin { id, revision })
    }
    pub async fn supply_revision(&self, owner: &str, facet: Facet, pin: &Pin) -> Result<Card> {
        let query = format!(
            "SELECT payload FROM {} WHERE owner_user_id=$1 AND id=$2 AND revision=$3",
            facet.table()
        );
        let raw: String = read!(
            self,
            db,
            sql::query_scalar(&query)
                .bind(owner)
                .bind(&pin.id)
                .bind(pin.revision)
                .fetch_one(&db.pool)
                .await?
        );
        let card: Card = serde_json::from_str(&raw)?;
        ensure!(
            card.validate()?.table() == facet.table(),
            "wrong catalog kind"
        );
        Ok(card)
    }
    pub async fn supply_cards(
        &self,
        owner: &str,
        facet: Facet,
        after: &str,
        limit: u16,
    ) -> Result<Vec<(Pin, Card)>> {
        ensure!((1..=100).contains(&limit), "page size");
        let query = format!(
            "SELECT id,revision,payload FROM {0} c WHERE owner_user_id=$1 AND id>$2 AND revision=(SELECT MAX(revision) FROM {0} h WHERE h.owner_user_id=c.owner_user_id AND h.id=c.id) ORDER BY id LIMIT $3",
            facet.table()
        );
        let rows: Vec<(String, i64, String)> = read!(
            self,
            db,
            sql::query_as(&query)
                .bind(owner)
                .bind(after)
                .bind(i64::from(limit))
                .fetch_all(&db.pool)
                .await?
        );
        rows.into_iter()
            .map(|(id, revision, payload)| {
                Ok((Pin { id, revision }, serde_json::from_str(&payload)?))
            })
            .collect()
    }
    /// Attach once to a new Pi revision. The default edge serializes competing
    /// inserts even when two PostgreSQL transactions selected disjoint sets.
    pub async fn bind_shortlist(
        &self,
        owner: &str,
        agent: &Pin,
        default: &Choice,
        choices: &[Choice],
    ) -> Result<()> {
        ensure!(
            choices.contains(default) && choices.len() <= 100,
            "invalid shortlist"
        );
        write!(self, tx, {
            let raw:String=sql::query_scalar("SELECT r.payload FROM agent_revisions r JOIN agents a ON a.owner_user_id=r.owner_user_id AND a.id=r.agent_id AND a.current_revision=r.revision WHERE r.owner_user_id=$1 AND r.agent_id=$2 AND r.revision=$3 AND NOT a.archived AND a.alias_of IS NULL").bind(owner).bind(&agent.id).bind(agent.revision).fetch_one(&mut *tx).await?;
            let definition: super::reader_floor::AgentRevision = serde_json::from_str(&raw)?;
            definition.validate()?;
            ensure!(definition.runtime == "pi", "incompatible runtime");
            for c in choices {
                let payload:String=sql::query_scalar("SELECT o.payload FROM offerings o JOIN providers p ON p.owner_user_id=o.owner_user_id AND p.id=o.provider_id AND p.revision=o.provider_revision JOIN account_metadata m ON m.owner_user_id=p.owner_user_id AND m.vendor=p.provider_key WHERE o.owner_user_id=$1 AND o.id=$2 AND o.revision=$3 AND m.account_id=$4").bind(owner).bind(&c.offering_id).bind(c.offering_revision).bind(&definition.account_id).fetch_one(&mut *tx).await?;
                let card: Card = serde_json::from_str(&payload)?;
                let Card::Offering {
                    task: Task::Agentic,
                    protocol,
                    ..
                } = card
                else {
                    anyhow::bail!("incompatible offering");
                };
                ensure!(
                    matches!(
                        (protocol, definition.backend_id.as_str()),
                        (Protocol::OpenaiChat, "pi.openai_chat")
                            | (Protocol::OpenaiResponses, "pi.openai_responses")
                            | (Protocol::AnthropicMessages, "pi.anthropic_messages")
                    ),
                    "incompatible offering"
                );
            }
            for c in choices {
                sql::query("INSERT INTO agent_offering_shortlists VALUES($1,$2,$3,$4,$5,$6)")
                    .bind(owner)
                    .bind(&agent.id)
                    .bind(agent.revision)
                    .bind(&c.offering_id)
                    .bind(c.offering_revision)
                    .bind(c == default)
                    .execute(&mut *tx)
                    .await?;
            }
        });
        Ok(())
    }
    pub async fn select_offering(
        &self,
        owner: &str,
        agent: &Pin,
        selector: Selector<'_>,
    ) -> Result<Choice> {
        let rows:Vec<(String,i64,bool,String)>=read!(self,db,sql::query_as("SELECT s.offering_id,s.offering_revision,s.is_default,m.payload FROM agent_offering_shortlists s JOIN agents a ON a.owner_user_id=s.owner_user_id AND a.id=s.agent_id AND a.current_revision=s.agent_revision JOIN offerings o ON o.owner_user_id=s.owner_user_id AND o.id=s.offering_id AND o.revision=s.offering_revision JOIN models m ON m.owner_user_id=o.owner_user_id AND m.id=o.model_id AND m.revision=o.model_revision WHERE s.owner_user_id=$1 AND s.agent_id=$2 AND s.agent_revision=$3 AND NOT a.archived").bind(owner).bind(&agent.id).bind(agent.revision).fetch_all(&db.pool).await?);
        resolve(rows, selector)
    }
}
#[derive(Clone, Copy)]
pub enum Selector<'a> {
    Default,
    Exact(&'a Choice),
    Legacy(&'a str),
}
fn resolve(rows: Vec<(String, i64, bool, String)>, selector: Selector<'_>) -> Result<Choice> {
    let mut selected = None;
    for (offering_id, offering_revision, default, payload) in rows {
        let choice = Choice {
            offering_id,
            offering_revision,
        };
        let matches = match selector {
            Selector::Default => default,
            Selector::Exact(c) => *c == choice,
            Selector::Legacy(id) => {
                matches!(serde_json::from_str::<Card>(&payload)?,Card::Model{canonical_id,..} if canonical_id==id)
            }
        };
        if matches {
            ensure!(selected.is_none(), "ambiguous offering");
            selected = Some(choice);
        }
    }
    selected.context("stale or unauthorized offering")
}

impl Store {
    /// Bound each source independently. The Card broker rejects an overfull
    /// index before it computes any totals or pages from it.
    pub async fn supply_links(&self, owner: &str, facet: Facet) -> Result<Vec<(String, String)>> {
        let query = match facet {
            Facet::Provider => {
                "SELECT DISTINCT p.id,'account:'||m.account_id FROM providers p JOIN account_metadata m ON m.owner_user_id=p.owner_user_id AND m.vendor=p.provider_key WHERE p.owner_user_id=$1
                 UNION ALL SELECT provider_id,'offering:'||id FROM offerings o
                 WHERE owner_user_id=$1 AND revision=(SELECT MAX(revision) FROM offerings h WHERE h.owner_user_id=o.owner_user_id AND h.id=o.id)
                 ORDER BY 1,2 LIMIT 4097"
            }
            Facet::Model => {
                "SELECT model_id,'offering:'||id FROM offerings o WHERE owner_user_id=$1 AND revision=(SELECT MAX(revision) FROM offerings h WHERE h.owner_user_id=o.owner_user_id AND h.id=o.id) ORDER BY 1,2 LIMIT 4097"
            }
            Facet::Offering => {
                "SELECT s.offering_id,'agent:'||s.agent_id FROM agent_offering_shortlists s JOIN agents a ON a.owner_user_id=s.owner_user_id AND a.id=s.agent_id AND a.current_revision=s.agent_revision WHERE s.owner_user_id=$1 AND NOT a.archived ORDER BY 1,2 LIMIT 4097"
            }
        };
        Ok(read!(
            self,
            db,
            sql::query_as(query).bind(owner).fetch_all(&db.pool).await?
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolGrantTask {
    Apply,
    Embed,
}
impl ToolGrantTask {
    pub fn offering_task(self) -> Task {
        if self == Self::Apply {
            Task::Apply
        } else {
            Task::Embed
        }
    }
    pub fn required_protocol(self) -> Protocol {
        if self == Self::Apply {
            Protocol::OpenaiChat
        } else {
            Protocol::EmbeddingsV1
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewToolGrant {
    pub owner_confirmed: bool,
    pub agent: Pin,
    pub tool_id: String,
    pub tool_revision: i64,
    pub task: ToolGrantTask,
    pub offering: Pin,
    pub account_id: String,
    pub credential_generation: i64,
    pub entitlement_id: String,
    pub expires_at_ms: i64,
    pub cap_usd_micros: i64,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpecializedToolGrant {
    pub grant_id: String,
    pub agent: Pin,
    pub tool_id: String,
    pub tool_revision: i64,
    pub task: ToolGrantTask,
    pub offering: Pin,
    pub account_id: String,
    pub credential_generation: i64,
    pub entitlement_id: String,
    pub expires_at_ms: i64,
    pub cap_usd_micros: i64,
    pub spent_usd_micros: i64,
    pub held_usd_micros: i64,
    pub revoked: bool,
    pub created_at_ms: i64,
    pub revoked_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolGrantHoldRequest {
    pub operation_id: String,
    pub grant_id: String,
    pub agent: Pin,
    pub tool_id: String,
    pub tool_revision: i64,
    pub task: ToolGrantTask,
    pub offering: Pin,
    pub account_id: String,
    pub credential_generation: i64,
    pub entitlement_id: String,
    pub worst_case_usd_micros: Option<i64>,
    pub narrower_cap_usd_micros: Option<i64>,
    pub explicit_block: bool,
    pub now_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HoldState {
    Held,
    Uncertain,
    Settled,
    Released,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolGrantHold {
    pub operation_id: String,
    pub grant_id: String,
    pub task: ToolGrantTask,
    pub reserved_usd_micros: i64,
    pub settled_usd_micros: Option<i64>,
    pub state: HoldState,
    pub receipt_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolGrantSpendMeta {
    pub pricing_revision: i64,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolGrantSettlement {
    Settled {
        receipt_id: String,
        actual_usd_micros: i64,
        spend: Option<ToolGrantSpendMeta>,
    },
    Uncertain,
    ProvenNotDispatched,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomEndpointRecord {
    pub provider_key: String,
    pub revision: i64,
    pub label: String,
    pub base_url: String,
    pub origin: String,
    pub path: String,
    pub protocol: Protocol,
    pub credential_generation: i64,
    pub models: Vec<String>,
    pub descriptor_digest: String,
    pub created_at_ms: i64,
}

macro_rules! sql_enum {
    ($ty:ident, $err:literal, $($var:ident => $str:literal),+ $(,)?) => {
        impl $ty {
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$var => $str),+ }
            }
            fn parse(raw: &str) -> Result<Self> {
                match raw { $($str => Ok(Self::$var),)+ _ => anyhow::bail!($err) }
            }
        }
    };
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostProvenance {
    Reported,
    Estimated,
    Unknown,
}
sql_enum!(CostProvenance, "invalid cost provenance", Reported => "reported", Estimated => "estimated", Unknown => "unknown");
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BillingMode {
    ApiUsd,
    Subscription,
}
sql_enum!(BillingMode, "invalid billing mode", ApiUsd => "api_usd", Subscription => "subscription");
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChargeKind {
    Turn,
    Tool,
}
sql_enum!(ToolGrantTask, "invalid specialized tool task", Apply => "apply", Embed => "embed");
sql_enum!(HoldState, "invalid hold state", Held => "held", Uncertain => "uncertain", Settled => "settled", Released => "released");
sql_enum!(ChargeKind, "invalid charge kind", Turn => "turn", Tool => "tool");

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PassiveSpendRecord {
    pub receipt_id: String,
    pub contribution_key: String,
    pub account_id: String,
    pub entitlement_id: Option<String>,
    pub provider_key: Option<String>,
    pub offering_id: Option<String>,
    pub offering_revision: Option<i64>,
    pub model_id: Option<String>,
    pub runtime: Option<String>,
    pub agent_id: Option<String>,
    pub pricing_revision: Option<i64>,
    pub downstream_host: Option<String>,
    pub cost_provenance: CostProvenance,
    pub cost_usd_micros: Option<i64>,
    pub billing_mode: BillingMode,
    pub charge_kind: ChargeKind,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub recorded_at_ms: i64,
}

#[derive(sqlx::FromRow)]
struct GrantRow {
    grant_id: String,
    agent_id: String,
    agent_revision: i64,
    tool_id: String,
    tool_revision: i64,
    task: String,
    offering_id: String,
    offering_revision: i64,
    account_id: String,
    credential_generation: i64,
    entitlement_id: String,
    expires_at_ms: i64,
    cap_usd_micros: i64,
    spent_usd_micros: i64,
    held_usd_micros: i64,
    revoked: bool,
    created_at_ms: i64,
    revoked_at_ms: Option<i64>,
}

fn grant_from_row(row: GrantRow) -> Result<SpecializedToolGrant> {
    Ok(SpecializedToolGrant {
        grant_id: row.grant_id,
        agent: Pin {
            id: row.agent_id,
            revision: row.agent_revision,
        },
        tool_id: row.tool_id,
        tool_revision: row.tool_revision,
        task: ToolGrantTask::parse(&row.task)?,
        offering: Pin {
            id: row.offering_id,
            revision: row.offering_revision,
        },
        account_id: row.account_id,
        credential_generation: row.credential_generation,
        entitlement_id: row.entitlement_id,
        expires_at_ms: row.expires_at_ms,
        cap_usd_micros: row.cap_usd_micros,
        spent_usd_micros: row.spent_usd_micros,
        held_usd_micros: row.held_usd_micros,
        revoked: row.revoked,
        created_at_ms: row.created_at_ms,
        revoked_at_ms: row.revoked_at_ms,
    })
}

#[derive(sqlx::FromRow)]
struct SpendRow {
    receipt_id: String,
    contribution_key: String,
    account_id: String,
    entitlement_id: Option<String>,
    provider_key: Option<String>,
    offering_id: Option<String>,
    offering_revision: Option<i64>,
    model_id: Option<String>,
    runtime: Option<String>,
    agent_id: Option<String>,
    pricing_revision: Option<i64>,
    downstream_host: Option<String>,
    cost_provenance: String,
    cost_usd_micros: Option<i64>,
    billing_mode: String,
    charge_kind: String,
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    recorded_at_ms: i64,
}

fn valid_text(v: &str) -> bool {
    !v.is_empty() && v.len() <= 256 && !v.chars().any(char::is_control)
}
fn protocol_str(p: crate::supply_descriptor::Protocol) -> Result<&'static str> {
    use crate::supply_descriptor::Protocol as P;
    match p {
        P::OpenaiChat => Ok("openai_chat"),
        P::OpenaiResponses => Ok("openai_responses"),
        P::AnthropicMessages => Ok("anthropic_messages"),
        P::EmbeddingsV1 => anyhow::bail!("embeddings_v1 is not a custom inference protocol"),
    }
}
fn parse_protocol(raw: &str) -> Result<Protocol> {
    match raw {
        "openai_chat" => Ok(Protocol::OpenaiChat),
        "openai_responses" => Ok(Protocol::OpenaiResponses),
        "anthropic_messages" => Ok(Protocol::AnthropicMessages),
        _ => anyhow::bail!("invalid custom endpoint protocol"),
    }
}
const GRANT_COLS: &str = "grant_id,agent_id,agent_revision,tool_id,tool_revision,task,offering_id,offering_revision,account_id,credential_generation,entitlement_id,expires_at_ms,cap_usd_micros,spent_usd_micros,held_usd_micros,revoked,created_at_ms,revoked_at_ms";
fn for_update(is_pg: bool, sql: &str) -> String {
    if is_pg {
        format!("{sql} FOR UPDATE")
    } else {
        sql.to_owned()
    }
}

impl Store {
    /// Idempotently ingest catalog models and offerings in one transaction.
    /// Existing identical cards reuse their head pin; changed cards advance revision.
    pub async fn ingest_catalog_offerings(
        &self,
        owner: &str,
        provider: &Pin,
        entries: &[(Card, Card)],
    ) -> Result<Vec<Pin>> {
        ensure!(
            valid_text(owner) && !entries.is_empty() && entries.len() <= 2000,
            "invalid catalog ingest batch"
        );
        let mut pins = Vec::with_capacity(entries.len());
        write!(self, tx, {
            let mut models_map: BTreeMap<String, (Pin, Card)> = BTreeMap::new();
            let model_rows: Vec<(String, i64, String)> = sql::query_as(
                "SELECT id,revision,payload FROM models c WHERE owner_user_id=$1 AND revision=(SELECT MAX(revision) FROM models h WHERE h.owner_user_id=c.owner_user_id AND h.id=c.id)",
            ).bind(owner).fetch_all(&mut *tx).await?;
            for (id, revision, payload) in model_rows {
                let card: Card = serde_json::from_str(&payload)?;
                if let Card::Model { canonical_id, .. } = &card {
                    models_map.insert(canonical_id.clone(), (Pin { id, revision }, card));
                }
            }
            let mut offers_map: BTreeMap<String, (Pin, Card)> = BTreeMap::new();
            let offer_rows: Vec<(String, i64, String)> = sql::query_as(
                "SELECT id,revision,payload FROM offerings c WHERE owner_user_id=$1 AND provider_id=$2 AND revision=(SELECT MAX(revision) FROM offerings h WHERE h.owner_user_id=c.owner_user_id AND h.id=c.id)",
            ).bind(owner).bind(&provider.id).fetch_all(&mut *tx).await?;
            for (id, revision, payload) in offer_rows {
                let card: Card = serde_json::from_str(&payload)?;
                if let Card::Offering { remote_id, .. } = &card {
                    offers_map.insert(remote_id.clone(), (Pin { id, revision }, card));
                }
            }
            for (model_card, offer_template) in entries {
                ensure!(
                    model_card.validate()? as u8 == Facet::Model as u8,
                    "expected model"
                );
                let Card::Model { canonical_id, .. } = model_card else {
                    anyhow::bail!("expected model");
                };
                let model_pin = match models_map.get(canonical_id) {
                    Some((pin, old)) if old == model_card => pin.clone(),
                    old => {
                        let (id, rev) = old.map_or_else(
                            || (short_id::mint_m("mdl"), 1),
                            |(p, _)| (p.id.clone(), p.revision + 1),
                        );
                        sql::query("INSERT INTO models VALUES($1,$2,$3,$4)")
                            .bind(owner)
                            .bind(&id)
                            .bind(rev)
                            .bind(serde_json::to_string(model_card)?)
                            .execute(&mut *tx)
                            .await?;
                        let pin = Pin { id, revision: rev };
                        models_map.insert(canonical_id.clone(), (pin.clone(), model_card.clone()));
                        pin
                    }
                };
                let mut offer_card = offer_template.clone();
                let Card::Offering {
                    provider: p_slot,
                    model: m_slot,
                    remote_id,
                    ..
                } = &mut offer_card
                else {
                    anyhow::bail!("expected offering");
                };
                *p_slot = provider.clone();
                *m_slot = model_pin.clone();
                let remote_key = remote_id.clone();
                offer_card.validate()?;
                let offer_pin = match offers_map.get(&remote_key) {
                    Some((pin, old)) if old == &offer_card => pin.clone(),
                    old => {
                        let (id, rev) = old.map_or_else(
                            || (short_id::mint_m("off"), 1),
                            |(p, _)| (p.id.clone(), p.revision + 1),
                        );
                        sql::query("INSERT INTO offerings VALUES($1,$2,$3,$4,$5,$6,$7,$8)")
                            .bind(owner)
                            .bind(&id)
                            .bind(rev)
                            .bind(&provider.id)
                            .bind(provider.revision)
                            .bind(&model_pin.id)
                            .bind(model_pin.revision)
                            .bind(serde_json::to_string(&offer_card)?)
                            .execute(&mut *tx)
                            .await?;
                        let pin = Pin { id, revision: rev };
                        offers_map.insert(remote_key, (pin.clone(), offer_card));
                        pin
                    }
                };
                pins.push(offer_pin);
            }
        });
        Ok(pins)
    }

    /// Page latest offering revisions with optional Provider and Task filters.
    pub async fn page_offerings(
        &self,
        owner: &str,
        provider_id: Option<&str>,
        task_filter: Option<Task>,
        after: &str,
        limit: u16,
    ) -> Result<Vec<(Pin, Card)>> {
        ensure!((1..=100).contains(&limit), "page size");
        let mut cursor = after.to_owned();
        let mut out = Vec::new();
        let target = usize::from(limit);
        let q = "SELECT id,revision,payload FROM offerings c WHERE owner_user_id=$1 AND ($2 IS NULL OR provider_id=$2) AND id>$3 AND revision=(SELECT MAX(revision) FROM offerings h WHERE h.owner_user_id=c.owner_user_id AND h.id=c.id) ORDER BY id LIMIT $4";
        while out.len() < target {
            let batch: Vec<(String, i64, String)> = read!(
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
                let card: Card = serde_json::from_str(&payload)?;
                if let Some(expected_task) = task_filter {
                    let Card::Offering { task, .. } = &card else {
                        anyhow::bail!("invalid offering row");
                    };
                    if *task != expected_task {
                        continue;
                    }
                }
                out.push((Pin { id, revision }, card));
                if out.len() == target {
                    break;
                }
            }
        }
        Ok(out)
    }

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

    pub async fn load_tool_grant(
        &self,
        owner: &str,
        grant_id: &str,
    ) -> Result<SpecializedToolGrant> {
        let q = format!(
            "SELECT {GRANT_COLS} FROM specialized_tool_grants WHERE owner_user_id=$1 AND grant_id=$2"
        );
        grant_from_row(read!(
            self,
            db,
            sql::query_as(&q)
                .bind(owner)
                .bind(grant_id)
                .fetch_one(&db.pool)
                .await?
        ))
    }

    pub async fn list_tool_grants(&self, owner: &str) -> Result<Vec<SpecializedToolGrant>> {
        let q = format!(
            "SELECT {GRANT_COLS} FROM specialized_tool_grants WHERE owner_user_id=$1 ORDER BY created_at_ms DESC, grant_id ASC"
        );
        let rows: Vec<GrantRow> = read!(
            self,
            db,
            sql::query_as(&q).bind(owner).fetch_all(&db.pool).await?
        );
        rows.into_iter().map(grant_from_row).collect()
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
        let reg_sql = for_update(
            is_pg,
            "SELECT value FROM provider_account_registries WHERE owner_user_id=$1",
        );
        let grant_sql = for_update(
            is_pg,
            &format!(
                "SELECT {GRANT_COLS} FROM specialized_tool_grants WHERE owner_user_id=$1 AND grant_id=$2"
            ),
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
            let registry: super::provider_accounts::Registry = serde_json::from_str(&reg_raw)?;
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
            let grant = grant_from_row(
                sql::query_as(&grant_sql)
                    .bind(owner)
                    .bind(&req.grant_id)
                    .fetch_one(&mut *tx)
                    .await?,
            )?;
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
        let hold_sql = for_update(
            is_pg,
            "SELECT grant_id,reserved_usd_micros,state,receipt_id,settled_usd_micros FROM specialized_tool_holds WHERE owner_user_id=$1 AND operation_id=$2",
        );
        let grant_sql = for_update(
            is_pg,
            "SELECT agent_id,offering_id,offering_revision,account_id,entitlement_id FROM specialized_tool_grants WHERE owner_user_id=$1 AND grant_id=$2",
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
        let r: (String, String, String, i64, Option<i64>, String, Option<String>, i64, i64) = read!(
            self,
            db,
            sql::query_as("SELECT operation_id,grant_id,task,reserved_usd_micros,settled_usd_micros,state,receipt_id,created_at_ms,updated_at_ms FROM specialized_tool_holds WHERE owner_user_id=$1 AND operation_id=$2")
                .bind(owner).bind(op_id).fetch_one(&db.pool).await?
        );
        Ok(ToolGrantHold {
            operation_id: r.0,
            grant_id: r.1,
            task: ToolGrantTask::parse(&r.2)?,
            reserved_usd_micros: r.3,
            settled_usd_micros: r.4,
            state: HoldState::parse(&r.5)?,
            receipt_id: r.6,
            created_at_ms: r.7,
            updated_at_ms: r.8,
        })
    }

    pub async fn custom_endpoint_head(
        &self,
        owner: &str,
        key: &str,
    ) -> Result<Option<(i64, String, i64)>> {
        Ok(read!(
            self,
            db,
            sql::query_as("SELECT revision,origin,credential_generation FROM custom_endpoints WHERE owner_user_id=$1 AND provider_key=$2 ORDER BY revision DESC LIMIT 1")
                .bind(owner).bind(key).fetch_optional(&db.pool).await?
        ))
    }

    /// Persist a Tier 3 Custom Endpoint revision. Changing origin requires both
    /// explicit owner confirmation and a strictly newer credential generation.
    pub async fn bind_custom_endpoint(
        &self,
        owner: &str,
        expected_revision: i64,
        verified: &crate::supply_descriptor::Verified,
        credential_generation: i64,
        owner_confirmed_origin_change: bool,
        now_ms: i64,
    ) -> Result<CustomEndpointRecord> {
        ensure!(
            verified.is_custom()
                && valid_text(owner)
                && expected_revision >= 0
                && credential_generation > 0
                && now_ms > 0,
            "invalid custom endpoint binding"
        );
        let next_revision = expected_revision
            .checked_add(1)
            .context("revision overflow")?;
        ensure!(
            i64::try_from(verified.revision())? == next_revision,
            "custom endpoint revision conflict"
        );
        let base_url = verified.endpoint(None)?.to_string();
        let protocol = protocol_str(verified.protocol())?;
        let models_json = serde_json::to_string(verified.models())?;
        write!(self, tx, {
            let current: i64 = sql::query_scalar(
                "SELECT COALESCE(MAX(revision),0) FROM custom_endpoints WHERE owner_user_id=$1 AND provider_key=$2",
            ).bind(owner).bind(verified.key()).fetch_one(&mut *tx).await?;
            ensure!(current == expected_revision, "custom endpoint CAS conflict");
            if expected_revision > 0 {
                let (prior_origin, prior_gen): (String, i64) = sql::query_as(
                    "SELECT origin,credential_generation FROM custom_endpoints WHERE owner_user_id=$1 AND provider_key=$2 AND revision=$3",
                ).bind(owner).bind(verified.key()).bind(expected_revision).fetch_one(&mut *tx).await?;
                if prior_origin != verified.origin() {
                    ensure!(
                        owner_confirmed_origin_change,
                        "origin change requires explicit owner confirmation"
                    );
                    ensure!(
                        credential_generation > prior_gen,
                        "origin change requires fresh credential binding"
                    );
                }
            }
            sql::query("INSERT INTO custom_endpoints(owner_user_id,provider_key,revision,label,base_url,origin,path,protocol,credential_generation,models_json,descriptor_digest,created_at_ms) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)")
                .bind(owner).bind(verified.key()).bind(next_revision).bind(verified.label())
                .bind(&base_url).bind(verified.origin()).bind(verified.path()).bind(protocol)
                .bind(credential_generation).bind(&models_json).bind(verified.digest()).bind(now_ms)
                .execute(&mut *tx).await?;
        });
        self.load_custom_endpoint(owner, verified.key(), next_revision)
            .await
    }

    pub async fn load_custom_endpoint(
        &self,
        owner: &str,
        provider_key: &str,
        revision: i64,
    ) -> Result<CustomEndpointRecord> {
        let r: (String, i64, String, String, String, String, String, i64, String, String, i64) = read!(
            self,
            db,
            sql::query_as("SELECT provider_key,revision,label,base_url,origin,path,protocol,credential_generation,models_json,descriptor_digest,created_at_ms FROM custom_endpoints WHERE owner_user_id=$1 AND provider_key=$2 AND revision=$3")
                .bind(owner).bind(provider_key).bind(revision).fetch_one(&db.pool).await?
        );
        Ok(CustomEndpointRecord {
            provider_key: r.0,
            revision: r.1,
            label: r.2,
            base_url: r.3,
            origin: r.4,
            path: r.5,
            protocol: parse_protocol(&r.6)?,
            credential_generation: r.7,
            models: serde_json::from_str(&r.8)?,
            descriptor_digest: r.9,
            created_at_ms: r.10,
        })
    }

    /// Append a passive spend contribution keyed by (owner, receipt, contribution).
    /// Retries deduplicate cleanly; Unknown provenance never persists $0.
    pub async fn append_passive_spend(&self, owner: &str, r: &PassiveSpendRecord) -> Result<bool> {
        ensure!(
            valid_text(owner)
                && valid_text(&r.receipt_id)
                && valid_text(&r.contribution_key)
                && valid_text(&r.account_id)
                && r.recorded_at_ms > 0,
            "invalid passive spend record"
        );
        ensure!(
            match r.cost_provenance {
                CostProvenance::Unknown => r.cost_usd_micros.is_none(),
                CostProvenance::Reported | CostProvenance::Estimated => {
                    r.cost_usd_micros.is_some_and(|v| v >= 0)
                }
            },
            "invalid passive spend cost provenance"
        );
        let inserted;
        write!(self, tx, {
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
        let rows: Vec<SpendRow> = read!(
            self,
            db,
            sql::query_as("SELECT receipt_id,contribution_key,account_id,entitlement_id,provider_key,offering_id,offering_revision,model_id,runtime,agent_id,pricing_revision,downstream_host,cost_provenance,cost_usd_micros,billing_mode,charge_kind,input_tokens,output_tokens,recorded_at_ms FROM passive_spend_ledger WHERE owner_user_id=$1 ORDER BY recorded_at_ms DESC, receipt_id ASC, contribution_key ASC LIMIT $2")
                .bind(owner).bind(i64::from(limit)).fetch_all(&db.pool).await?
        );
        rows.into_iter()
            .map(|r| {
                Ok(PassiveSpendRecord {
                    receipt_id: r.receipt_id,
                    contribution_key: r.contribution_key,
                    account_id: r.account_id,
                    entitlement_id: r.entitlement_id,
                    provider_key: r.provider_key,
                    offering_id: r.offering_id,
                    offering_revision: r.offering_revision,
                    model_id: r.model_id,
                    runtime: r.runtime,
                    agent_id: r.agent_id,
                    pricing_revision: r.pricing_revision,
                    downstream_host: r.downstream_host,
                    cost_provenance: CostProvenance::parse(&r.cost_provenance)?,
                    cost_usd_micros: r.cost_usd_micros,
                    billing_mode: BillingMode::parse(&r.billing_mode)?,
                    charge_kind: ChargeKind::parse(&r.charge_kind)?,
                    input_tokens: r.input_tokens,
                    output_tokens: r.output_tokens,
                    recorded_at_ms: r.recorded_at_ms,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn supply_catalog_cas_and_owner_scope() -> Result<()> {
        let root = tempfile::tempdir()?;
        let store = Store::connect("sqlite::memory:", root.path().join("artifacts")).await?;
        store.migrate().await?;
        let model = Card::Model {
            canonical_id: "deepseek".into(),
            maker: "deepseek".into(),
            lineage: Lineage::Exact,
        };
        let first = store.append_supply("o", None, &model).await?;
        let next = store.append_supply("o", Some(&first), &model).await?;
        assert!(
            store
                .append_supply("o", Some(&first), &model)
                .await
                .is_err()
        );
        assert!(store.append_supply("x", Some(&next), &model).await.is_err());
        assert_eq!(
            store.supply_cards("o", Facet::Model, "", 1).await?,
            vec![(next, model.clone())]
        );
        let provider = store
            .append_supply(
                "o",
                None,
                &Card::Provider {
                    provider_key: "deepseek".into(),
                    label: "DeepSeek".into(),
                    descriptor_digest: "a".repeat(64),
                    endpoint: "https://api.deepseek.com".into(),
                },
            )
            .await?;
        let provider_id = provider.id.clone();
        let offering = Card::Offering {
            provider,
            model: first,
            remote_id: "deepseek-chat".into(),
            endpoint: "/chat/completions".into(),
            protocol: Protocol::OpenaiChat,
            task: Task::Agentic,
            data_policy: "standard".into(),
            context_window: 4096,
            pricing_revision: 1,
            capabilities: BTreeMap::new(),
            serving_hosts: Vec::new(),
        };
        assert!(store.append_supply("x", None, &offering).await.is_err());
        let first_offer = store.append_supply("o", None, &offering).await?;
        store
            .append_supply("o", Some(&first_offer), &offering)
            .await?;
        assert_eq!(
            store.supply_links("o", Facet::Provider).await?,
            vec![(provider_id, format!("offering:{}", first_offer.id))]
        );
        assert!(store.supply_links("x", Facet::Provider).await?.is_empty());
        let raw = serde_json::to_string(&model)?;
        let rows = vec![
            ("one".into(), 1, true, raw.clone()),
            ("two".into(), 1, false, raw),
        ];
        assert!(resolve(rows.clone(), Selector::Legacy("deepseek")).is_err());
        let mut choice = resolve(rows.clone(), Selector::Default)?;
        assert_eq!(choice.offering_id, "one");
        choice.offering_revision += 1;
        assert!(resolve(rows, Selector::Exact(&choice)).is_err());
        Ok(())
    }
}
