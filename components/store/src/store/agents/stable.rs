//! Slugs belong to heads. Neither a catalog refresh nor an Identity edit renames one.
use super::*;
use crate::session_folders::defaults::DefaultKey;
use serde_json::Value;

pub fn base_slug(runtime: &str, handle: &str) -> Result<String> {
    let prefix = match runtime {
        "claude-code" | "claude" => "claude",
        "matrix-pi" | "pi" => "pi",
        "deepseek-harness" | "deepseek" => "deepseek",
        "codex" | "antigravity" | "grok" => runtime,
        _ => anyhow::bail!("unknown_runtime"),
    };
    ensure!(
        handle.len() <= 128
            && handle.split('-').all(|s| !s.is_empty()
                && s.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())),
        "identity_handle_required"
    );
    Ok(format!("{prefix}-{handle}"))
}

pub fn configuration(d: &AgentRevision) -> AgentRevision {
    let mut key = d.clone();
    key.model = Value::Null;
    key.effort = Value::Null;
    key.override_policy.remove("preset");
    key
}

impl Store {
    pub async fn agent_identity(
        &self,
        owner: &str,
        d: &AgentRevision,
    ) -> Result<(String, String, i64)> {
        let (handle, kind, revision): (String, String, i64) = both!(self, db, {
            sql::query_as("SELECT i.handle,e.kind,i.revision FROM provider_accounts p JOIN entitlements e ON e.owner_user_id=p.owner_user_id AND e.entitlement_id=p.entitlement_id JOIN identities i ON i.owner_user_id=e.owner_user_id AND i.identity_id=e.identity_id AND i.vendor=e.vendor WHERE p.owner_user_id=$1 AND p.account_id=$2 AND i.handle IS NOT NULL")
 .bind(owner).bind(&d.account_id).fetch_optional(&db.pool).await?.context("identity_handle_required")?
        });
        Ok((base_slug(&d.runtime, &handle)?, kind, revision))
    }
    pub async fn proposed_slug(
        &self,
        owner: &str,
        id: Option<&str>,
        d: &AgentRevision,
    ) -> Result<String> {
        let (base, kind, _) = self.agent_identity(owner, d).await?;
        let rows = self.agents(owner).await?;
        let mut slug = base.clone();
        for (key, a) in &rows {
            if Some(key.as_str()) == id {
                continue;
            }
            let other = &a.definition;
            // An existing legacy head may be chosen as the canonical default.
            // New heads and replacements can never add a model-only sibling.
            if !a.archived
                && (id.is_none() || a.slug.is_some())
                && configuration(d) == configuration(other)
            {
                anyhow::bail!("duplicate_agent");
            }
            if a.slug.as_ref() != Some(&base) {
                continue;
            }
            let (_, access, _) = self.agent_identity(owner, other).await?;
            let qualifier = if kind != access {
                if kind == "subscription" { "sub" } else { "api" }
            } else if d.account_id == other.account_id && restricted(d, other) {
                "review"
            } else {
                anyhow::bail!("slug_conflict")
            };
            slug = format!("{base}-{qualifier}");
        }
        ensure!(
            !rows.iter().any(|(key, a)| Some(key.as_str()) != id
                && (a.slug.as_ref() == Some(&slug) || a.name == slug)),
            "slug_conflict"
        );
        Ok(slug)
    }

    pub async fn create_stable_agent(
        &self,
        owner: &str,
        name: &str,
        d: &AgentRevision,
    ) -> Result<String> {
        let slug = self.proposed_slug(owner, None, d).await?;
        let id = crate::model::short_id::mint_m("agt");
        self.write_agent(owner, &id, name, d, Write::Stable(slug))
            .await?;
        Ok(id)
    }

