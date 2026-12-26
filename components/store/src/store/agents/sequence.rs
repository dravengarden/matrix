//! Fixed and random catalog work whose every answer is written down, to
//! compare two ways of storing the same agents, resources and routes.
use super::{
    AgentChange, PrivateRevision,
    replacement::{Replacement, Selection as Chosen},
    stable::configuration,
};
use crate::model::short_id;
use crate::store::{
    ProductUser, ProductUserSession, StorageBackend, Store,
    mcp_servers::{Placement, Server, Transport},
    observed_sql as sql,
    policy_profiles::{
        EffectivePolicy, Floor, Input, Names,
        pins::Bound,
        registry::{Resource, adoption_digest},
        snapshot::Scope,
    },
    portolan::{
        BlueprintCommit, Confirmation,
        authorization::{Purpose, Request, authorized},
        routes::Change,
    },
    reader_floor::{Agent, AgentRevision, Route, RouteOverlay},
    skills::Skill,
};
use anyhow::Result;
use rand::{Rng as _, SeedableRng as _, rngs::StdRng, seq::SliceRandom as _};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fmt::Debug};

/// The rows of the third one are damaged.
pub const OWNERS: [&str; 3] = [
    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    "cccccccccccccccccccccccccccccccc",
];
/// Runtime, backend and account.
const ACCOUNTS: [(&str, &str, &str); 3] = [
    (
        "codex",
        "codex.openai",
        "11111111-1111-4111-8111-111111111111",
    ),
    (
        "codex",
        "codex.openai",
        "22222222-2222-4222-8222-222222222222",
    ),
    (
        "claude-code",
        "claude-code.anthropic",
        "33333333-3333-4333-8333-333333333333",
    ),
];
const FOLDERS: [&str; 3] = ["one", "two", "trash"];
const ROUTES: [&str; 2] = ["coder", "reviewer"];
const KINDS: [&str; 3] = ["skill", "mcp_server", "policy_profile"];
const FAR: i64 = 4_000_000_000_000;

/// Recorded with the SQL tables as the only place, before the rules moved
/// out of the transactions. A new digest means that an answer, a stored
/// text or a policy snapshot changed.
pub const ANSWERS: [(u64, bool, &str); 4] = [
    (
        1,
        false,
        "23d414bdf0b92c11c186578bc39cab186bfaeb56a81de66f4fc895d1cdc04b6d",
    ),
    (
        2,
        false,
        "931a8bd8eed7a7e32070ccad4030c76ad208df9f9b6ab3abce85f73952868b99",
    ),
    (
        3,
        true,
        "079bd015d2fb0d91f35f34579f888e7a32f4d8d6cc15ba93a24b961dba5f50c0",
    ),
    (
        4,
        true,
        "e8eca94970e53fdc68ae336a952eeb06c660e5f4a105c29e552c9dff7be34ea3",
    ),
];

/// What an empty Store has before a recorded run.
///
/// # Errors
/// When the database refuses a row.
pub async fn prepare(store: &Store, capture: bool) -> Result<()> {
    store.migrate().await?;
    seed(store).await?;
    if capture {
        without_damage(store).await?;
        store.index_agent_resources().await?;
        store
            .start_capture(|_| Ok(()), |_, value| value, None, false)
            .await?;
    }
    Ok(())
}

/// Every line that a recorded run compares.
///
/// # Errors
/// When a table cannot be read.
pub async fn run(store: &Store, seed: u64) -> Result<Vec<String>> {
    let mut lines = Sequence::new(seed).run(store, 600).await?;
    lines.extend(contents(store).await?);
    lines.extend(rows(store).await?);
    Ok(lines)
}

async fn execute(store: &Store, statement: &str, values: &[&str]) -> Result<()> {
    macro_rules! run {
        ($db:expr) => {{
            let mut query = sql::query(statement);
            for value in values {
                query = query.bind(*value);
            }
            query.execute(&$db.pool).await?;
        }};
    }
    match &store.backend {
        StorageBackend::Postgres(db) => run!(db),
        StorageBackend::Sqlite(db) => run!(db),
    }
    Ok(())
}

fn login(owner: &str) -> ProductUserSession {
    ProductUserSession {
        token_hash: crate::digest::hex_sha256(owner.as_bytes()),
        session_id: format!("login-{owner}"),
        user_id: owner.into(),
        client_kind: "browser".into(),
        principal_class: "human".into(),
        created_at_ms: 1,
        expires_at_ms: FAR,
        last_seen_at_ms: 1,
        user_agent: None,
        passkey_verified_at_ms: None,
        primary_authenticated_at_ms: 1,
        primary_auth_method: None,
        revoked_at_ms: None,
        revoke_reason: None,
        auth_provider_id: Some("cardea".into()),
        auth_issuer: None,
        auth_subject: None,
        auth_sid: None,
        id_token_ciphertext: None,
    }
}

/// People, their accounts, folders, and rows that no writer makes any more.
///
/// # Errors
/// When the database refuses a row.
pub async fn seed(store: &Store) -> Result<()> {
    for owner in OWNERS {
        store
            .insert_user(&ProductUser {
                id: owner.into(),
                username: owner.into(),
                password_algo: "none".into(),
                password_hash: "unavailable".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
                disabled_at_ms: None,
            })
            .await?;
        store.insert_user_session(&login(owner)).await?;
        let accounts = ACCOUNTS.map(
            |(provider, _, id)| json!({"id":id,"provider_id":provider,"label":id,"enabled":true}),
        );
        let registry = json!({"revision":1,"accounts":accounts,"defaults":{}});
        execute(
            store,
            "INSERT INTO provider_account_registries VALUES($1,1,$2)",
            &[owner, &registry.to_string()],
        )
        .await?;
        for ((provider, _, id), (vendor, handle)) in ACCOUNTS.into_iter().zip([
            ("openai", "lark"),
            ("openai", "pika"),
            ("anthropic", "lark"),
        ]) {
            for statement in [
                format!(
                    "INSERT INTO account_metadata VALUES($1,$2,'{vendor}','subscription','native','portable','ready',1,'{provider}',NULL,'allow')"
                ),
                format!(
                    "INSERT INTO identities VALUES($1,'idn-'||$2,'{vendor}','{handle}','{handle}',$2,1)"
                ),
                format!(
                    "INSERT INTO entitlements VALUES($1,'ent-'||$2,'idn-'||$2,'{vendor}','subscription',$2,1)"
                ),
                "INSERT INTO provider_accounts VALUES($1,$2,'ent-'||$2)".into(),
            ] {
                execute(store, &statement, &[owner, id]).await?;
            }
        }
        for folder in FOLDERS {
            let time = match &store.backend {
                StorageBackend::Postgres(_) => "",
                StorageBackend::Sqlite(_) => ",created_at_ms,updated_at_ms",
            };
            let stamp = if time.is_empty() { "" } else { ",1,1" };
            execute(
                store,
                &format!("INSERT INTO session_folders(id,owner_user_id,name,defaults_json{time}) VALUES($1,$2,$1,'{{}}'{stamp})"),
                &[&format!("{folder}-{owner}"), owner],
            )
            .await?;
        }
        store
            .execute_for_test(&format!(
                "UPDATE session_folders SET trashed_at_ms=1 WHERE id='trash-{owner}'"
            ))
            .await?;
    }
    old_rows(store).await?;
    damaged_rows(store).await
}

