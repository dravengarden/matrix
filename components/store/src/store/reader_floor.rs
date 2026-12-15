//! Read-only projections. Absence is distinct from corrupt or incomplete evidence.
use super::{StorageBackend, Store, observed_sql as sql, provider_accounts::Registry};
use anyhow::{Context as _, Result, ensure};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::BTreeSet;

macro_rules! one {
    ($store:expr, $ty:ty, $query:expr, $($value:expr),+) => {{
        match &$store.backend {
            StorageBackend::Postgres(db) => sql::query_as::<_, $ty>($query)$(.bind($value))+.fetch_optional(&db.pool).await?,
            StorageBackend::Sqlite(db) => sql::query_as::<_, $ty>($query)$(.bind($value))+.fetch_optional(&db.pool).await?,
        }
    }}
}

#[derive(Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct AccountMetadata {
    pub vendor: String,
    pub kind: String,
    pub credential_schema: String,
    pub custody: String,
    pub credential_lifecycle: String,
    pub identity_version: i64,
    pub identity_scope: String,
    pub fingerprint: Option<String>,
    /// Owner choice (`deny`|`allow`); `None` uses the kind default.
    pub agent_initiated_use: Option<String>,
    registry: String,
}

#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AgentRevision {
    /// Strict predecessor decoders reject unknown fields. This marker is
    /// sticky across edits, including saves through the legacy editor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_policy_schema: Option<u8>,
    pub runtime: String,
    pub backend_id: String,
    pub account_id: String,
    pub model: Value,
    pub effort: Value,
    pub override_policy: Map<String, Value>,
    pub placement: Map<String, Value>,
    /// Legacy empty vectors mean implicit defaults. Explicit deny-all must
    /// survive round trips and be unreadable to the predecessor.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub explicit_empty_tools: bool,
    pub tools: Vec<String>,
    pub mcp_bindings: Vec<String>,
    pub skills: Vec<String>,
    pub budgets: Map<String, Value>,
    pub concurrency: u32,
    pub roles: Vec<String>,
    pub unattended_eligible: bool,
}

/// Fields used to decide Agent index membership and compute the portable
/// definition revision. No placement, permissions, bindings or budgets.
#[derive(sqlx::FromRow)]
pub struct AgentDecision {
    pub id: String,
    pub name: String,
    pub archived: bool,
    pub runtime: String,
    pub backend: String,
    pub account: String,
    pub preset: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub tools: String,
    pub skills: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Agent {
    pub slug: Option<String>,
    pub alias_of: Option<String>,
    pub name: String,
    pub archived: bool,
    pub current_revision: i64,
    pub definition: AgentRevision,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct RouteOverlay {
    pub version: u32,
    pub allowed_models: Vec<String>,
}
impl RouteOverlay {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1
                && !self.allowed_models.is_empty()
                && valid_list(&self.allowed_models),
            "unsupported route overlay"
        );
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Route {
    pub revision: i64,
    pub overlay: Option<RouteOverlay>,
    pub role: String,
    pub class: String,
    pub agent_ids: Vec<String>,
    pub pins: Option<std::collections::BTreeMap<String, i64>>,
}

#[derive(Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct Snapshot {
    pub agent_id: String,
    pub agent_revision: i64,
    pub schema_version: i64,
    pub payload: String,
    pub digest: String,
}

#[derive(Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct SessionScope {
    pub agent_id: Option<String>,
    pub agent_revision: Option<i64>,
    pub backend_id: Option<String>,
}

fn valid_backend(id: &str) -> bool {
    if matches!(
        id,
        "pi.openai_chat" | "pi.openai_responses" | "pi.anthropic_messages"
    ) {
        return true;
    }
    if id.starts_with("pi.") {
        return false;
    }
    let mut parts = id.split('.');
    let slug = |s: &str| {
        !s.is_empty()
            && s.len() <= 128
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    parts.next().is_some_and(slug) && parts.next().is_some_and(slug) && parts.next().is_none()
}

fn valid_list(items: &[String]) -> bool {
    items.iter().all(|s| !s.trim().is_empty())
        && items.iter().collect::<BTreeSet<_>>().len() == items.len()
}

impl AgentRevision {
    pub fn tool_ceiling(&self) -> Option<BTreeSet<String>> {
        (self.explicit_empty_tools || !self.tools.is_empty())
            .then(|| self.tools.iter().cloned().collect())
    }
    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.required_policy_schema.is_none_or(|v| v == 1)
                && valid_backend(&self.backend_id)
                && self
                    .backend_id
                    .split_once('.')
                    .is_some_and(|(runtime, _)| runtime == self.runtime)
                && !self.account_id.is_empty()
                && self.concurrency > 0
                && [&self.model, &self.effort]
                    .iter()
                    .all(|v| v.is_null() || v.as_str().is_some_and(|s| !s.is_empty()))
                && [&self.tools, &self.mcp_bindings, &self.skills, &self.roles]
                    .iter()
                    .all(|v| valid_list(v)),
            "invalid agent revision"
        );
        Ok(())
    }
}

