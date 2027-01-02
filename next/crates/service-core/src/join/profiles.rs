//! An agent is a versioned owner document, independent of account placement.
//! A session's binding and initial options commit with its creation receipt.
use super::*;
use rusqlite::{OptionalExtension, Transaction};
use std::collections::BTreeSet;
pub(crate) mod carry;
pub(crate) type Accounts = BTreeSet<(String, String)>;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Draft {
    name: String,
    runtime: String,
    backend: String,
    account_id: String,
    model: Option<String>,
    effort: Option<String>,
    allow_session_override: bool,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Profile {
    id: String,
    revision: u64,
    slug: String,
    archived: bool,
    #[serde(flatten)]
    draft: Draft,
}
#[derive(Deserialize, Serialize, Clone)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Change {
    Create {
        draft: Draft,
    },
    Edit {
        id: String,
        expected_revision: u64,
        draft: Draft,
    },
    Duplicate {
        id: String,
        expected_revision: u64,
        name: String,
    },
    Archive {
        id: String,
        expected_revision: u64,
    },
    Slug {
        id: String,
        expected_revision: u64,
        slug: String,
    },
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Mutation {
    operation: String,
    edit: Change,
}

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS service_agents(
        owner TEXT NOT NULL,id TEXT NOT NULL,slug TEXT NOT NULL,body BLOB NOT NULL,
        PRIMARY KEY(owner,id),UNIQUE(owner,slug)) STRICT;
        CREATE TABLE IF NOT EXISTS service_agent_seeds(
        owner TEXT NOT NULL,provider TEXT NOT NULL,scope TEXT NOT NULL,PRIMARY KEY(owner,provider,scope)) STRICT;
        CREATE TABLE IF NOT EXISTS service_agent_receipts(
        owner TEXT NOT NULL,operation TEXT NOT NULL,hash BLOB NOT NULL,answer BLOB NOT NULL,
        PRIMARY KEY(owner,operation)) STRICT;
        CREATE TABLE IF NOT EXISTS service_agent_bindings(
        session TEXT PRIMARY KEY,body BLOB NOT NULL) STRICT;")?;
    Ok(())
}
fn slug(name: &str) -> String {
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join("-")
}
fn new(tx: &Transaction<'_>, owner: &str, draft: Draft) -> Result<Profile> {
    let mut random = [0u8; 10];
    ids::fill(&mut random).map_err(|_| anyhow::anyhow!("no random source"))?;
    let suffix: String = random
        .iter()
        .map(|b| b"0123456789abcdefghjkmnpqrstvwxyz"[(b & 31) as usize] as char)
        .collect();
    let mut label = slug(&draft.name);
    if label.is_empty() {
        label = format!("agent-{suffix}");
    }
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_agents WHERE owner=? AND slug=?)",
        (owner, &label),
        |r| r.get::<_, bool>(0),
    )? {
        label = format!("{label}-{suffix}");
    }
    ensure!(
        tx.query_row(
            "SELECT count(*) FROM service_agents WHERE owner=?",
            [owner],
            |r| r.get::<_, u64>(0)
        )? < 512,
        "agent limit"
    );
    Ok(Profile {
        id: format!("agt_{suffix}"),
        revision: 1,
        slug: label,
        archived: false,
        draft,
    })
}
fn save(tx: &Transaction<'_>, owner: &str, p: &Profile) -> Result<()> {
    let bytes = serde_json::to_vec(p)?;
    if p.revision == 1 {
        tx.execute(
            "INSERT INTO service_agents VALUES(?,?,?,?)",
            (owner, &p.id, &p.slug, bytes),
        )?;
    } else {
        ensure!(
            tx.execute(
                "UPDATE service_agents SET slug=?,body=? WHERE owner=? AND id=?",
                (&p.slug, bytes, owner, &p.id)
            )? == 1,
            "agent missing"
        );
    }
    Ok(())
}
pub(crate) fn seed(tx: &Transaction<'_>, owner: &str, accounts: &Accounts) -> Result<()> {
    for (provider, scope) in accounts {
        if tx.execute(
            "INSERT OR IGNORE INTO service_agent_seeds VALUES(?,?,?)",
            (owner, provider, scope),
        )? == 0
        {
            continue;
        }
        let name = match provider.as_str() {
            "codex" => "Codex",
            "antigravity" => "Antigravity",
            "grok" => "Grok",
            other => other,
        };
        let p = new(
            tx,
            owner,
            Draft {
                name: name.to_owned(),
                runtime: provider.clone(),
                backend: provider.clone(),
                account_id: scope.clone(),
                model: None,
                effort: None,
                allow_session_override: true,
            },
        )?;
        save(tx, owner, &p)?;
    }
    Ok(())
}
fn read(tx: &Transaction<'_>, owner: &str, id: &str, revision: u64) -> Result<Profile> {
    let bytes: Vec<u8> = tx.query_row(
        "SELECT body FROM service_agents WHERE owner=? AND id=?",
        (owner, id),
        |r| r.get(0),
    )?;
    let p: Profile = serde_json::from_slice(&bytes)?;
    ensure!(
        !p.archived && p.id == id && p.revision == revision,
        "stale agent"
    );
    Ok(p)
}
/// The agent of the owner, if this is still its newest revision.
pub(super) fn current(tx: &Transaction<'_>, owner: &str, agent: &AgentRef) -> Result<Profile> {
    read(tx, owner, &agent.id, agent.revision)
}
pub(crate) fn list(tx: &Transaction<'_>, owner: &str) -> Result<Vec<Profile>> {
    let mut stmt = tx.prepare("SELECT body FROM service_agents WHERE owner=? ORDER BY rowid")?;
    stmt.query_map([owner], |r| r.get::<_, Vec<u8>>(0))?
        .map(|row| Ok(serde_json::from_slice(&row?)?))
        .collect()
}
/// The agent with this ID or slug.
pub(super) fn find(tx: &Transaction<'_>, owner: &str, name: &str) -> Result<Option<Profile>> {
    Ok(list(tx, owner)?
        .into_iter()
        .find(|p| !p.archived && (p.id == name || p.slug == name)))
}
impl Profile {
    pub(super) fn archived(&self) -> bool {
        self.archived
    }
    pub(super) fn key(&self) -> AgentRef {
        AgentRef {
            id: self.id.clone(),
            revision: self.revision,
        }
    }
    pub(super) fn overridable(&self) -> bool {
        self.draft.allow_session_override
    }
    /// Provider, account, model and effort.
    pub(super) fn runs(&self) -> (String, String, Option<String>, Option<String>) {
        let d = self.draft.clone();
        (d.runtime, d.account_id, d.model, d.effort)
    }
}
fn valid(d: &Draft, accounts: &Accounts, options: bool) -> bool {
    let text = |s: &str| {
        !s.is_empty() && s.trim() == s && s.len() <= 128 && !s.chars().any(char::is_control)
    };
    d.backend == d.runtime
        && accounts.contains(&(d.runtime.clone(), d.account_id.clone()))
        && text(&d.name)
        && d.model.as_deref().is_none_or(|m| options && text(m))
        && d.effort
            .as_deref()
            .is_none_or(|e| options && d.model.is_some() && text(e))
}
pub(crate) fn edit(
    tx: &Transaction<'_>,
    owner: &str,
    q: Mutation,
    accounts: &Accounts,
    options: bool,
    recent: bool,
) -> Result<Option<Profile>> {
    use sha2::{Digest as _, Sha256};
    ensure!(
        crate::id("operation", &q.operation).is_ok(),
        "invalid operation"
    );
    let hash = Sha256::digest(serde_json::to_vec(&q)?).to_vec();
    if let Some((old, answer)) = tx
        .query_row(
            "SELECT hash,answer FROM service_agent_receipts WHERE owner=? AND operation=?",
            (owner, &q.operation),
            |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)),
        )
        .optional()?
    {
        ensure!(hash == old, "operation conflict");
        return Ok(Some(serde_json::from_slice(&answer)?));
    }
    let p = match q.edit {
        Change::Create { draft } => new(tx, owner, draft)?,
        Change::Duplicate {
            id,
            expected_revision,
            name,
        } => {
            let mut d = read(tx, owner, &id, expected_revision)?.draft;
            d.name = name;
            new(tx, owner, d)?
        }
        Change::Edit {
            id,
            expected_revision,
            draft,
        } => {
            let mut p = read(tx, owner, &id, expected_revision)?;
            let d = &p.draft;
            ensure!(
                d.runtime == draft.runtime && d.account_id == draft.account_id,
                "replacement required"
            );
            if !recent
                && (d.model != draft.model
                    || d.effort != draft.effort
                    || (!d.allow_session_override && draft.allow_session_override))
            {
                return Ok(None);
            }
            p.draft = draft;
            p.revision += 1;
            p
        }
        Change::Archive {
            id,
            expected_revision,
        } => {
            let mut p = read(tx, owner, &id, expected_revision)?;
            p.archived = true;
            p.revision += 1;
            p
        }
        Change::Slug {
            id,
            expected_revision,
            slug: label,
        } => {
            let mut p = read(tx, owner, &id, expected_revision)?;
            ensure!(
                !label.is_empty() && label.len() <= 150 && slug(&label) == label,
                "invalid slug"
            );
            p.slug = label;
            p.revision += 1;
            p
        }
    };
    ensure!(
        p.revision <= 9007199254740991 && (p.archived || valid(&p.draft, accounts, options)),
        "invalid definition"
    );
    save(tx, owner, &p)?;
    tx.execute(
        "INSERT INTO service_agent_receipts VALUES(?,?,?,?)",
        (owner, q.operation, hash, serde_json::to_vec(&p)?),
    )?;
    Ok(Some(p))
}
pub(super) fn binding(tx: &Transaction<'_>, session: &str) -> Result<Option<AgentRef>> {
    Ok(snapshot(tx, session)?.map(|p| AgentRef {
        id: p.id,
        revision: p.revision,
    }))
}
// Copy the revision in force when the source started, even after archival.
pub(super) fn inherit(tx: &Transaction<'_>, source: &str, session: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO service_agent_bindings SELECT ?,body FROM service_agent_bindings WHERE session=?",
        (session, source),
    )?;
    Ok(())
}
pub(super) fn allows_override(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    Ok(snapshot(tx, session)?.is_none_or(|p| p.draft.allow_session_override))
}
fn snapshot(tx: &Transaction<'_>, session: &str) -> Result<Option<Profile>> {
    let row: Option<Vec<u8>> = tx
        .query_row(
            "SELECT body FROM service_agent_bindings WHERE session=?",
            [session],
            |r| r.get(0),
        )
        .optional()?;
    Ok(row.map(|b| serde_json::from_slice(&b)).transpose()?)
}
pub(super) fn selected(
    tx: &Transaction<'_>,
    owner: &Principal,
    scope: &str,
    provider: &str,
    agent: &AgentRef,
) -> Result<Profile> {
    let Principal::Person(subject) = owner else {
        bail!("person required")
    };
    let profile = read(tx, subject, &agent.id, agent.revision)?;
    let d = &profile.draft;
    ensure!(
        d.runtime == provider && d.account_id == scope,
        "wrong placement"
    );
    Ok(profile)
}