/// An agent from before the registries, whose text has unusual spacing.
async fn old_rows(store: &Store) -> Result<()> {
    let old = r#"{ "runtime":"codex", "backend_id":"codex.openai", "account_id":"11111111-1111-4111-8111-111111111111", "model":"old", "effort":null, "override_policy":{}, "placement":{}, "tools":["skills.list"], "mcp_bindings":["reports"], "skills":["review"], "budgets":{}, "concurrency":2, "roles":[], "unattended_eligible":false }"#;
    for owner in &OWNERS[..2] {
        execute(store, "INSERT INTO agents(owner_user_id,id,name,current_revision,archived) VALUES($1,'agt-old','Old',1,FALSE)", &[owner]).await?;
        execute(store, "INSERT INTO agent_revisions(owner_user_id,agent_id,revision,schema_version,payload) VALUES($1,'agt-old',1,1,$2)", &[owner, old]).await?;
        execute(store, "INSERT INTO routes(owner_user_id,id,role,class,schema_version,agent_ids) VALUES($1,'old','coder','routine',1,'[ \"agt-old\" ]')", &[owner]).await?;
    }
    Ok(())
}

async fn damaged_rows(store: &Store) -> Result<()> {
    let owner = OWNERS[2];
    let good = serde_json::to_string(&AgentRevision {
        account_id: ACCOUNTS[0].2.into(),
        ..draft("codex", "codex.openai")
    })?;
    let profile = Resource::Profile(EffectivePolicy {
        concurrency: Some(1),
        ..Default::default()
    });
    let (digest, payload) = profile.payload()?;
    for (id, text) in [
        ("agt-text", "{damaged"),
        (
            "agt-zero",
            &good.replace("\"concurrency\":1", "\"concurrency\":0"),
        ),
        ("agt-bare", &good),
        ("agt-digest", &good),
    ] {
        execute(store, "INSERT INTO agents(owner_user_id,id,name,current_revision,archived) VALUES($1,$2,$2,1,FALSE)", &[owner, id]).await?;
        execute(store, "INSERT INTO agent_revisions(owner_user_id,agent_id,revision,schema_version,payload) VALUES($1,$2,1,1,$3)", &[owner, id, text]).await?;
    }
    for (id, digest) in [("pol-digest", "0".repeat(64)), ("pol-good", digest)] {
        execute(
            store,
            "INSERT INTO policy_profiles VALUES($1,$2,1,1,$3,$4,FALSE)",
            &[owner, id, &payload, &digest],
        )
        .await?;
    }
    execute(store, "INSERT INTO agent_policy_profiles(owner_user_id,agent_id,agent_revision,resource_id,resource_revision) VALUES($1,'agt-digest',1,'pol-digest',1)", &[owner]).await?;
    for (id, members) in [("gone", r#"["agt-none"]"#), ("text", "[damaged")] {
        execute(store, "INSERT INTO routes(owner_user_id,id,role,class,schema_version,agent_ids) VALUES($1,$2,'coder','routine',1,$3)", &[owner, id, members]).await?;
    }
    Ok(())
}

/// The export of a damaged row stops the start.
///
/// # Errors
/// When a statement fails.
pub async fn without_damage(store: &Store) -> Result<()> {
    for table in [
        "agent_policy_profiles",
        "policy_profiles",
        "routes",
        "agent_revisions",
        "agents",
    ] {
        let clear = format!("DELETE FROM {table} WHERE owner_user_id='{}'", OWNERS[2]);
        store.execute_for_test(&clear).await?;
    }
    Ok(())
}

fn draft(runtime: &str, backend: &str) -> AgentRevision {
    AgentRevision {
        required_policy_schema: None,
        runtime: runtime.into(),
        backend_id: backend.into(),
        account_id: String::new(),
        model: json!("m"),
        effort: json!("low"),
        override_policy: serde_json::Map::new(),
        placement: serde_json::Map::new(),
        explicit_empty_tools: false,
        tools: vec![],
        mcp_bindings: vec![],
        skills: vec![],
        budgets: serde_json::Map::new(),
        concurrency: 1,
        roles: vec![],
        unattended_eligible: false,
    }
}

fn named(resource: &Resource) -> Option<&str> {
    match resource {
        Resource::Skill(skill) => Some(&skill.catalog_id),
        Resource::Mcp(server) => Some(&server.name),
        Resource::McpRef(name) => Some(name),
        _ => None,
    }
}

fn some(rng: &mut StdRng, all: &[&str]) -> Vec<String> {
    all.iter()
        .filter(|_| rng.gen_bool(0.4))
        .map(ToString::to_string)
        .collect()
}

fn answer<T: Debug>(result: Result<T>) -> String {
    match result {
        Ok(value) => format!("{value:?}"),
        Err(error) => format!("error {error}"),
    }
}

/// Changes drawn from one seed. The same store contents and seed always give
/// the same answers, because the IDs come from the seed too.
pub struct Sequence {
    seed: u64,
    rng: StdRng,
    step: usize,
    replaced: Vec<(String, String)>,
}

struct Step<'a> {
    store: &'a Store,
    owner: &'static str,
    number: usize,
    rng: &'a mut StdRng,
    replaced: &'a mut Vec<(String, String)>,
}

