//! Projection-only access. Event bodies never enter the Card reader.
use super::{StorageBackend, Store, observed_sql as sql};
use anyhow::Result;
macro_rules! both {
    ($store:expr,$db:ident,$body:block) => {
        match &$store.backend {
            StorageBackend::Postgres($db) => $body,
            StorageBackend::Sqlite($db) => $body,
        }
    };
}
macro_rules! agent_join {
    ($columns:literal,$ids:literal)=>{concat!($columns,
        " FROM agents a JOIN agent_revisions r ON r.owner_user_id=a.owner_user_id AND r.agent_id=a.id AND r.revision=a.current_revision AND r.schema_version=1 WHERE a.owner_user_id=$1 AND a.id IN (",$ids,")")};
}
pub(super) fn resource_table(kind: &str) -> Result<&'static str> {
    match kind {
        "skill" => Ok("skills"),
        "mcp_server" => Ok("mcp_servers"),
        "policy_profile" => Ok("policy_profiles"),
        _ => anyhow::bail!("invalid resource"),
    }
}
impl Store {
    pub async fn card_resource_keys(
        &self,
        owner: &str,
        kind: &str,
    ) -> Result<Vec<(String, i64, i64)>> {
        let query = if kind == "automation" {
            "SELECT id,CAST(0 AS BIGINT),CAST(0 AS BIGINT) FROM automations WHERE owner_user_id=$1 ORDER BY id LIMIT 301".to_owned()
        } else {
            let table = resource_table(kind)?;
            format!("SELECT r.id,r.revision,COUNT(a.id)
            FROM {table} r LEFT JOIN agent_{table} b ON b.owner_user_id=r.owner_user_id AND b.resource_id=r.id
            LEFT JOIN agents a ON a.owner_user_id=b.owner_user_id AND a.id=b.agent_id AND a.current_revision=b.agent_revision AND NOT a.archived
            WHERE r.owner_user_id=$1 AND NOT r.archived AND r.schema_version=1 AND NOT EXISTS(SELECT 1 FROM {table} h WHERE h.owner_user_id=r.owner_user_id AND h.id=r.id AND h.revision>r.revision)
            GROUP BY r.id,r.revision ORDER BY r.id LIMIT 301")
        };
        Ok(both!(self, db, {
            sql::query_as(&query)
                .bind(owner)
                .fetch_all(&db.pool)
                .await?
        }))
    }
    pub async fn card_automation(
        &self,
        owner: &str,
        id: &str,
    ) -> Result<(String, String, Option<String>, Option<String>)> {
        Ok(both!(self, db, {
            sql::query_as("SELECT title,state,active_revision_id,pending_revision_id FROM automations WHERE owner_user_id=$1 AND id=$2").bind(owner).bind(id).fetch_one(&db.pool).await?
        }))
    }
    pub async fn card_usage(&self, owner: &str, kind: &str, id: &str) -> Result<(i64, i64)> {
        let field = match kind {
            "agent" => "a.agent_id",
            "account" => "a.provider_account_id",
            _ => anyhow::bail!("invalid usage kind"),
        };
        let query = format!(
            "SELECT COUNT(DISTINCT a.session_id),COUNT(*) FROM session_agents a JOIN sessions s ON s.id=a.session_id WHERE COALESCE(s.owner_user_id,CASE WHEN s.required_policy_schema=1 THEN 'local' END)=$1 AND NOT s.system AND {field}=$2"
        );
        Ok(both!(self, db, {
            sql::query_as(&query)
                .bind(owner)
                .bind(id)
                .fetch_one(&db.pool)
                .await?
        }))
    }
    pub async fn card_bindings(
        &self,
        owner: &str,
        kind: &str,
        id: &str,
        offset: usize,
        take: usize,
    ) -> Result<(String, usize, Vec<(i64, String)>)> {
        use futures::TryStreamExt;
        use sha2::{Digest, Sha256};
        let table = resource_table(kind)?;
        let query = format!(
            "SELECT b.resource_revision,b.agent_id FROM agent_{table} b JOIN agents a ON a.owner_user_id=b.owner_user_id AND a.id=b.agent_id AND a.current_revision=b.agent_revision WHERE b.owner_user_id=$1 AND b.resource_id=$2 AND NOT a.archived ORDER BY b.agent_id,b.resource_revision"
        );
        // One statement snapshot for both the digest and page. Keep only the
        // admitted window, even for a resource shared across many Agents.
        Ok(both!(self, db, {
            let mut stream = sql::query_as::<_, (i64, String)>(&query)
                .bind(owner)
                .bind(id)
                .fetch(&db.pool);
            let mut digest = Sha256::new();
            let mut count = 0;
            let mut page = Vec::new();
            while let Some((rev, agent)) = stream.try_next().await? {
                digest.update((agent.len() as u64).to_be_bytes());
                digest.update(agent.as_bytes());
                digest.update(rev.to_be_bytes());
                if count >= offset && page.len() < take {
                    page.push((rev, agent));
                }
                count += 1;
            }
            (format!("{:x}", digest.finalize()), count, page)
        }))
    }
    /// Project keys only. The Controller applies the same picker filter
    /// used for `MachineSummary` before counting or materializing workspaces.
    pub async fn card_machine_keys(&self, enrolled: bool) -> Result<Vec<(String, String)>> {
        Ok(match &self.backend {
            StorageBackend::Postgres(db)=>sql::query_as("SELECT id, COALESCE((SELECT jsonb_agg(w->>'id') FROM jsonb_array_elements(inventory->'workspaces') w),'[]'::jsonb)::text FROM machines WHERE revoked_at IS NULL AND (NOT $1 OR public_key IS NOT NULL) LIMIT 301")
                .bind(enrolled).fetch_all(&db.pool).await?,
            StorageBackend::Sqlite(db)=>sql::query_as("SELECT id, (SELECT json_group_array(json_extract(w.value,'$.id')) FROM json_each(inventory,'$.workspaces') w) FROM machines WHERE revoked_at_ms IS NULL AND (NOT $1 OR public_key IS NOT NULL) LIMIT 301")
                .bind(enrolled).fetch_all(&db.pool).await?,
        })
    }
    pub async fn card_route_members(
        &self,
        owner: &str,
        id: &str,
    ) -> Result<Option<(String, Option<String>)>> {
        Ok(both!(self, db, {
            sql::query_as("SELECT agent_ids,pinned_revisions FROM routes WHERE owner_user_id=$1 AND id=$2 AND schema_version=1")
                .bind(owner).bind(id).fetch_optional(&db.pool).await?
        }))
    }
    pub async fn card_account_count(&self, owner: &str) -> Result<i64> {
        Ok(match &self.backend {
            StorageBackend::Postgres(db)=>sql::query_scalar("SELECT COALESCE((SELECT jsonb_array_length(value::jsonb->'accounts') FROM provider_account_registries WHERE owner_user_id=$1),0)::bigint")
                .bind(owner).fetch_one(&db.pool).await?,
            StorageBackend::Sqlite(db)=>sql::query_scalar("SELECT COALESCE((SELECT json_array_length(value,'$.accounts') FROM provider_account_registries WHERE owner_user_id=$1),0)")
                .bind(owner).fetch_one(&db.pool).await?,
        })
    }
    pub async fn card_event_bounds(&self, id: &str) -> Result<(Option<i64>, Option<i64>)> {
        Ok(both!(self, db, {
            sql::query_as("SELECT (SELECT MIN(seq) FROM events WHERE session_id=$1),(SELECT MAX(seq) FROM events WHERE session_id=$1)").bind(id).fetch_one(&db.pool).await?
        }))
    }
    pub async fn card_positions(
        &self,
        id: &str,
        after: i64,
        high: i64,
        take: i64,
    ) -> Result<Vec<i64>> {
        anyhow::ensure!((1..=32).contains(&take), "invalid take");
        Ok(both!(self, db, {
            sql::query_scalar("SELECT seq FROM events WHERE session_id=$1 AND seq>$2 AND seq<=$3 ORDER BY seq LIMIT $4").bind(id).bind(after).bind(high).bind(take).fetch_all(&db.pool).await?
        }))
    }
    // Only index columns cross the Store boundary. One extra row signals
    // an incomplete index and prevents partial counts.
    pub async fn card_agent_index(&self, owner: &str) -> Result<Vec<(String, String, bool)>> {
        Ok(both!(self, db, {
            sql::query_as(
                "SELECT id,name,archived FROM agents WHERE owner_user_id=$1 ORDER BY id LIMIT 4097",
            )
            .bind(owner)
            .fetch_all(&db.pool)
            .await?
        }))
    }
    // Both engines support the JSON text extraction operator. Restrict
    // the join to already authorized keys, including for policy counting.
    pub async fn card_agent_policy_count(&self, owner: &str, ids: &[String]) -> Result<usize> {
        let keys = serde_json::to_string(ids)?;
        let count: i64 = match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_scalar(concat!(
                    "SELECT COUNT(*) FROM (SELECT DISTINCT ",
                    agent_join!(
                        "r.payload::jsonb->>'backend_id',r.payload::jsonb->>'account_id'",
                        "SELECT jsonb_array_elements_text($2::jsonb)"
                    ),
                    ") AS pairs"
                ))
                .bind(owner)
                .bind(&keys)
                .fetch_one(&db.pool)
                .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_scalar(concat!(
                    "SELECT COUNT(*) FROM (SELECT DISTINCT ",
                    agent_join!(
                        "r.payload->>'backend_id',r.payload->>'account_id'",
                        "SELECT value FROM json_each($2)"
                    ),
                    ") AS pairs"
                ))
                .bind(owner)
                .bind(&keys)
                .fetch_one(&db.pool)
                .await?
            }
        };
        Ok(count.try_into()?)
    }
    pub async fn card_agent_decisions(
        &self,
        owner: &str,
        ids: &[String],
    ) -> Result<Vec<super::reader_floor::AgentDecision>> {
        let keys = serde_json::to_string(ids)?;
        let rows=match &self.backend {
            StorageBackend::Postgres(db)=>sql::query_as(concat!("SELECT ",agent_join!(
                "a.id,a.name,a.archived,r.payload::jsonb->>'runtime' AS runtime,r.payload::jsonb->>'backend_id' AS backend,r.payload::jsonb->>'account_id' AS account,r.payload::jsonb->'override_policy'->>'preset' AS preset,r.payload::jsonb->>'model' AS model,r.payload::jsonb->>'effort' AS effort,r.payload::jsonb->>'tools' AS tools,r.payload::jsonb->>'skills' AS skills",
                "SELECT jsonb_array_elements_text($2::jsonb)"))).bind(owner).bind(&keys).fetch_all(&db.pool).await?,
            StorageBackend::Sqlite(db)=>sql::query_as(concat!("SELECT ",agent_join!(
                "a.id,a.name,a.archived,r.payload->>'runtime' AS runtime,r.payload->>'backend_id' AS backend,r.payload->>'account_id' AS account,r.payload->'override_policy'->>'preset' AS preset,r.payload->>'model' AS model,r.payload->>'effort' AS effort,r.payload->>'tools' AS tools,r.payload->>'skills' AS skills",
                "SELECT value FROM json_each($2)"))).bind(owner).bind(&keys).fetch_all(&db.pool).await?,
        };
        anyhow::ensure!(rows.len() == ids.len(), "Agent index changed");
        Ok(rows)
    }
    pub async fn card_call_index(&self, parent: &str) -> Result<Vec<(String, String)>> {
        Ok(match &self.backend {
            StorageBackend::Postgres(db)=>sql::query_as("SELECT call_id,document::jsonb->>'provider' FROM managed_agent_calls WHERE parent_session_id=$1 AND dismissed=FALSE ORDER BY admission_order LIMIT 4097")
                .bind(parent).fetch_all(&db.pool).await?,
            StorageBackend::Sqlite(db)=>sql::query_as("SELECT call_id,json_extract(document,'$.provider') FROM managed_agent_calls WHERE parent_session_id=$1 AND dismissed=FALSE ORDER BY admission_order LIMIT 4097")
                .bind(parent).fetch_all(&db.pool).await?,
        })
    }
    pub async fn card_history_len(&self, owner: &str) -> Result<i64> {
        Ok(both!(self, db, {
            sql::query_scalar("SELECT COUNT(*) FROM (SELECT revision FROM portolan_audit WHERE owner_id=$1 LIMIT 301) AS visible")
                .bind(owner).fetch_one(&db.pool).await?
        }))
    }
    pub async fn card_route_index(&self, owner: &str) -> Result<Vec<(String, String)>> {
        Ok(both!(self, db, {
            sql::query_as("SELECT id,agent_ids FROM routes WHERE owner_user_id=$1 AND schema_version=1 ORDER BY id LIMIT 4097")
                .bind(owner)
                .fetch_all(&db.pool)
                .await?
        }))
    }
    /// Bounded counts for P10-C Card facet admission pinning.
    pub async fn card_p10_facet_counts(&self, owner: &str) -> Result<(i64, i64)> {
        Ok(both!(self, db, {
            sql::query_as(
                "SELECT (SELECT COUNT(*) FROM (SELECT slug FROM p10_management_profiles WHERE owner_user_id=$1 LIMIT 301) AS p), \
                        (SELECT COUNT(*) FROM (SELECT pool FROM p10_reservation_ledger WHERE owner_user_id=$1 LIMIT 301) AS r)",
            )
            .bind(owner)
            .fetch_one(&db.pool)
            .await?
        }))
    }
}

