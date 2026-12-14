//! Owner-scoped Agent heads. A committed head always names an immutable revision.
use super::{
    StorageBackend, Store,
    automations::Restage,
    observed_sql as sql,
    provider_accounts::Account,
    reader_floor::{Agent, AgentRevision},
};
use anyhow::{Context as _, Result, ensure};

macro_rules! both {
    ($store:expr, $db:ident, $body:block) => {
        match &$store.backend {
            StorageBackend::Postgres($db) => $body,
            StorageBackend::Sqlite($db) => $body,
        }
    };
}

pub mod replacement;
pub mod stable;
pub struct AgentChange<'a> {
    pub id: &'a str,
    pub expected: i64,
    pub operation: &'a str,
    pub session: Option<&'a str>,
    pub commit: super::portolan::BlueprintCommit<'a>,
    pub fields: &'a serde_json::Value,
    pub defaults: &'a AgentRevision,
}
enum Write<'a> {
    Adopt(i64, &'a [super::policy_profiles::registry::Selection]),
    Blueprint(AgentChange<'a>),
    Stable(String),
    Rename(i64, String),
    Create(Option<&'a str>),
    Edit(i64, bool, Option<&'a [Restage]>),
}

impl Account {
    pub fn metadata_lifecycle(&self) -> &'static str {
        if self.revoking {
            "revoking"
        } else if self.identity_fingerprint.is_some() || self.portable_credentials {
            "ready"
        } else {
            "unset"
        }
    }
}

fn validate_name(owner: &str, name: &str) -> Result<()> {
    ensure!(
        !owner.is_empty()
            && super::provider_accounts::label_valid(name)
            && name.trim() == name
            && !name.contains('@'),
        "invalid_agent_name"
    );
    Ok(())
}

fn next_revision(edit: Option<(i64, bool)>) -> Result<i64> {
    let revision = edit
        .map_or(0, |e| e.0)
        .checked_add(1)
        .context("revision exhausted")?;
    ensure!(revision < 4_503_599_627_370_496, "revision exhausted");
    Ok(revision)
}

struct Prepared<'a> {
    edit: Option<(i64, bool)>,
    source: Option<&'a str>,
    plans: Option<&'a [Restage]>,
    slug: Option<String>,
    blueprint: Option<AgentChange<'a>>,
    selections: Option<&'a [super::policy_profiles::registry::Selection]>,
}
impl<'a> Write<'a> {
    fn prepare(self) -> Prepared<'a> {
        let mut blueprint = None;
        let mut selections = None;
        let mut slug = None;
        let (edit, source, plans) = match self {
            Write::Adopt(expected, set) => {
                selections = Some(set);
                (Some((expected, false)), None, None)
            }
            Write::Blueprint(change) => {
                let expected = change.expected;
                let archive = change.fields["delete"] == true;
                blueprint = Some(change);
                (Some((expected, archive)), None, Some(&[] as &[Restage]))
            }
            Write::Rename(expected, value) => {
                slug = Some(value);
                (Some((expected, false)), None, None)
            }
            Write::Stable(value) => {
                slug = Some(value);
                (None, None, None)
            }
            Write::Create(key) => (None, key, None),
            Write::Edit(expected, archive, plans) => (Some((expected, archive)), None, plans),
        };
        Prepared {
            edit,
            source,
            plans,
            slug,
            blueprint,
            selections,
        }
    }
}
impl Store {
    /// Dual-write a representable narrowing under the Agent revision CAS.
    pub async fn adopt_resources(
        &self,
        owner: &str,
        id: &str,
        expected: i64,
        set: &[super::policy_profiles::registry::Selection],
    ) -> Result<i64> {
        let agent = self.agent(owner, id).await?.context("agent_not_found")?;
        ensure!(
            expected == agent.current_revision && !agent.archived,
            "agent_conflict"
        );
        let mut definition = agent.definition;
        let previous = self.agent_resources(owner, id, expected).await?;
        ensure!(
            set.len() != previous.len() || !previous.iter().all(|b| set.contains(&b.selection)),
            "resource_conflict"
        );
        let mut combined = super::policy_profiles::EffectivePolicy::default();
        for pin in set.iter().filter(|p| p.id.starts_with("pol-")) {
            let (head, mut policy) = if let Some(old) =
                previous.iter().find(|b| b.selection == *pin)
            {
                let super::policy_profiles::registry::Resource::Profile(p) = &old.definition else {
                    anyhow::bail!("invalid_profile")
                };
                (pin.revision, p.clone())
            } else {
                self.profile_head(owner, &pin.id).await?
            };
            ensure!(pin.revision == head, "resource_conflict");
            if let Some(limits) = &pin.constraints {
                policy.restrict(limits);
            }
            combined.restrict(&policy);
        }
        let concurrency = combined.concurrency.context("rollback_mismatch")?;
        ensure!(
            concurrency > 0 && concurrency <= definition.concurrency,
            "profile_widening"
        );
        definition.concurrency = concurrency;
        if definition.tools.is_empty()
            && combined
                .tools
                .as_ref()
                .is_some_and(std::collections::BTreeSet::is_empty)
        {
            definition.explicit_empty_tools = true;
        }
        self.project_additions(owner, &mut definition, &previous, set)
            .await?;
        Ok(self
            .write_agent(
                owner,
                id,
                &agent.name,
                &definition,
                Write::Adopt(expected, set),
            )
            .await?
            .0)
    }
    pub async fn revise_agent_with_automations(
        &self,
        owner: &str,
        id: &str,
        expected: i64,
        name: &str,
        definition: &AgentRevision,
        plans: &[Restage],
    ) -> Result<Vec<String>> {
        Ok(self
            .write_agent(
                owner,
                id,
                name,
                definition,
                Write::Edit(expected, false, Some(plans)),
            )
            .await?
            .1)
    }

