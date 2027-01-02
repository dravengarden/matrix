//! Person-owned routes imported with the agent catalog. Resolve only for a
//! new command. The worker uses the snapshot saved with the session.
use super::*;
use create::{Choice, No, Wanted};

pub(crate) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_agent_routes(
        owner TEXT NOT NULL,id TEXT NOT NULL,role TEXT NOT NULL,class TEXT NOT NULL,
        schema_version INTEGER NOT NULL,agent_ids TEXT NOT NULL,revision INTEGER NOT NULL,
        pinned_revisions TEXT,overlay TEXT,PRIMARY KEY(owner,id)) STRICT;",
    )?;
    Ok(())
}

#[derive(Clone)]
pub struct Pin {
    owner: String,
    id: String,
    revision: u64,
    skills: u64,
    pub(super) role: &'static str,
    /// How the work was classed, by the route or by its risk.
    pub(super) class: String,
}
impl Pin {
    /// What a call says about the route it took.
    pub(super) fn told(&self, agent: Option<&AgentRef>) -> Value {
        json!({"id":format!("@{}",self.id),"revision":self.revision,"role":self.role,"class":self.class,
            "agent_id":agent.map(|a| &a.id),"agent_revision":agent.map(|a| a.revision)})
    }
    pub(super) fn check(&self, tx: &Transaction<'_>) -> Result<()> {
        ensure!(
            tx.query_row(
                "SELECT revision FROM service_agent_routes WHERE owner=? AND id=?",
                (&self.owner, &self.id),
                |r| r.get::<_, u64>(0)
            )? == self.revision
                && skills::read(tx, &self.owner)?.0 == self.skills,
            "agent_conflict"
        );
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Overlay {
    version: u32,
    allowed_models: Vec<String>,
}

pub(super) fn choose(
    tx: &Transaction<'_>,
    owner: &str,
    name: &str,
    w: &Wanted,
    available: impl Fn(&str, &str) -> bool,
) -> Result<Choice> {
    let role = match name {
        "@coder" => "implementer",
        "@reviewer" => "reviewer",
        "@triage" => "analyst",
        _ => return Err(No("route_not_found", None).into()),
    };
    let id = &name[1..];
    let (actual,class,ids,revision,pins,overlay)=tx.query_row(
        "SELECT role,class,agent_ids,revision,pinned_revisions,overlay FROM service_agent_routes WHERE owner=? AND id=? AND schema_version=1",
        (owner,id),|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,u64>(3)?,r.get::<_,Option<String>>(4)?,r.get::<_,Option<String>>(5)?))
    ).optional()?.ok_or(No("route_not_found",None))?;
    let invalid = |_| No("invalid_route", None);
    let ids: Vec<String> = serde_json::from_str(&ids).map_err(invalid)?;
    let pins: BTreeMap<String, u64> =
        serde_json::from_str(pins.as_deref().unwrap_or("{}")).map_err(invalid)?;
    let overlay = overlay
        .as_deref()
        .map(serde_json::from_str::<Overlay>)
        .transpose()
        .map_err(invalid)?;
    if actual != role
        || w.role.as_deref().is_some_and(|r| r != role)
        || ids.len() > 16
        || !matches!(class.as_str(), "routine" | "elevated" | "critical")
        || overlay
            .as_ref()
            .is_some_and(|o| o.version != 1 || o.allowed_models.is_empty())
    {
        return Err(No("invalid_route", None).into());
    }
    let (skills, cfg) = skills::read(tx, owner)?;
    let tier = match (
        role,
        class.as_str() == "routine" && w.risk.as_deref().is_none_or(|r| r == "routine"),
    ) {
        ("reviewer", true) => &cfg.review.tiers.routine,
        ("reviewer", _) => &cfg.review.tiers.high,
        (_, true) => &cfg.delegation.executors.standard,
        _ => &cfg.delegation.executors.complex,
    };
    let class = match w.risk.as_deref() {
        Some("critical") if class == "routine" => "critical".into(),
        Some(risk) if risk != "routine" && class == "routine" => "elevated".into(),
        _ => class,
    };
    let agents = profiles::list(tx, owner)?;
    for c in tier.iter() {
        let Some(preset) = route_review::choice(c) else {
            continue;
        };
        if overlay
            .as_ref()
            .is_some_and(|o| !o.allowed_models.iter().any(|m| m == preset.model))
        {
            continue;
        }
        for key in &ids {
            let Some(p) = agents.iter().find(|a| a.key().id == *key && !a.archived()) else {
                continue;
            };
            if pins.get(key).is_some_and(|rev| *rev != p.key().revision) {
                continue;
            }
            let (provider, account, model, effort) = p.runs();
            if model.is_none()
                && effort.is_none()
                && w.effort.is_none()
                && let Some((source, id)) =
                    w.route_preset.as_deref().and_then(|v| v.split_once('/'))
                && source == provider
                && id != preset.id
            {
                continue;
            }
            if !available(&provider, &account)
                || provider != c.provider
                || provider.starts_with("claude")
                || w.effort.is_some() && !p.overridable()
                || model.as_deref().is_some_and(|m| m != preset.model)
                || w.effort
                    .as_ref()
                    .or(effort.as_ref())
                    .is_some_and(|e| e != preset.effort)
            {
                continue;
            }
            return Ok(Choice {
                provider,
                account: Some(account),
                agent: Some(p.key()),
                model: Some(preset.model.into()),
                effort: Some(preset.effort.into()),
                route: Some(Pin {
                    owner: owner.into(),
                    id: id.into(),
                    revision,
                    skills,
                    role,
                    class,
                }),
            });
        }
    }
    Err(No(
        if w.effort.is_some() {
            "override_denied"
        } else {
            "route_exhausted"
        },
        None,
    )
    .into())
}