impl Sequence {
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self {
            seed,
            rng: StdRng::seed_from_u64(seed),
            step: 0,
            replaced: vec![],
        }
    }

    /// Run the next `steps` changes and return every answer.
    ///
    /// # Errors
    /// Only when the fixture itself fails; a refused change is an answer.
    pub async fn run(&mut self, store: &Store, steps: usize) -> Result<Vec<String>> {
        let mut lines = Vec::with_capacity(steps);
        for _ in 0..steps {
            let ids = self.seed.wrapping_mul(1_000_003) + self.step as u64;
            let owner = match self.rng.gen_range(0..20) {
                0 => OWNERS[2],
                1..=6 => OWNERS[1],
                _ => OWNERS[0],
            };
            let step = Step {
                store,
                owner,
                number: self.step,
                rng: &mut self.rng,
                replaced: &mut self.replaced,
            };
            let line = short_id::seeded(ids, Box::pin(step.change())).await?;
            lines.push(format!("{} {owner} {}", self.step, plain(&line)));
            self.step += 1;
        }
        Ok(lines)
    }
}

/// The text of the built-in skills may change without a change here.
fn plain(line: &str) -> String {
    let mut line = line.to_owned();
    for skill in crate::store::preferences::skills::catalog::SKILLS {
        let json = json!(skill.description).to_string();
        line = line.replace(&format!("{:?}", skill.description), "SUMMARY");
        line = line.replace(&json, "SUMMARY");
        line = line.replace(&json.replace('\\', "\\\\").replace('"', "\\\""), "SUMMARY");
    }
    line
}