    pub async fn ensure_unreferenced(&self, owner: &str, id: &str) -> Result<()> {
        // A pending replacement does not retire the approved active binding.
        let referenced: Option<String> = both!(self, db, {
            sql::query_scalar(
                "SELECT a.id FROM automations a
              JOIN automation_revision_bindings b ON b.owner_user_id=a.owner_user_id
                AND b.revision_id IN (a.active_revision_id,a.pending_revision_id)
              JOIN binding_snapshots s ON s.owner_user_id=b.owner_user_id AND s.id=b.snapshot_id
              WHERE a.owner_user_id=$1 AND s.agent_id=$2 AND a.state<>'archived' LIMIT 1",
            )
            .bind(owner)
            .bind(id)
            .fetch_optional(&db.pool)
            .await?
        });
        ensure!(referenced.is_none(), "agent_in_use");
        for f in self.load_session_folders().await? {
            ensure!(
                f.owner_user_id.as_deref() != Some(owner)
                    || f.defaults
                        .get(&DefaultKey::DefaultAgentId)
                        .and_then(Option::as_deref)
                        != Some(id),
                "agent_in_use"
            );
        }
        let routes: Vec<String> = both!(self, db, {
            sql::query_scalar("SELECT agent_ids FROM routes WHERE owner_user_id=$1")
                .bind(owner)
                .fetch_all(&db.pool)
                .await?
        });
        for raw in routes {
            ensure!(
                !serde_json::from_str::<Vec<String>>(&raw)?
                    .iter()
                    .any(|s| s == id),
                "agent_in_use"
            );
        }
        Ok(())
    }

    pub async fn consolidate_agents(
        &self,
        owner: &str,
        slug: &str,
        canonical: &(String, Agent),
        aliases: &[&(String, Agent)],
    ) -> Result<()> {
        let guard = self.portolan.admit().await?;
        let (id, head) = canonical;
        ensure!(!head.archived && head.alias_of.is_none(), "agent_conflict");
        let (base, _, _) = self.agent_identity(owner, &head.definition).await?;
        ensure!(
            head.slug.as_deref() == Some(slug)
                || slug == base
                || ["api", "sub", "review"]
                    .iter()
                    .any(|q| slug == format!("{base}-{q}")),
            "slug_conflict"
        );
        both!(self, db, {
            let mut tx = sql::begin(&db.pool).await?;
            let changed=sql::query("UPDATE agents SET slug=$3 WHERE owner_user_id=$1 AND id=$2 AND current_revision=$4 AND archived=FALSE AND (slug IS NULL OR slug=$3)")
 .bind(owner).bind(id).bind(slug).bind(head.current_revision).execute(&mut *tx).await?;
            ensure!(changed.rows_affected() == 1, "agent_conflict");
            for (alias, a) in aliases {
                ensure!(
                    alias != id && configuration(&a.definition) == configuration(&head.definition),
                    "agent_conflict"
                );
                let changed=sql::query("UPDATE agents SET archived=TRUE,alias_of=$3 WHERE owner_user_id=$1 AND id=$2 AND current_revision=$4 AND archived=FALSE AND slug IS NULL AND NOT EXISTS(SELECT 1 FROM agents WHERE owner_user_id=$1 AND alias_of=$2)")
 .bind(owner).bind(alias).bind(id).bind(a.current_revision).execute(&mut *tx).await?;
                ensure!(changed.rows_affected() == 1, "agent_conflict");
                if guard.enabled {
                    use crate::store::portolan;
                    let projection = portolan::tombstone("agents", alias);
                    let digest = crate::digest::hex_sha256(projection.as_bytes());
                    db.append_portolan(
                        &mut tx,
                        portolan::Edit {
                            owner,
                            operation: &format!("agent-alias-{alias}"),
                            digest: &digest,
                            agent_session: None,
                            base: None,
                            projection,
                            privileged: false,
                        },
                    )
                    .await?;
                }
            }
            sql::commit(tx).await?;
        });
        if guard.enabled && !aliases.is_empty() {
            self.portolan.notify.notify_one();
        }
        Ok(())
    }
}
pub fn restricted(a: &AgentRevision, b: &AgentRevision) -> bool {
    let pairs = [
        (&a.tools, &b.tools),
        (&a.skills, &b.skills),
        (&a.mcp_bindings, &b.mcp_bindings),
    ];
    pairs.iter().all(|(x, y)| x.iter().all(|i| y.contains(i)))
        && pairs.iter().any(|(x, y)| x.len() < y.len())
}

#[test]
fn stable_handles() {
    for name in ["", "a--b", "-lark", "a-", "A", "a_b", "@coder", "é"] {
        assert!(base_slug("codex", name).is_err());
    }
    assert_eq!(base_slug("matrix-pi", "lark-2").unwrap(), "pi-lark-2");
    assert!(base_slug("other", "lark").is_err());
}