impl Store {
    /// Caller history and push receipts are read in one database snapshot.
    /// The caller cannot infer other owners' edit counts from a global tip.
    pub async fn card_history(
        &self,
        owner: &str,
        expected: i64,
    ) -> Result<Vec<(i64, String, Option<String>, bool)>> {
        anyhow::ensure!((0..=300).contains(&expected));
        Ok(both!(self, db, {
            sql::query_as("SELECT a.revision,a.projection,o.commit_oid,o.pushed FROM portolan_audit a JOIN portolan_outbox o ON a.revision=o.revision WHERE a.owner_id=$1 AND (SELECT COUNT(*) FROM portolan_audit WHERE owner_id=$1)=$2 ORDER BY a.revision LIMIT 300")
                .bind(owner).bind(expected).fetch_all(&db.pool).await?
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    async fn contract(url: Option<String>) {
        let dir = tempfile::tempdir().unwrap();
        let url = url.unwrap_or_else(|| {
            format!("sqlite://{}?mode=rwc", dir.path().join("card.db").display())
        });
        let db = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        db.migrate().await.unwrap();
        for kind in ["skill", "mcp_server", "policy_profile", "automation"] {
            assert!(
                db.card_resource_keys("absent", kind)
                    .await
                    .unwrap()
                    .is_empty()
            );
        }
        let scope = "service/owner/one";
        let claim = serde_json::json!({"pending":true,"session_id":"single","owner":"owner"});
        assert!(db.claim_creation("interrupted", &claim).await.unwrap());
        db.recover_creations().await.unwrap();
        assert_eq!(
            db.creation_receipt("interrupted").await.unwrap().unwrap()["status"],
            409
        );
        assert!(db.claim_creation(scope, &claim).await.unwrap());
        assert!(!db.claim_creation(scope, &claim).await.unwrap());
        assert!(
            db.creation_receipt("service/other/one")
                .await
                .unwrap()
                .is_none()
        );
        let receipt = serde_json::json!({"session_id":"single"});
        db.finish_creation(scope, &claim, &receipt).await.unwrap();
        assert!(db.finish_creation(scope, &claim, &receipt).await.is_err());
        let reopened = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        assert_eq!(
            reopened.creation_receipt(scope).await.unwrap(),
            Some(receipt)
        );
        assert!(!reopened.claim_creation(scope, &claim).await.unwrap());
        assert_eq!(db.card_event_bounds("absent").await.unwrap(), (None, None));
        assert!(
            db.card_positions("absent", 0, 10, 8)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(db.card_positions("absent", 0, 10, 33).await.is_err());
        assert_eq!(db.card_account_count("absent").await.unwrap(), 0);
        assert!(db.card_machine_keys(true).await.unwrap().len() <= 301);
        assert_eq!(db.card_history_len("absent").await.unwrap(), 0);
        assert!(db.card_call_index("absent").await.unwrap().is_empty());
        assert!(db.card_agent_index("absent").await.unwrap().is_empty());
        assert!(db.card_route_index("absent").await.unwrap().is_empty());
        assert!(db.card_history("absent", 0).await.unwrap().is_empty());
    }
    #[tokio::test]
    async fn sqlite_card_readers() {
        contract(None).await;
    }
    #[tokio::test]
    #[ignore = "requires the isolated PostgreSQL fixture"]
    async fn postgres_card_readers() {
        contract(Some(std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap())).await;
    }
}