impl Step<'_> {
    async fn change(mut self) -> Result<String> {
        let kind = self.rng.gen_range(0..34);
        let (name, line) = match kind {
            0..=2 => ("create", self.create().await?),
            3 => ("stable", self.stable().await?),
            4..=8 => ("revise", self.revise().await?),
            9 => ("private", self.private().await?),
            10 => ("slug", self.slug().await?),
            11 => ("consolidate", self.consolidate().await?),
            12..=14 => ("resource", self.resource().await?),
            15 | 16 => ("profile", self.profile().await?),
            17..=20 => ("adopt", self.adopt().await?),
            21 | 22 => ("route", self.route().await?),
            23 => ("narrow route", self.narrow_route().await?),
            24 | 25 => ("blueprint", self.blueprint().await?),
            26 | 27 => ("replace", self.replace().await?),
            28 => ("folder", self.folder().await?),
            29 => ("index", answer(self.store.index_agent_resources().await)),
            30 => ("context", self.context().await?),
            _ => ("reserve", self.reserve().await?),
        };
        Ok(format!("{name}: {line}"))
    }

    /// Without an approval, or with one for exactly this digest.
    async fn with<T>(
        &self,
        purpose: Option<Purpose>,
        digest: &str,
        work: impl Future<Output = T>,
    ) -> T {
        let Some(purpose) = purpose else {
            return work.await;
        };
        let request = Request {
            purpose,
            session: login(self.owner),
            digest: digest.into(),
            proof: Some(format!("proof-{}", self.number)),
            proof_expires_ms: Some(FAR),
            registry_revision: matches!(purpose, Purpose::AgentPatch { .. }).then_some(1),
            current: Box::new(|| true),
        };
        authorized(request, work).await
    }

    fn definition(&mut self) -> AgentRevision {
        let (runtime, backend, account) = *ACCOUNTS.choose(self.rng).unwrap();
        let mut d = AgentRevision {
            account_id: account.into(),
            model: json!(["m", "n"].choose(self.rng).unwrap()),
            ..draft(runtime, backend)
        };
        for _ in 0..2 {
            self.edit(&mut d);
        }
        d
    }

    fn edit(&mut self, d: &mut AgentRevision) {
        match self.rng.gen_range(0..10) {
            0 | 1 => d.tools = some(self.rng, &["skills.list", "skills.load", "calls.start"]),
            2 => d.skills = some(self.rng, &["review", "upgrade", "of-the-owner"]),
            3 => d.mcp_bindings = some(self.rng, &["reports", "tickets"]),
            4 => d.concurrency = self.rng.gen_range(0..=5),
            5 => d.model = json!(["m", "n", ""].choose(self.rng).unwrap()),
            6 => {
                d.effort = [Value::Null, json!("high")]
                    .choose(self.rng)
                    .unwrap()
                    .clone();
            }
            7 => {
                d.override_policy.insert("preset".into(), json!("p"));
            }
            8 => d.explicit_empty_tools = d.tools.is_empty(),
            _ => d.roles = some(self.rng, &["coder", "reviewer"]),
        }
    }

    /// An agent of this owner, sometimes with a revision that is not its head.
    async fn agent(&mut self) -> Result<(String, i64, Option<Agent>)> {
        let ids = self.store.card_agent_index(self.owner).await?;
        let id = match ids.choose(self.rng) {
            Some((id, ..)) if self.rng.gen_bool(0.97) => id.clone(),
            _ => "agt-none".into(),
        };
        let agent = self.store.agent(self.owner, &id).await.ok().flatten();
        let revision = agent.as_ref().map_or(1, |a| a.current_revision);
        let expected = match self.rng.gen_range(0..12) {
            0 => revision + 1,
            1 => (revision - 1).max(1),
            _ => revision,
        };
        Ok((id, expected, agent))
    }

    async fn create(&mut self) -> Result<String> {
        let d = self.definition();
        let name = match self.rng.gen_range(0..12) {
            0 => "a@b".into(),
            1 => " space".into(),
            _ => format!("Agent {}", self.number),
        };
        let key = format!("key-{}", self.rng.gen_range(0..20));
        let key = self.rng.gen_bool(0.5).then_some(key.as_str());
        Ok(answer(
            self.store.create_agent(self.owner, &name, &d, key).await,
        ))
    }

    async fn stable(&mut self) -> Result<String> {
        let d = self.definition();
        let name = format!("Stable {}", self.number);
        let slug = self.store.proposed_slug(self.owner, None, &d).await;
        let made = self.store.create_stable_agent(self.owner, &name, &d).await;
        Ok(format!("{} {}", answer(slug), answer(made)))
    }

    async fn revise(&mut self) -> Result<String> {
        let (id, expected, agent) = self.agent().await?;
        let mut d = match agent {
            Some(agent) if self.rng.gen_bool(0.95) => agent.definition,
            _ => self.definition(),
        };
        self.edit(&mut d);
        let archive = self.rng.gen_bool(0.1);
        let name = format!("Edit {}", self.number);
        let result = self
            .store
            .revise_agent(self.owner, &id, expected, &name, &d, archive)
            .await;
        Ok(format!("{id} {expected} {archive} {}", answer(result)))
    }

    async fn private(&mut self) -> Result<String> {
        let (id, expected, agent) = self.agent().await?;
        let Some(agent) = agent else {
            return Ok("none".into());
        };
        let number = self.store.next_private_revision(self.owner, &id).await?;
        let mut definition = agent.definition.clone();
        definition.tools = vec!["skills.list".into()];
        let row = PrivateRevision { number, definition };
        let result = if self.rng.gen_bool(0.5) {
            self.store.add_private_revision(self.owner, &id, &row).await
        } else {
            let rows = std::slice::from_ref(&row);
            self.store
                .revise_bound_agent(
                    self.owner,
                    &id,
                    expected,
                    &agent.name,
                    &agent.definition,
                    rows,
                )
                .await
        };
        Ok(format!("{id} {expected} {number} {}", answer(result)))
    }

    async fn slug(&mut self) -> Result<String> {
        let (id, expected, agent) = self.agent().await?;
        let slug = match &agent {
            Some(agent) if self.rng.gen_bool(0.8) => self
                .store
                .proposed_slug(self.owner, Some(&id), &agent.definition)
                .await
                .unwrap_or_else(|error| error.to_string()),
            _ => "codex-other".into(),
        };
        let result = self
            .store
            .rename_agent_slug(self.owner, &id, expected, &slug)
            .await;
        Ok(format!("{id} {expected} {slug} {}", answer(result)))
    }

    async fn consolidate(&mut self) -> Result<String> {
        let Ok(rows) = self.store.legacy_agents(self.owner).await else {
            return Ok("unreadable".into());
        };
        let free: Vec<_> = rows.iter().filter(|(_, a)| !a.archived).collect();
        let Some(head) = free.choose(self.rng) else {
            return Ok("none".into());
        };
        let key = configuration(&head.1.definition);
        let strict = self.rng.gen_bool(0.8);
        let aliases: Vec<_> = free
            .iter()
            .filter(|(id, a)| {
                *id != head.0
                    && (!strict || a.slug.is_none() && configuration(&a.definition) == key)
            })
            .take(2)
            .copied()
            .collect();
        let slug = match self
            .store
            .agent_identity(self.owner, &head.1.definition)
            .await
        {
            Ok((base, ..)) => head.1.slug.clone().unwrap_or(base),
            Err(_) => "none".into(),
        };
        let result = self
            .store
            .consolidate_agents(self.owner, &slug, head, &aliases)
            .await;
        let names: Vec<_> = aliases.iter().map(|(id, _)| id).collect();
        Ok(format!("{} {slug} {names:?} {}", head.0, answer(result)))
    }

    fn any_resource(&mut self) -> Resource {
        let mut tools: Names = some(self.rng, &["write", "skills.list"])
            .into_iter()
            .collect();
        if self.rng.gen_bool(0.9) {
            tools.insert("list".into());
        }
        match self.rng.gen_range(0..5) {
            0 => Resource::Profile(EffectivePolicy {
                tools: self.rng.gen_bool(0.5).then_some(tools),
                concurrency: Some(self.rng.gen_range(1..=4)),
                ..Default::default()
            }),
            1 => Resource::Skill(Skill {
                catalog_id: ["review", "upgrade"].choose(self.rng).unwrap().to_string(),
                summary: "text".into(),
                triggers: Names::new(),
                runtimes: some(self.rng, &["codex", "claude-code"])
                    .into_iter()
                    .collect(),
                agents: None,
                requires: some(self.rng, &["skills.list"]).into_iter().collect(),
            }),
            2 | 3 => Resource::Mcp(Server {
                name: ["reports", "tickets"].choose(self.rng).unwrap().to_string(),
                transport: Transport::Stdio,
                placement: Placement::Workspace,
                tools,
                sources: some(self.rng, &["public", "private"]).into_iter().collect(),
            }),
            _ => Resource::McpRef("reports".into()),
        }
    }

    async fn heads(&self) -> Vec<Bound> {
        let heads = self.store.resource_heads(self.owner).await;
        heads.unwrap_or_default()
    }

    async fn resource(&mut self) -> Result<String> {
        let resource = self.any_resource();
        let heads = self.heads().await;
        let head = heads.choose(self.rng).filter(|_| self.rng.gen_bool(0.6));
        let stale = i64::from(self.rng.gen_bool(0.1));
        let head = head.map(|bound| &bound.selection);
        let expected = head.map(|pin| (pin.id.as_str(), pin.revision + stale));
        let archive = self.rng.gen_bool(0.1);
        let result = self
            .store
            .append_resource_revision(self.owner, &resource, expected, archive)
            .await;
        Ok(format!("{expected:?} {archive} {}", answer(result)))
    }

    async fn profile(&mut self) -> Result<String> {
        let (id, expected, _) = self.agent().await?;
        let limit = self.rng.gen_range(0..=4);
        let pins = self
            .store
            .pinned_profiles(self.owner, &id, expected)
            .await
            .unwrap_or_default();
        let Some(pin) = pins.first() else {
            return Ok("none".into());
        };
        let revision = i64::try_from(pin.revision)?;
        let result = if self.rng.gen_bool(0.5) {
            self.store
                .edit_private_profile(self.owner, &pin.id, revision, &id, expected, limit)
                .await
        } else {
            self.store
                .narrow_profile(self.owner, &pin.id, revision, limit)
                .await
        };
        Ok(format!("{id} {} {limit} {}", pin.id, answer(result)))
    }

    async fn adopt(&mut self) -> Result<String> {
        let (id, expected, _) = self.agent().await?;
        let heads = self.heads().await;
        let pins = heads.iter().map(|bound| &bound.selection);
        if self.rng.gen_bool(0.3) {
            let profiles: Vec<_> = pins.filter(|p| p.id.starts_with("pol-")).collect();
            let Some(pin) = profiles.choose(self.rng) else {
                return Ok("none".into());
            };
            let result = self
                .store
                .adopt_profile(self.owner, &id, expected, (*pin).clone())
                .await;
            return Ok(format!("{id} {expected} {pin:?} {}", answer(result)));
        }
        let bound = self
            .store
            .agent_resources(self.owner, &id, expected)
            .await
            .unwrap_or_default();
        let mut set = Vec::new();
        for Bound {
            selection: mut pin,
            definition,
        } in bound
        {
            // The same resource, or another one of that name.
            let same = heads.iter().filter(|head| {
                head.selection.id == pin.id
                    || named(&definition).is_some_and(|name| named(&head.definition) == Some(name))
            });
            if let Some(head) = same.collect::<Vec<_>>().choose(self.rng) {
                pin.id.clone_from(&head.selection.id);
                pin.revision = head.selection.revision;
            }
            if self.rng.gen_bool(0.2) {
                let names = some(self.rng, &["list", "skills.list"])
                    .into_iter()
                    .collect();
                pin.constraints = Some(EffectivePolicy {
                    tools: Some(names),
                    ..Default::default()
                });
            }
            set.push(pin);
        }
        if self.rng.gen_bool(0.3) {
            set.extend(heads.choose(self.rng).map(|head| head.selection.clone()));
        }
        let digest = adoption_digest(self.owner, &id, expected, &set);
        let patch = Purpose::AgentPatch {
            admission_revision: 1,
        };
        let purpose = self.rng.gen_bool(0.6).then_some(patch);
        let work = self.store.adopt_resources(self.owner, &id, expected, &set);
        let result = self.with(purpose, &digest, work).await;
        Ok(format!("{id} {expected} {set:?} {}", answer(result)))
    }

    async fn members(&mut self) -> Result<Vec<String>> {
        let mut ids = Vec::new();
        for _ in 0..self.rng.gen_range(1..4) {
            let (id, ..) = self.agent().await?;
            if !ids.contains(&id) || self.rng.gen_bool(0.05) {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    async fn route(&mut self) -> Result<String> {
        let id = *ROUTES.choose(self.rng).unwrap();
        let agent_ids = self.members().await?;
        let mut pins = None;
        if self.rng.gen_bool(0.4) {
            let mut map = BTreeMap::new();
            for member in &agent_ids {
                map.insert(member.clone(), self.rng.gen_range(1..=2));
            }
            pins = Some(map);
        }
        let revision = self.store.route_revision(self.owner, id).await.unwrap_or(0);
        let route = Route {
            revision: revision + i64::from(self.rng.gen_bool(0.1)),
            overlay: self.rng.gen_bool(0.3).then(|| RouteOverlay {
                version: 1,
                allowed_models: vec!["m".into(), "n".into()],
            }),
            role: "coder".into(),
            class: ["routine", "critical", "other"][usize::from(self.rng.gen_bool(0.3))].into(),
            agent_ids,
            pins,
        };
        let purpose = self.rng.gen_bool(0.8).then_some(Purpose::Agent);
        let work = self.store.save_agent_route(self.owner, id, &route);
        let result = self.with(purpose, "route", work).await;
        Ok(format!("{id} {route:?} {}", answer(result)))
    }

    async fn base(&mut self) -> Result<i64> {
        let base = i64::try_from(self.store.portolan_history().await?.len())?;
        Ok(base - i64::from(self.rng.gen_bool(0.1)))
    }

    async fn narrow_route(&mut self) -> Result<String> {
        let id = *ROUTES.choose(self.rng).unwrap();
        let Ok(Some(route)) = self.store.agent_route(self.owner, id).await else {
            return Ok("none".into());
        };
        let mut selected = route.agent_ids.clone();
        if self.rng.gen_bool(0.5) {
            selected.pop();
        }
        let pin_heads = self.rng.gen_bool(0.5);
        let mut pins = BTreeMap::new();
        for member in &selected {
            let kept = route.pins.as_ref().and_then(|p| p.get(member)).copied();
            let head = self.store.agent(self.owner, member).await;
            let head = head.ok().flatten().map_or(1, |a| a.current_revision);
            let pin = if pin_heads {
                head
            } else {
                kept.unwrap_or(head)
            };
            pins.insert(format!("agents/{member}"), u64::try_from(pin)?);
        }
        let privileged = self.rng.gen_bool(0.5);
        let session = login(self.owner);
        let operation = format!("narrow-{}", self.number);
        let change = Change {
            id,
            operation: &operation,
            session: (!privileged && self.rng.gen_bool(0.5)).then_some("sess-agent"),
            expected: route.revision,
            commit: commit(self.owner, &session, privileged, self.base().await?),
            selected: &selected,
            overlay: self.rng.gen_bool(0.3).then(|| RouteOverlay {
                version: 1,
                allowed_models: vec!["m".into()],
            }),
            privileged,
            pin_heads,
            pins: &pins,
        };
        let purpose = privileged.then_some(Purpose::Blueprint);
        let work = self.store.revise_route(self.owner, change);
        let result = self.with(purpose, "plan", work).await;
        Ok(format!("{id} {selected:?} {pins:?} {}", answer(result)))
    }

    async fn blueprint(&mut self) -> Result<String> {
        let (id, expected, agent) = self.agent().await?;
        let mut defaults = match agent {
            Some(agent) => agent.definition,
            None => self.definition(),
        };
        let fields = match self.rng.gen_range(0..7) {
            0 => json!({"delete":true}),
            1 | 2 => json!({"name":format!("Plan {}", self.number)}),
            3 => json!({"tools":[]}),
            4 => json!({"skills":["review"]}),
            5 => {
                defaults.model = json!("other");
                json!({"model":"other"})
            }
            _ => json!({"concurrency":9}),
        };
        let privileged = self.rng.gen_bool(0.6);
        let session = login(self.owner);
        let operation = format!("plan-{}", self.number);
        let change = AgentChange {
            id: &id,
            expected,
            operation: &operation,
            session: (!privileged && self.rng.gen_bool(0.5)).then_some("sess-agent"),
            commit: commit(self.owner, &session, privileged, self.base().await?),
            fields: &fields,
            defaults: &defaults,
        };
        let purpose = privileged.then_some(Purpose::Blueprint);
        let work = self.store.revise_agent_blueprint(self.owner, change);
        let result = self.with(purpose, "plan", work).await;
        Ok(format!("{id} {expected} {fields} {}", answer(result)))
    }

    async fn replace(&mut self) -> Result<String> {
        let (source, ..) = self.agent().await?;
        let account = ACCOUNTS.choose(self.rng).unwrap().2;
        let inputs = self
            .store
            .replacement_inputs(self.owner, &source, account)
            .await;
        let line = format!(
            "{source} {}",
            answer(inputs.as_ref().map_err(|e| anyhow::anyhow!("{e}")))
        );
        let Ok(mut inputs) = inputs else {
            return Ok(line);
        };
        let mut d = self.definition();
        d.account_id = account.into();
        (d.runtime, d.backend_id) = ACCOUNTS
            .iter()
            .find(|a| a.2 == account)
            .map(|a| (a.0.into(), a.1.into()))
            .unwrap();
        let mut selected = Chosen {
            folders: inputs.folders.keys().cloned().collect(),
            routes: inputs.routes.keys().cloned().collect(),
            automations: vec![],
        };
        match self.rng.gen_range(0..8) {
            0 => inputs.registry += 1,
            1 => selected.folders.push("missing".into()),
            2 => selected.routes.clear(),
            _ => {}
        }
        let (mut operation, mut digest) = (
            format!("replace-{}", self.number),
            format!("digest-{}", self.number),
        );
        if let Some(sent) = self
            .replaced
            .choose(self.rng)
            .filter(|_| self.rng.gen_bool(0.2))
        {
            operation.clone_from(&sent.0);
            if self.rng.gen_bool(0.5) {
                digest.clone_from(&sent.1);
            }
        }
        let slug = self.store.proposed_slug(self.owner, None, &d).await;
        let slug = slug.unwrap_or_else(|error| error.to_string());
        let id = short_id::mint_m("agt");
        let replacement = Replacement {
            adopt: false,
            owner: self.owner,
            source: &source,
            id: &id,
            name: &format!("New {}", self.number),
            slug: &slug,
            operation: &operation,
            digest: &digest,
            inputs: &inputs,
            selected: &selected,
            definition: &d,
            private: &[],
            staged: &[],
        };
        let purpose = self.rng.gen_bool(0.9).then_some(Purpose::Agent);
        let work = self.store.replace_agent(replacement);
        let result = self.with(purpose, &digest, work).await;
        self.replaced.push((operation.clone(), digest.clone()));
        let receipt = self
            .store
            .replacement_receipt(self.owner, &operation, &digest)
            .await;
        Ok(format!(
            "{line} {slug} {operation} {} {}",
            answer(result),
            answer(receipt)
        ))
    }

    async fn folder(&mut self) -> Result<String> {
        let (id, ..) = self.agent().await?;
        let folder = format!("{}-{}", FOLDERS.choose(self.rng).unwrap(), self.owner);
        if self.rng.gen_bool(0.3) {
            let clear =
                format!("UPDATE session_folders SET defaults_json='{{}}' WHERE id='{folder}'");
            self.store.execute_for_test(&clear).await?;
        }
        let result = self
            .store
            .translate_agent_folder(self.owner, &folder, &id)
            .await;
        Ok(format!("{folder} {id} {}", answer(result)))
    }

    async fn context(&mut self) -> Result<String> {
        let (id, expected, _) = self.agent().await?;
        let key = format!("session_context:{}", self.number);
        let value = json!({"revision":1});
        let result = self
            .store
            .stage_context_at_head(&key, None, &value, self.owner, &id, expected)
            .await;
        Ok(format!("{id} {expected} {}", answer(result)))
    }

    /// A session, up to the text that every later check of it compares.
    async fn reserve(&mut self) -> Result<String> {
        let (id, expected, agent) = self.agent().await?;
        let floors = floors(self.store, self.owner, &id, expected).await;
        let session = format!("session-{}", self.number);
        let destination = self
            .store
            .destination_policy(
                Scope {
                    owner: self.owner.into(),
                    session: session.clone(),
                    placement: "hawk".into(),
                    incarnation: 1,
                    agent_no: 2,
                    agent: id.clone(),
                    revision: expected,
                },
                &floors,
            )
            .await
            .and_then(|snapshot| snapshot.encode());
        let store = self.store;
        let reserved = if self.rng.gen_bool(0.7) {
            store
                .reserve_head_policy(&session, self.owner, &id, expected, &floors)
                .await
        } else {
            store
                .reserve_session_policy(&session, self.owner, &id, expected, &floors)
                .await
        };
        let mut line = format!(
            "{id} {expected} {} {}",
            answer(destination),
            answer(reserved)
        );
        let Ok(reservation) = store.registration_intent(&session, self.owner).await else {
            return Ok(line);
        };
        if self.rng.gen_bool(0.2) {
            line += &answer(store.cancel_session_policy(&reservation).await);
            return Ok(line);
        }
        let mut meta = crate::store::fixtures::session(&session);
        meta.owner_user_id = Some(self.owner.into());
        meta.created_at_ms = Some(1_000 + i64::try_from(self.number)?);
        if let Some(agent) = agent {
            meta.provider = agent.definition.runtime;
            meta.provider_account_id = agent.definition.account_id.parse().unwrap();
        }
        let inserted = reservation.bind(store.insert_session(&meta)).await;
        let frozen = store.frozen_policy(&session).await;
        let frozen = frozen.and_then(|s| s.map(|s| s.encode()).transpose());
        line += " ";
        line += &answer(inserted);
        line += " ";
        line += &answer(frozen);
        Ok(line)
    }
}

fn commit<'a>(
    owner: &'a str,
    session: &'a ProductUserSession,
    confirmed: bool,
    base: i64,
) -> BlueprintCommit<'a> {
    BlueprintCommit {
        base,
        digest: "plan",
        confirmation: confirmed.then_some(Confirmation {
            owner,
            digest: "plan",
            session,
            expires_ms: FAR,
        }),
    }
}