    pub async fn agent_owners(&self) -> Result<Vec<String>> {
        Ok(both!(self, db, {
            sql::query_scalar(
                "SELECT owner_user_id FROM provider_account_registries ORDER BY owner_user_id",
            )
            .fetch_all(&db.pool)
            .await?
        }))
    }

    pub async fn backfill_account_metadata(
        &self,
        owner: &str,
        id: &crate::provider_account::ProviderAccountId,
        provider: &str,
        method: &cowboy_provider_sdk::backend::BackendMethod,
        vendor: &str,
    ) -> Result<()> {
        ensure!(
            !id.is_default() && !vendor.is_empty() && !method.credential_schema.is_empty(),
            "invalid account metadata"
        );
        let kind = serde_json::to_value(method.kind)?;
        let custody = serde_json::to_value(method.custody)?;
        // The first portable commit can mark the account without bumping
        // its registry revision. Derive lifecycle under the same owner
        // lock as credential writers, even for delayed receipt replays.
        let (begin, read) = match &self.backend {
            StorageBackend::Postgres(_) => (
                "BEGIN",
                "SELECT value FROM provider_account_registries WHERE owner_user_id=$1 FOR UPDATE",
            ),
            StorageBackend::Sqlite(_) => (
                "BEGIN IMMEDIATE",
                "SELECT value FROM provider_account_registries WHERE owner_user_id=$1",
            ),
        };
        both!(self, db, {
            let mut tx = sql::labeled_begin(&db.pool, begin, "agents::account_metadata").await?;
            let value: String = sql::query_scalar(read)
                .bind(owner)
                .fetch_one(&mut *tx)
                .await?;
            let registry: super::provider_accounts::Registry = serde_json::from_str(&value)?;
            let current = registry
                .accounts
                .iter()
                .find(|a| &a.id == id && a.provider_id == provider)
                .context("account_unavailable")?;
            sql::query("INSERT INTO account_metadata(owner_user_id,account_id,vendor,kind,credential_schema,custody,credential_lifecycle,identity_version,identity_scope,fingerprint)
                VALUES ($1,$2,$3,$4,$5,$6,$7,1,$8,$9)
                ON CONFLICT(owner_user_id,account_id) DO UPDATE SET
                  custody=CASE WHEN $10 AND excluded.kind='subscription' AND excluded.custody='machine_native'
                    AND account_metadata.kind='subscription' AND account_metadata.custody='portable'
                    THEN 'machine_native' ELSE account_metadata.custody END,
                  credential_lifecycle=CASE WHEN account_metadata.identity_version=1
                    AND account_metadata.credential_lifecycle IN ('unset','ready')
                    THEN excluded.credential_lifecycle ELSE account_metadata.credential_lifecycle END,
                  fingerprint=CASE WHEN account_metadata.identity_version=1
                    THEN COALESCE(account_metadata.fingerprint,excluded.fingerprint) ELSE account_metadata.fingerprint END")
                .bind(owner).bind(current.id.as_str()).bind(vendor).bind(kind.as_str()).bind(&method.credential_schema)
                .bind(custody.as_str()).bind(current.metadata_lifecycle()).bind(&current.provider_id).bind(&current.identity_fingerprint)
                .bind(method.requires_host_placement_pin).execute(&mut *tx).await?;
            sql::commit(tx).await?;
        });
        Ok(())
    }

    pub async fn agents(&self, owner: &str) -> Result<Vec<(String, Agent)>> {
        let ids: Vec<String> = both!(self, db, {
            sql::query_scalar("SELECT id FROM agents WHERE owner_user_id=$1 ORDER BY name,id")
                .bind(owner)
                .fetch_all(&db.pool)
                .await?
        });
        let mut agents = Vec::with_capacity(ids.len());
        for id in ids {
            let agent = self.agent(owner, &id).await?.context("missing Agent")?;
            agents.push((id, agent));
        }
        Ok(agents)
    }

    pub async fn generated_agent_ids(&self, owner: &str) -> Result<Vec<String>> {
        Ok(both!(self, db, {
            sql::query_scalar(
                "SELECT id FROM agents WHERE owner_user_id=$1 AND generation_key IS NOT NULL AND alias_of IS NULL",
            )
            .bind(owner)
            .fetch_all(&db.pool)
            .await?
        }))
    }

    pub async fn generated_agent_id(&self, owner: &str, key: &str) -> Result<Option<String>> {
        Ok(both!(self, db, {
            sql::query_scalar("SELECT id FROM agents WHERE owner_user_id=$1 AND generation_key=$2")
                .bind(owner)
                .bind(key)
                .fetch_optional(&db.pool)
                .await?
        }))
    }

    pub async fn create_agent(
        &self,
        owner: &str,
        name: &str,
        definition: &AgentRevision,
        source: Option<&str>,
    ) -> Result<String> {
        let id = crate::model::short_id::mint_m("agt");
        self.write_agent(owner, &id, name, definition, Write::Create(source))
            .await?;
        Ok(id)
    }

    pub async fn rename_agent_slug(
        &self,
        owner: &str,
        id: &str,
        expected: i64,
        slug: &str,
    ) -> Result<()> {
        let head = self.agent(owner, id).await?.context("agent_not_found")?;
        ensure!(
            head.current_revision == expected
                && !head.archived
                && self
                    .proposed_slug(owner, Some(id), &head.definition)
                    .await?
                    == slug,
            "agent_conflict"
        );
        self.write_agent(
            owner,
            id,
            &head.name,
            &head.definition,
            Write::Rename(expected, slug.into()),
        )
        .await?;
        Ok(())
    }
    pub async fn revise_agent(
        &self,
        owner: &str,
        id: &str,
        expected: i64,
        name: &str,
        definition: &AgentRevision,
        archive: bool,
    ) -> Result<i64> {
        Ok(self
            .write_agent(
                owner,
                id,
                name,
                definition,
                Write::Edit(expected, archive, None),
            )
            .await?
            .0)
    }

    /// A Blueprint can remove existing tool/skill selections or rename
    /// the head. No mutable credential, placement or role binding is copied.
    pub async fn revise_agent_blueprint(&self, owner: &str, change: AgentChange<'_>) -> Result<()> {
        let current = self
            .agent(owner, change.id)
            .await?
            .context("unknown agent")?;
        ensure!(
            !current.archived && current.current_revision == change.expected,
            "agent_conflict"
        );
        let mut next = current.definition;
        if next.model != change.defaults.model || next.effort != change.defaults.effort {
            ensure!(
                change.session.is_none()
                    && change.commit.confirmation.is_some()
                    && stable::configuration(&next) == stable::configuration(change.defaults),
                "fresh_cardea_step_up_required"
            );
            next = change.defaults.clone();
        }
        let mut name = current.name;
        let fields = change.fields.as_object().context("invalid agent fields")?;
        for (key, value) in fields {
            match key.as_str() {
                "delete" if value == true && fields.len() == 1 && change.session.is_none() => {}
                "name" => name = value.as_str().context("invalid name")?.into(),
                "model" if value == &next.model => {}
                "effort" if value == &next.effort => {}
                "tools" | "skills" => {
                    let list = if key == "tools" {
                        &mut next.tools
                    } else {
                        &mut next.skills
                    };
                    let after: Vec<String> = serde_json::from_value(value.clone())?;
                    ensure!(after.iter().all(|v| list.contains(v)), "agent widening");
                    *list = after;
                }
                _ => anyhow::bail!("unresolved agent effect"),
            }
        }
        self.write_agent(owner, change.id, &name, &next, Write::Blueprint(change))
            .await?;
        Ok(())
    }
    async fn check_edit(
        &self,
        owner: &str,
        id: &str,
        definition: &AgentRevision,
        edit: Option<(i64, bool)>,
    ) -> Result<bool> {
        if let Some((expected, _)) = edit {
            let prior = self
                .agent_revision(owner, id, expected)
                .await?
                .context("agent_conflict")?;
            ensure!(
                prior.runtime == definition.runtime && prior.account_id == definition.account_id,
                "agent_identity_fixed"
            );
            return Ok(prior.required_policy_schema.is_some());
        }
        Ok(false)
    }
    async fn write_agent(
        &self,
        owner: &str,
        id: &str,
        name: &str,
        definition: &AgentRevision,
        write: Write<'_>,
    ) -> Result<(i64, Vec<String>)> {
        let Prepared {
            edit,
            source,
            plans,
            slug,
            selections,
            blueprint,
        } = write.prepare();
        validate_name(owner, name)?;
        definition.validate()?;
        let guarded = self.check_edit(owner, id, definition, edit).await?;
        let payload = revision_payload(definition, guarded, selections)?;
        let revision = next_revision(edit)?;
        let approval = patch_authorization();
        let operation = format!("agent-{id}-{revision}");
        let barrier = self.portolan.admit().await?;
        ensure!(blueprint.is_none() || barrier.enabled, "capture required");
        if selections.is_some() && approval.is_some() {
            ensure!(barrier.enabled, "capture required");
        }
        let staged = both!(self, db, {
            let mut tx = sql::begin(&db.pool).await?;
            if let Some(request) = &approval {
                db.confirm_agent_patch(&mut tx, owner, &operation, request, &definition.account_id)
                    .await?;
            }
            let privileged = approval.is_some()
                || blueprint
                    .as_ref()
                    .is_some_and(|b| b.commit.confirmation.is_some());
            if let Some(b) = blueprint
                .as_ref()
                .filter(|b| b.commit.confirmation.is_some())
            {
                db.confirm_step_up(&mut tx, owner, b.operation, b.commit)
                    .await?;
            }
            if edit.is_some_and(|(_, archive)| archive) {
                db.check_archive_tx(&mut tx, owner, id).await?;
            } else if let Some(plans) = plans {
                db.lock_targets_tx(&mut tx, owner, id, plans, None).await?;
            }
            let changed = if let Some((expected, archive)) = edit {
                sql::query("UPDATE agents SET name=$3,current_revision=$4,archived=$5,model_override=$7,slug=COALESCE($8,slug) WHERE owner_user_id=$1 AND id=$2 AND current_revision=$6 AND archived=FALSE AND alias_of IS NULL AND NOT ($5 AND EXISTS(SELECT 1 FROM agents a WHERE a.owner_user_id=$1 AND a.alias_of=$2))")
                .bind(owner).bind(id).bind(name).bind(revision).bind(archive).bind(expected).bind(definition.model.as_str()).bind(slug.as_deref()).execute(&mut *tx).await?.rows_affected()
            } else {
                sql::query("INSERT INTO agents(owner_user_id,id,name,current_revision,archived,generation_key,model_override,slug) VALUES($1,$2,$3,1,FALSE,$4,$5,$6) ON CONFLICT DO NOTHING")
                .bind(owner).bind(id).bind(name).bind(source).bind(definition.model.as_str()).bind(slug.as_deref()).execute(&mut *tx).await?.rows_affected()
            };
            ensure!(changed == 1, "agent_conflict");
            sql::query("INSERT INTO agent_revisions(owner_user_id,agent_id,revision,schema_version,payload) VALUES($1,$2,$3,1,$4)")
                .bind(owner).bind(id).bind(revision).bind(&payload).execute(&mut *tx).await?;
            let resources = db
                .index_resources(&mut tx, owner, id, revision, definition, selections)
                .await?;
            let staged = db
                .restage_tx(&mut tx, id, revision, plans.unwrap_or_default())
                .await?;
            if barrier.enabled {
                let projection = if edit.is_some_and(|(_, archive)| archive) {
                    super::portolan::tombstone("agents", id)
                } else {
                    db.policy_projection(&mut tx, owner, id, name, definition)
                        .await?
                };

                let digest = crate::digest::hex_sha256(projection.as_bytes());
                db.append_agent_projections(
                    &mut tx,
                    resources,
                    super::portolan::Edit {
                        owner,
                        operation: blueprint
                            .as_ref()
                            .map_or(operation.as_str(), |b| b.operation),
                        digest: approval.as_ref().map_or_else(
                            || {
                                blueprint
                                    .as_ref()
                                    .map_or(digest.as_str(), |b| b.commit.digest)
                            },
                            |r| r.digest.as_str(),
                        ),
                        agent_session: blueprint.as_ref().and_then(|b| b.session),
                        base: blueprint.as_ref().map(|b| b.commit.base),
                        projection,
                        privileged,
                    },
                )
                .await?;
            }
            sql::commit(tx).await?;
            if barrier.enabled {
                self.portolan.notify.notify_one();
            }
            staged
        });
        Ok((revision, staged))
    }
}

#[cfg(test)]
#[tokio::test]
async fn agent_revisions_are_immutable_and_owner_scoped() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::connect(
        &format!(
            "sqlite://{}?mode=rwc",
            dir.path().join("agents.sqlite").display()
        ),
        dir.path().join("artifacts"),
    )
    .await?;
    store.migrate().await?;
    let first: AgentRevision = serde_json::from_value(serde_json::json!({
        "runtime":"codex","backend_id":"codex.openai","account_id":"a","model":"m","effort":"low",
        "override_policy":{},"placement":{},"tools":[],"mcp_bindings":[],"skills":[],"budgets":{},"concurrency":1,"roles":[],"unattended_eligible":false
    }))?;
    let id = store
        .create_agent("a", "codex", &first, Some("source"))
        .await?;
    store
        .create_agent("b", "codex", &first, Some("source"))
        .await?;
    assert!(
        store
            .create_agent("a", "codex", &first, None)
            .await
            .is_err()
    );
    assert!(store.agent("b", &id).await?.is_none());
    assert!(
        store
            .revise_agent("b", &id, 1, "new", &first, false)
            .await
            .is_err()
    );
    let mut next = first.clone();
    next.account_id = "other".into();
    assert!(
        store
            .revise_agent("a", &id, 1, "rebind", &next, false)
            .await
            .is_err()
    );
    next = first.clone();
    next.model = "new".into();
    assert_eq!(
        store.revise_agent("a", &id, 1, "new", &next, false).await?,
        2
    );
    assert!(
        store
            .revise_agent("a", &id, 1, "stale", &first, false)
            .await
            .is_err()
    );
    assert_eq!(store.agent_revision("a", &id, 1).await?, Some(first));
    assert_eq!(store.agent("a", &id).await?.unwrap().definition, next);
    store.revise_agent("a", &id, 2, "new", &next, true).await?;
    assert!(
        store
            .create_agent("a", "another", &next, Some("source"))
            .await
            .is_err()
    );
    assert!(store.agent("a", &id).await?.unwrap().archived);
    Ok(())
}