impl Store {
    pub async fn account_metadata(
        &self,
        owner: &str,
        account: &str,
    ) -> Result<Option<AccountMetadata>> {
        let Some(row) = one!(
            self,
            AccountMetadata,
            "SELECT m.*, r.value AS registry FROM account_metadata m LEFT JOIN provider_account_registries r ON r.owner_user_id=m.owner_user_id WHERE m.owner_user_id=$1 AND m.account_id=$2",
            owner,
            account
        ) else {
            return Ok(None);
        };
        let registry: Registry = serde_json::from_str(&row.registry)?;
        let mut matches = registry
            .accounts
            .iter()
            .filter(|a| a.id.as_str() == account);
        let member = matches.next().context("orphan account metadata")?;
        let expected = match row.identity_version {
            1 => &member.provider_id,
            2 => &row.credential_schema,
            _ => anyhow::bail!("unsupported account identity version"),
        };
        ensure!(
            matches.next().is_none()
                && !member.id.is_default()
                && !row.vendor.is_empty()
                && !row.credential_schema.is_empty()
                && &row.identity_scope == expected
                && row.fingerprint.as_ref().is_none_or(|s| !s.is_empty())
                && row
                    .agent_initiated_use
                    .as_deref()
                    .is_none_or(|v| v == "deny" || v == "allow"),
            "inconsistent account metadata"
        );
        Ok(Some(row))
    }

    pub async fn agent_revision(
        &self,
        owner: &str,
        id: &str,
        revision: i64,
    ) -> Result<Option<AgentRevision>> {
        let Some((version, payload)) = one!(
            self,
            (i64, String),
            "SELECT schema_version,payload FROM agent_revisions WHERE owner_user_id=$1 AND agent_id=$2 AND revision=$3",
            owner,
            id,
            revision
        ) else {
            return Ok(None);
        };
        ensure!(version == 1 && revision > 0, "unsupported agent revision");
        let r: AgentRevision = serde_json::from_str(&payload)?;
        r.validate()?;
        Ok(Some(r))
    }

    pub async fn agent(&self, owner: &str, id: &str) -> Result<Option<Agent>> {
        self.agent_at_revision(owner, id, None).await
    }

    /// Resolve a historical binding under the current owner and archive fence.
    /// The mutable name belongs to the head, the definition to the selected revision.
    pub async fn agent_at_revision(
        &self,
        owner: &str,
        id: &str,
        pin: Option<i64>,
    ) -> Result<Option<Agent>> {
        let Some((name, archived, current_revision, slug, alias_of)) = one!(
            self,
            (String, bool, i64, Option<String>, Option<String>),
            "SELECT name,archived,current_revision,slug,alias_of FROM agents WHERE owner_user_id=$1 AND id=$2",
            owner,
            id
        ) else {
            return Ok(None);
        };
        ensure!(!name.trim().is_empty(), "missing agent name");
        let current_revision = pin.unwrap_or(current_revision);
        let definition = self
            .agent_revision(owner, id, current_revision)
            .await?
            .context("missing agent revision")?;
        Ok(Some(Agent {
            slug,
            alias_of,
            name,
            archived,
            current_revision,
            definition,
        }))
    }

    pub async fn agent_route(&self, owner: &str, id: &str) -> Result<Option<Route>> {
        let Some((role, class, version, json, pins, revision, overlay)) = one!(
            self,
            (
                String,
                String,
                i64,
                String,
                Option<String>,
                i64,
                Option<String>
            ),
            "SELECT role,class,schema_version,agent_ids,pinned_revisions,revision,overlay FROM routes WHERE owner_user_id=$1 AND id=$2",
            owner,
            id
        ) else {
            return Ok(None);
        };
        let agent_ids: Vec<String> = serde_json::from_str(&json)?;
        ensure!(
            revision > 0
                && ((version == 1 && overlay.is_none()) || (version == 2 && overlay.is_some()))
                && !role.is_empty()
                && !class.is_empty()
                && !agent_ids.is_empty()
                && valid_list(&agent_ids),
            "invalid route"
        );
        let pins: Option<std::collections::BTreeMap<String, i64>> =
            pins.as_deref().map(serde_json::from_str).transpose()?;
        for agent in &agent_ids {
            if let Some(pins) = &pins {
                ensure!(
                    pins.len() == agent_ids.len()
                        && self
                            .agent_revision(owner, agent, *pins.get(agent).context("missing pin")?)
                            .await?
                            .is_some(),
                    "stale route pin"
                );
            } else {
                self.agent(owner, agent)
                    .await?
                    .context("dangling route member")?;
            }
        }
        let overlay: Option<RouteOverlay> =
            overlay.as_deref().map(serde_json::from_str).transpose()?;
        if let Some(o) = &overlay {
            o.validate()?;
        }
        Ok(Some(Route {
            revision,
            overlay,
            role,
            class,
            agent_ids,
            pins,
        }))
    }