/// What a launch brings to the catalog: one floor of every kind, the pinned
/// profiles, and a signed selection of two servers.
async fn floors(store: &Store, owner: &str, agent: &str, revision: i64) -> Vec<Floor> {
    let mut rows: Vec<_> = crate::store::policy_profiles::REQUIRED
        .iter()
        .map(|&kind| Floor {
            kind,
            id: "hawk".into(),
            revision: 1,
            policy: EffectivePolicy::default(),
        })
        .collect();
    rows.extend(
        store
            .pinned_profiles(owner, agent, revision)
            .await
            .unwrap_or_default(),
    );
    let names: Vec<String> = store
        .agent_revision(owner, agent, revision)
        .await
        .ok()
        .flatten()
        .map_or_else(Vec::new, |d| d.mcp_bindings);
    if !names.is_empty() {
        let bindings = names
            .iter()
            .map(|name| {
                let server = json!({"plugin_id":"suger","generation_digest":format!("sha256:{}", "a".repeat(64))});
                serde_json::from_value(json!({"name":name,"server":server,"tools":["list","write"],"sources":["public"]})).unwrap()
            })
            .collect();
        rows.push(Floor::signed("a".repeat(32), bindings).unwrap());
    }
    debug_assert!(rows.iter().all(|f| f.kind != Input::Frozen));
    rows
}

