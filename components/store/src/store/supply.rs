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