pub(super) fn bind(
    tx: &Transaction<'_>,
    session: &str,
    owner: &Principal,
    scope: &str,
    provider: &str,
    initial: &serde_json::Map<String, Value>,
    agent: &AgentRef,
) -> Result<()> {
    let profile = selected(tx, owner, scope, provider, agent)?;
    let d = &profile.draft;
    let mut expected = serde_json::Map::new();
    if let Some(m) = &d.model {
        expected.insert("model".into(), json!(m));
    }
    if let Some(e) = &d.effort {
        expected.insert(
            if provider == "antigravity" {
                "thought_level"
            } else {
                "reasoning_effort"
            }
            .into(),
            json!(e),
        );
    }
    // A model chosen with Auto effort has no thought_level. Only a locked
    // profile must match the fallback model and effort as a pair.
    if provider == "antigravity" && !d.allow_session_override && initial.contains_key("model") {
        models::complete(&mut expected, None);
    }
    let model = initial.get("model").and_then(Value::as_str);
    let effort = initial
        .get("reasoning_effort")
        .or_else(|| initial.get("thought_level"))
        .and_then(Value::as_str);
    for (asked, expected) in [
        (model, expected.get("model").and_then(Value::as_str)),
        (
            effort,
            expected
                .get("reasoning_effort")
                .or_else(|| expected.get("thought_level"))
                .and_then(Value::as_str),
        ),
    ] {
        ensure!(
            asked == expected || (asked.is_some() && d.allow_session_override),
            "wrong defaults"
        );
    }
    tx.execute(
        "INSERT INTO service_agent_bindings VALUES(?,?)",
        (session, serde_json::to_vec(&profile)?),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn model_override_with_auto_effort_keeps_profile_limits() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let tx = db.transaction()?;
        install(&tx)?;
        let accounts = Accounts::from([("antigravity".into(), "one".into())]);
        seed(&tx, "owner", &accounts)?;
        let profile = list(&tx, "owner")?.remove(0);
        let key = AgentRef {
            id: profile.id.clone(),
            revision: profile.revision,
        };
        let owner = Principal::Person("owner".into());
        let launch = |session, key, mut options| {
            models::complete(&mut options, None);
            bind(&tx, session, &owner, "one", "antigravity", &options, key)
        };
        let other = serde_json::from_value::<serde_json::Map<String, Value>>(
            json!({"model":"gemini-helium"}),
        )?;
        launch("selected", &key, other.clone())?;
        let mut draft = profile.draft;
        draft.allow_session_override = false;
        let change = Mutation {
            operation: "lock".into(),
            edit: Change::Edit {
                id: key.id.clone(),
                expected_revision: key.revision,
                draft,
            },
        };
        let key = AgentRef {
            id: profile.id.clone(),
            revision: edit(&tx, "owner", change, &accounts, true, true)?
                .unwrap()
                .revision,
        };
        assert!(launch("different", &key, other).is_err());
        assert!(binding(&tx, "different")?.is_none());
        launch("default", &key, Default::default())?;
        Ok(())
    }

    #[test]
    fn revision_and_account_are_pinned_before_launch() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let tx = db.transaction()?;
        install(&tx)?;
        let accounts = Accounts::from([("codex".into(), "one".into())]);
        seed(&tx, "owner", &accounts)?;
        let p = list(&tx, "owner")?.remove(0);
        let key = AgentRef {
            id: p.id.clone(),
            revision: 1,
        };
        let owner = Principal::Person("owner".into());
        let bind_one = |session, scope| {
            bind(
                &tx,
                session,
                &owner,
                scope,
                "codex",
                &Default::default(),
                &key,
            )
        };
        assert!(bind_one("wrong", "other").is_err());
        bind_one("original", "one")?;
        let change = |op: &str, e, recent| {
            edit(
                &tx,
                "owner",
                Mutation {
                    operation: op.into(),
                    edit: e,
                },
                &accounts,
                true,
                recent,
            )
        };
        let mut d = p.draft.clone();
        d.model = Some("next".into());
        d.allow_session_override = false;
        let e = Change::Edit {
            id: p.id.clone(),
            expected_revision: 1,
            draft: d,
        };
        assert!(change("edit", e.clone(), false)?.is_none());
        assert_eq!(change("edit", e.clone(), true)?.unwrap().revision, 2);
        assert_eq!(change("edit", e.clone(), false)?.unwrap().revision, 2);
        assert!(change("other", e, true).is_err());
        assert!(bind_one("stale", "one").is_err());
        let locked = AgentRef {
            id: p.id.clone(),
            revision: 2,
        };
        let options = serde_json::from_value(json!({"model":"next"}))?;
        bind(&tx, "locked", &owner, "one", "codex", &options, &locked)?;
        let copy = change(
            "copy",
            Change::Duplicate {
                id: p.id.clone(),
                expected_revision: 2,
                name: "Copy".into(),
            },
            false,
        )?
        .unwrap();
        assert_ne!(p.id, copy.id);
        change(
            "archive",
            Change::Archive {
                id: p.id.clone(),
                expected_revision: 2,
            },
            false,
        )?;
        assert!(read(&tx, "owner", &p.id, 3).is_err());
        assert_eq!(binding(&tx, "original")?, Some(key));
        assert!(allows_override(&tx, "original")?);
        inherit(&tx, "locked", "fork")?;
        assert_eq!(binding(&tx, "fork")?, Some(locked));
        assert!(!allows_override(&tx, "fork")?);
        let blocked = tx
            .prepare(include_str!("profile_rollback.sql"))?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        assert_eq!(blocked, ["fork", "locked"]);
        assert_eq!(snapshot(&tx, "original")?.unwrap().draft.model, None);
        assert!(list(&tx, "other")?.is_empty());
        seed(&tx, "owner", &accounts)?;
        assert_eq!(list(&tx, "owner")?.len(), 2);
        Ok(())
    }
}