/// Everything a reader can see.
///
/// # Errors
/// When the audit table cannot be read.
pub async fn contents(store: &Store) -> Result<Vec<String>> {
    contents_of(store, &OWNERS).await
}

/// The same for other owners.
///
/// # Errors
/// When the audit table cannot be read.
pub async fn contents_of(store: &Store, owners: &[&str]) -> Result<Vec<String>> {
    let mut lines = Vec::new();
    for owner in owners.iter().copied() {
        let mut say = |name: &str, text: String| lines.push(format!("{owner} {name} = {text}"));
        say("agents", answer(store.agents(owner).await));
        say("legacy", answer(store.legacy_agents(owner).await));
        say("generated", {
            let mut ids = store.generated_agent_ids(owner).await?;
            ids.sort();
            format!("{ids:?}")
        });
        say(
            "key",
            answer(store.generated_agent_id(owner, "key-1").await),
        );
        say("cards", answer(store.profile_cards(owner).await));
        say("heads", answer(store.resource_heads(owner).await));
        say("index", answer(store.card_agent_index(owner).await));
        say("routes", answer(store.card_route_index(owner).await));
        for kind in KINDS {
            say(kind, answer(store.resource_index(owner, Some(kind)).await));
            let keys = store.card_resource_keys(owner, kind).await?;
            for (id, revision, _) in &keys {
                let bound = store.card_resource(owner, kind, id, *revision).await;
                say(id, answer(bound));
                let used = store.card_bindings(owner, kind, id, 0, 100).await;
                say(id, answer(used));
                if kind == "policy_profile" {
                    say(id, answer(store.profile_head(owner, id).await));
                }
            }
            say(kind, format!("{keys:?}"));
        }
        for route in ["coder", "reviewer", "old", "gone", "text", "none"] {
            say(route, answer(store.agent_route(owner, route).await));
            say(route, answer(store.route_revision(owner, route).await));
            say(route, answer(store.card_route_members(owner, route).await));
        }
        for (id, ..) in store.card_agent_index(owner).await? {
            say(&id, answer(store.agent(owner, &id).await));
            let inputs = store.replacement_inputs(owner, &id, ACCOUNTS[0].2).await;
            say(&id, answer(inputs));
            say(&id, answer(store.next_private_revision(owner, &id).await));
            let private = 9_007_199_254_740_991;
            for revision in (1..=12).chain(private - 3..=private) {
                let found = store.agent_revision(owner, &id, revision).await;
                if matches!(found, Ok(None)) {
                    continue;
                }
                say(&id, format!("{revision} {}", answer(found)));
                say(
                    &id,
                    answer(store.agent_resources(owner, &id, revision).await),
                );
                say(
                    &id,
                    answer(store.pinned_profiles(owner, &id, revision).await),
                );
            }
        }
    }
    for row in store.portolan_history().await? {
        lines.push(format!(
            "audit {} {} {} {} {}",
            row.revision, row.owner_id, row.actor, row.privileged, row.projection
        ));
    }
    Ok(lines.iter().map(|line| plain(line)).collect())
}