#[derive(sqlx::FromRow)]
pub struct LegacySession {
    pub bound: bool,
    pub id: String,
    pub provider: String,
    pub provider_account_id: String,
    pub config: String,
    pub machine_id: String,
}

impl Store {
    /// A deleted row can still say running. Bound sessions retain independent Tools targets.
    pub async fn legacy_agent_sessions(&self, owner: &str) -> Result<Vec<LegacySession>> {
        macro_rules! read {
            ($db:expr,$deleted:literal) => {
                sql::query_as(concat!(
                    "SELECT s.id,s.provider,s.provider_account_id,CAST(s.config_preferences AS TEXT) AS config,s.machine_id, ",
                    "EXISTS (SELECT 1 FROM session_agents a WHERE a.session_id=s.id AND a.state='active' AND a.agent_id IS NOT NULL) AS bound ",
                    "FROM sessions s WHERE s.owner_user_id=$1 AND s.", $deleted, " IS NULL ",
                    "AND s.trashed_at_ms IS NULL AND s.status IN ('starting','running','busy') ",
                    "ORDER BY s.id"
                )).bind(owner).fetch_all(&$db.pool).await?
            }
        }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => read!(db, "deleted_at"),
            StorageBackend::Sqlite(db) => read!(db, "deleted_at_ms"),
        })
    }

    pub async fn translate_agent_folder(&self, owner: &str, id: &str, agent: &str) -> Result<bool> {
        let value = both!(self, db, {
            sql::query_scalar::<_, String>(
                "SELECT defaults_json FROM session_folders WHERE owner_user_id=$1 AND id=$2",
            )
            .bind(owner)
            .bind(id)
            .fetch_one(&db.pool)
            .await?
        });
        let mut fields: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&value)?;
        if fields.contains_key("default_agent_id") {
            return Ok(false);
        }
        fields.insert("default_agent_id".into(), agent.into());
        let next = serde_json::to_string(&fields)?;
        Ok(both!(self, db, {
            sql::query("UPDATE session_folders SET defaults_json=$3 WHERE owner_user_id=$1 AND id=$2 AND defaults_json=$4")
                .bind(owner).bind(id).bind(next).bind(value).execute(&db.pool).await?.rows_affected()==1
        }))
    }
}