#[test]
fn named_route_is_scoped_and_pinned() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    let tx = db.transaction()?;
    install(&tx)?;
    profiles::install(&tx)?;
    skills::install(&tx)?;
    profiles::seed(
        &tx,
        "owner",
        &profiles::Accounts::from([("codex".into(), "one".into())]),
    )?;
    let key = profiles::list(&tx, "owner")?.remove(0).key();
    tx.execute("INSERT INTO service_agent_routes VALUES('owner','coder','implementer','routine',1,?,1,NULL,NULL)",[json!([key.id]).to_string()])?;
    let select = |owner| choose(&tx, owner, "@coder", &Wanted::default(), |_, _| true);
    assert!(select("other").is_err());
    let chosen = select("owner")?;
    assert_eq!(chosen.agent.unwrap().id, key.id);
    profiles::seed(
        &tx,
        "owner",
        &profiles::Accounts::from([("codex".into(), "two".into())]),
    )?;
    let other = profiles::list(&tx, "owner")?
        .into_iter()
        .find(|a| a.runs().1 == "two")
        .unwrap()
        .key();
    tx.execute(
        "UPDATE service_agent_routes SET agent_ids=?",
        [json!([key.id, other.id]).to_string()],
    )?;
    let second = choose(
        &tx,
        "owner",
        "@coder",
        &Wanted::default(),
        |provider, account| provider == "codex" && account == "two",
    )?;
    assert_eq!(second.agent.unwrap().id, other.id);
    assert!(choose(&tx, "owner", "@coder", &Wanted::default(), |_, _| false).is_err());
    tx.execute(
        "UPDATE service_agent_routes SET agent_ids=?",
        [json!([key.id]).to_string()],
    )?;
    let pin = chosen.route.unwrap();
    pin.check(&tx)?;
    tx.execute(
        "UPDATE service_agent_routes SET revision=2,pinned_revisions=?",
        [json!({(key.id):key.revision+1}).to_string()],
    )?;
    assert!(pin.check(&tx).is_err());
    assert!(select("owner").is_err());
    Ok(())
}