/// What a new session of each agent would be bound to, or the refusal.
///
/// # Errors
/// When the agents cannot be listed.
pub async fn policies(store: &Store, owners: &[&str]) -> Result<Vec<String>> {
    let mut lines = Vec::new();
    for owner in owners.iter().copied() {
        for (id, ..) in store.card_agent_index(owner).await? {
            let Ok(Some(agent)) = store.agent(owner, &id).await else {
                continue;
            };
            let revision = agent.current_revision;
            let floors = floors(store, owner, &id, revision).await;
            let scope = Scope {
                owner: owner.into(),
                session: "session".into(),
                placement: "machine".into(),
                incarnation: 1,
                agent_no: 1,
                agent: id.clone(),
                revision,
            };
            let policy = store.destination_policy(scope, &floors).await;
            let policy = policy.and_then(|snapshot| snapshot.encode());
            lines.push(format!("{owner} {id} {}", answer(policy)));
        }
    }
    Ok(lines)
}

/// The columns of a table which are compared. The digest of a skill changes
/// with the text of the built-in ones.
const TABLES: [(&str, &str); 12] = [
    (
        "agents",
        "owner_user_id id name archived current_revision generation_key slug alias_of model_override",
    ),
    (
        "agent_revisions",
        "owner_user_id agent_id revision schema_version payload",
    ),
    (
        "agent_replacements",
        "owner_user_id operation_id digest receipt",
    ),
    (
        "routes",
        "owner_user_id id role class schema_version agent_ids revision pinned_revisions overlay",
    ),
    (
        "policy_profiles",
        "owner_user_id id revision payload digest archived",
    ),
    ("skills", "owner_user_id id revision payload archived"),
    (
        "mcp_servers",
        "owner_user_id id revision payload digest archived",
    ),
    ("agent_policy_profiles", PINS),
    ("agent_skills", PINS),
    ("agent_mcp_servers", PINS),
    (
        "session_policy_intents",
        "session_id agent_id agent_revision inputs",
    ),
    (
        "session_agents",
        "session_id agent_no agent_id agent_revision backend_id policy_digest policy_snapshot",
    ),
];
const PINS: &str =
    "owner_user_id agent_id agent_revision resource_id resource_revision constraints";