impl Store {
    pub async fn bind_session_agent(
        &self,
        owner: &str,
        session: &str,
        id: &str,
        revision: i64,
        provider: &str,
    ) -> Result<()> {
        let d = self
            .agent_revision(owner, id, revision)
            .await?
            .context("agent_not_found")?;
        ensure!(
            cowboy_provider_sdk::backend::legacy_backend(provider) == Some(&d.backend_id),
            "backend_mismatch"
        );
        if let Some(snapshot) = self.frozen_policy(session).await? {
            let scope = snapshot.scope();
            ensure!(
                scope.owner == owner && scope.agent == id && scope.revision == revision,
                "session_agent_conflict"
            );
            return Ok(());
        }
        let changed = both!(self, db, {
            sql::query(
                "UPDATE session_agents SET agent_id=$3,agent_revision=$4,backend_id=$5
                WHERE session_id=$1 AND state='active' AND provider=$6 AND provider_account_id=$7
                AND (agent_id IS NULL OR (agent_id=$3 AND agent_revision=$4))
                AND EXISTS (SELECT 1 FROM sessions WHERE id=$1 AND owner_user_id=$2 AND required_policy_schema IS NULL)",
            )
            .bind(session)
            .bind(owner)
            .bind(id)
            .bind(revision)
            .bind(&d.backend_id)
            .bind(provider)
            .bind(&d.account_id)
            .execute(&db.pool)
            .await?
            .rows_affected()
        });
        ensure!(changed == 1, "session_agent_conflict");
        Ok(())
    }
}

fn patch_authorization() -> Option<std::sync::Arc<super::portolan::authorization::Request>> {
    super::portolan::authorization::request().filter(|r| {
        matches!(
            r.purpose,
            super::portolan::authorization::Purpose::AgentPatch { .. }
        )
    })
}

fn revision_payload(
    definition: &AgentRevision,
    guarded: bool,
    selections: Option<&[super::policy_profiles::registry::Selection]>,
) -> Result<String> {
    let mut persisted = definition.clone();
    if guarded || selections.is_some_and(|pins| pins.iter().any(|p| !p.id.starts_with("pol-"))) {
        persisted.required_policy_schema = Some(1);
    }
    Ok(serde_json::to_string(&persisted)?)
}