    pub async fn binding_snapshot(&self, owner: &str, id: &str) -> Result<Option<Snapshot>> {
        let Some(row) = one!(
            self,
            Snapshot,
            "SELECT * FROM binding_snapshots WHERE owner_user_id=$1 AND id=$2",
            owner,
            id
        ) else {
            return Ok(None);
        };
        let data: Value = serde_json::from_str(&row.payload)?;
        ensure!(
            row.schema_version == 1
                && data["schema"] == 1
                && data["owner_user_id"] == owner
                && data["agent_id"] == row.agent_id
                && data["agent_revision"] == row.agent_revision
                && data["placement"].is_object()
                && row
                    .digest
                    .strip_prefix("sha256:")
                    .is_some_and(|hex| hex.len() == 64
                        && hex
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())),
            "invalid binding snapshot"
        );
        self.agent_revision(owner, &row.agent_id, row.agent_revision)
            .await?
            .context("dangling snapshot revision")?;
        Ok(Some(row))
    }

    /// The source revision is presentation metadata only. Approval and launch
    /// always use the digest-bound R2 revision returned by `automation_binding`.
    pub async fn automation_agent_source(
        &self,
        owner: &str,
        revision: &str,
    ) -> Result<Option<(String, i64)>> {
        let Some(snapshot) = self.automation_binding(owner, revision).await? else {
            return Ok(None);
        };
        let (source,)=one!(self,(Option<i64>,),"SELECT source_agent_revision FROM automation_revision_bindings WHERE owner_user_id=$1 AND revision_id=$2",owner,revision).context("missing binding")?;
        let source = source.unwrap_or(snapshot.agent_revision);
        self.agent_revision(owner, &snapshot.agent_id, source)
            .await?
            .context("missing Agent source")?;
        Ok(Some((snapshot.agent_id, source)))
    }

    pub async fn automation_binding(
        &self,
        owner: &str,
        revision: &str,
    ) -> Result<Option<Snapshot>> {
        let Some((
            binding_owner,
            revision_owner,
            automation_owner,
            automation,
            snapshot,
            version,
            digest,
        )) = one!(
            self,
            (String, String, String, String, String, i64, String),
            "SELECT b.owner_user_id,r.owner_user_id,a.owner_user_id,a.id,b.snapshot_id,b.digest_version,b.snapshot_digest FROM automation_revision_bindings b LEFT JOIN automation_revisions r ON r.id=b.revision_id LEFT JOIN automations a ON a.id=r.automation_id WHERE b.revision_id=$1",
            revision
        )
        else {
            return Ok(None);
        };
        ensure!(
            binding_owner == owner
                && revision_owner == owner
                && automation_owner == owner
                && version == 2,
            "invalid automation binding owner or version"
        );
        let row = self
            .binding_snapshot(owner, &snapshot)
            .await?
            .context("dangling automation binding")?;
        let data: Value = serde_json::from_str(&row.payload)?;
        ensure!(
            row.digest == digest
                && data["revision_id"] == revision
                && data["automation_id"] == automation,
            "automation snapshot mismatch"
        );
        Ok(Some(row))
    }

    pub async fn session_agent_scope(
        &self,
        session: &str,
        number: i32,
    ) -> Result<Option<SessionScope>> {
        self.frozen_policy(session).await?;
        let row = one!(
            self,
            SessionScope,
            "SELECT agent_id,agent_revision,backend_id FROM session_agents WHERE session_id=$1 AND agent_no=$2",
            session,
            number
        );
        if let Some(s) = &row {
            ensure!(
                s.agent_id.is_some() == s.agent_revision.is_some()
                    && s.agent_id.as_ref().is_none_or(|id| !id.is_empty())
                    && s.agent_revision
                        .is_none_or(|n| n > 0 && s.backend_id.is_some())
                    && s.backend_id.as_deref().is_none_or(valid_backend),
                "partial session agent scope"
            );
        }
        Ok(row)
    }
}