/// The rows themselves, byte for byte.
///
/// # Errors
/// When a table cannot be read.
pub async fn rows(store: &Store) -> Result<Vec<String>> {
    let mut lines = Vec::new();
    for (table, columns) in TABLES {
        let text: Vec<_> = columns
            .split(' ')
            .map(|name| format!("COALESCE(CAST({name} AS TEXT),'-')"))
            .collect();
        let query = format!(
            "SELECT {} AS line FROM {table} ORDER BY 1",
            text.join("||'|'||")
        );
        let found: Vec<String> = match &store.backend {
            StorageBackend::Postgres(db) => sql::query_scalar(&query).fetch_all(&db.pool).await?,
            StorageBackend::Sqlite(db) => sql::query_scalar(&query).fetch_all(&db.pool).await?,
        };
        lines.extend(found.iter().map(|line| plain(&format!("{table} {line}"))));
    }
    Ok(lines)
}

#[cfg(test)]
mod adoption;
#[cfg(test)]
mod neighbours;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    pub(super) async fn store(dir: &Path, capture: bool) -> Store {
        let url = format!("sqlite://{}?mode=rwc", dir.join("catalog.sqlite").display());
        open(&url, dir, capture).await
    }

    /// The empty database that `just test-postgres` made for this test.
    pub(super) async fn postgres(dir: &Path, capture: bool) -> Store {
        let (_, url) = std::env::vars()
            .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
            .expect("run nix develop -c just test-postgres");
        open(&url, dir, capture).await
    }

    async fn open(url: &str, dir: &Path, capture: bool) -> Store {
        let patience = std::time::Duration::from_secs(600);
        let connect = Store::connect(url, dir.into());
        let store = crate::store::sqlite::PATIENCE.scope(patience, connect);
        let store = store.await.unwrap();
        prepare(&store, capture).await.unwrap();
        store
    }

    #[tokio::test]
    async fn the_answers_of_the_sql_tables_are_unchanged() {
        let mut found = Vec::new();
        for (seed, capture, expected) in ANSWERS {
            let dir = tempfile::tempdir().unwrap();
            let store = short_id::seeded(seed, store(dir.path(), capture)).await;
            let lines = run(&store, seed).await.unwrap();
            // To compare them line by line.
            if let Some(dir) = std::env::var_os("CATALOG_ANSWERS") {
                let name = Path::new(&dir).join(format!("{seed}.txt"));
                std::fs::write(name, lines.join("\n")).unwrap();
            }
            for (kind, both) in [
                ("create", true),
                ("stable", true),
                ("revise", true),
                ("private", true),
                ("slug", true),
                ("consolidate", true),
                ("resource", true),
                ("profile", true),
                ("adopt", true),
                ("route", true),
                // Without capture every plan is refused.
                ("narrow route", capture),
                ("blueprint", capture),
                ("replace", true),
                ("folder", false),
                ("context", false),
                ("reserve", true),
            ] {
                let all = lines
                    .iter()
                    .filter(|line| line.contains(&format!(" {kind}: ")));
                let refused = all.clone().filter(|line| line.contains("error ")).count();
                let done = all.count() - refused;
                assert!(refused + done > 0, "{seed} {kind}");
                assert!(
                    !both || refused > 0 && done > 0,
                    "{seed} {kind} {refused} {done}"
                );
            }
            let digest = crate::digest::hex_sha256(lines.join("\n").as_bytes());
            if digest != expected {
                // A digest names no line. If the same seed answers otherwise now, the
                // answers depend on more than the seed, and these lines say on what.
                let dir = tempfile::tempdir().unwrap();
                let store = short_id::seeded(seed, self::store(dir.path(), capture)).await;
                let again = run(&store, seed).await.unwrap();
                for (line, again) in lines.iter().zip(&again).filter(|(a, b)| a != b).take(5) {
                    eprintln!("{seed}: first  {line}\n{seed}: second {again}");
                }
            }
            found.push((seed, capture, digest));
        }
        let expected = ANSWERS.map(|(seed, capture, digest)| (seed, capture, digest.to_owned()));
        assert_eq!(found, expected);
    }

    /// A statement elsewhere would use the rows a move leaves behind.
    #[test]
    fn only_these_files_name_the_catalog_tables() {
        const TABLES: [&str; 10] = [
            "agents",
            "agent_revisions",
            "agent_replacements",
            "routes",
            "policy_profiles",
            "skills",
            "mcp_servers",
            "agent_policy_profiles",
            "agent_skills",
            "agent_mcp_servers",
        ];
        fn names(text: &str) -> bool {
            ["FROM ", "INTO ", "UPDATE ", "JOIN "].iter().any(|word| {
                text.split(word).skip(1).any(|rest| {
                    let any = rest.starts_with("{table}") || rest.starts_with("agent_{table}");
                    any && text.contains("policy_profiles")
                        || TABLES.iter().any(|table| {
                            rest.strip_prefix(table).is_some_and(|after| {
                                !after.starts_with(|c: char| c.is_alphanumeric() || c == '_')
                            })
                        })
                })
            })
        }
        fn scan(dir: &Path, root: &Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    scan(&path, root, found);
                } else if path.extension().is_some_and(|kind| kind == "rs")
                    && names(&std::fs::read_to_string(&path).unwrap())
                {
                    let name = path.strip_prefix(root).unwrap().to_string_lossy();
                    found.push(name.into_owned());
                }
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        scan(&root, &root, &mut found);
        found.sort();
        assert_eq!(
            found,
            [
                // Reads for the shadow of the admission actor.
                "store/admission_shadow.rs",
                "store/agents.rs",
                "store/agents/replacement.rs",
                "store/agents/sequence.rs",
                "store/agents/sequence/neighbours.rs",
                // The reads outside a change, but for those named here.
                "store/agents/source.rs",
                "store/agents/stable.rs",
                "store/copy.rs",
                // The target of a binding.
                "store/p10_management/profiles.rs",
                "store/p10_management/tests.rs",
                "store/policy_profiles/catalog.rs",
                "store/policy_profiles/defaults.rs",
                "store/policy_profiles/fence.rs",
                "store/policy_profiles/pins.rs",
                "store/policy_profiles/registry.rs",
                "store/portolan.rs",
                "store/portolan/baseline.rs",
                "store/portolan/routes.rs",
                // Seeds the agent revision referenced by a tool grant.
                "store/quota_admission/tests.rs",
                // The revision that a new session is bound to.
                "store/session_agents.rs",
                // The agent that a shortlist or a tool grant is for.
                "store/supply.rs",
                "store/supply/tool_grants.rs",
            ]
        );
    }
}
