//! Where agents, their revisions, resources and routes are read outside a
//! change: the tables of the main Store, or the ledger once it has them. A
//! change reads what it decides on inside its own transaction. The few reads
//! that join other tables use the copy there; `sequence.rs` names their files.
use crate::store::{
    StorageBackend, Store, ledger_place::Stay, observed_sql as sql, policy_profiles::pins,
    reader_floor::AgentDecision,
};
use anyhow::Result;

mod ledger;

/// The catalog, wherever it is. It does not move while this value lives.
pub(in crate::store) struct Source<'a> {
    main: &'a StorageBackend,
    place: Stay<'a>,
}

impl Store {
    /// # Errors
    /// When the catalog is lost, or its ledger cannot be read. Nobody falls
    /// back to the copy in the main Store.
    pub(in crate::store) async fn catalog(&self) -> Result<Source<'_>> {
        Ok(Source {
            main: &self.backend,
            place: self.catalog_place().await?,
        })
    }
}

#[derive(sqlx::FromRow)]
pub(in crate::store) struct Head {
    pub name: String,
    pub archived: bool,
    pub current_revision: i64,
    pub slug: Option<String>,
    pub alias_of: Option<String>,
}

#[derive(sqlx::FromRow)]
pub(in crate::store) struct RouteRow {
    pub role: String,
    pub class: String,
    pub schema_version: i64,
    pub agent_ids: String,
    pub pinned_revisions: Option<String>,
    pub revision: i64,
    pub overlay: Option<String>,
}

/// A profile that the head of an agent is bound to.
#[derive(sqlx::FromRow)]
pub(in crate::store) struct ProfileRow {
    pub id: String,
    pub revision: i64,
    pub payload: String,
    pub digest: String,
    pub agent_id: String,
    pub shared: bool,
}

/// The newest revision of a profile.
#[derive(sqlx::FromRow)]
pub(in crate::store) struct ProfileHead {
    pub revision: i64,
    pub payload: String,
    pub digest: String,
    pub archived: bool,
}

/// Run one query where the catalog is. The ledger answers the text for SQLite.
macro_rules! fetch {
    ($source:expr, $how:ident, $as:ident($query:expr) $(, $value:expr)*) => {
        fetch!($source, $how, $as($query, $query) $(, $value)*)
    };
    ($source:expr, $how:ident, $as:ident($postgres:expr, $sqlite:expr) $(, $value:expr)*) => {
        match ($source.place.home(), $source.main) {
            (Some(home), _) => {
                ledger::$how(home, $sqlite, vec![$(ledger::Value::from($value.to_owned())),*])
                    .await?
            }
            (None, StorageBackend::Postgres(db)) => {
                sql::$as($postgres)$(.bind($value))*.$how(&db.pool).await?
            }
            (None, StorageBackend::Sqlite(db)) => {
                sql::$as($sqlite)$(.bind($value))*.$how(&db.pool).await?
            }
        }
    };
}

macro_rules! agent_join {
    ($columns:literal, $ids:literal) => {
        concat!(
            $columns,
            " FROM agents a JOIN agent_revisions r ON r.owner_user_id=a.owner_user_id AND r.agent_id=a.id AND r.revision=a.current_revision AND r.schema_version=1 WHERE a.owner_user_id=$1 AND a.id IN (",
            $ids,
            ")"
        )
    };
}

/// Agents.
impl Source<'_> {
    pub async fn head(&self, owner: &str, id: &str) -> Result<Option<Head>> {
        Ok(fetch!(
            self,
            fetch_optional,
            query_as(
                "SELECT name,archived,current_revision,slug,alias_of FROM agents WHERE owner_user_id=$1 AND id=$2"
            ),
            owner,
            id
        ))
    }

    /// Schema and text of one revision.
    pub async fn revision(
        &self,
        owner: &str,
        id: &str,
        revision: i64,
    ) -> Result<Option<(i64, String)>> {
        Ok(fetch!(
            self,
            fetch_optional,
            query_as(
                "SELECT schema_version,payload FROM agent_revisions WHERE owner_user_id=$1 AND agent_id=$2 AND revision=$3"
            ),
            owner,
            id,
            revision
        ))
    }

    pub async fn ids(&self, owner: &str) -> Result<Vec<String>> {
        Ok(fetch!(
            self,
            fetch_all,
            query_scalar("SELECT id FROM agents WHERE owner_user_id=$1 ORDER BY name,id"),
            owner
        ))
    }

    pub async fn generated(&self, owner: &str) -> Result<Vec<String>> {
        Ok(fetch!(
            self,
            fetch_all,
            query_scalar(
                "SELECT id FROM agents WHERE owner_user_id=$1 AND generation_key IS NOT NULL AND alias_of IS NULL"
            ),
            owner
        ))
    }

    pub async fn generated_by(&self, owner: &str, key: &str) -> Result<Option<String>> {
        Ok(fetch!(
            self,
            fetch_optional,
            query_scalar("SELECT id FROM agents WHERE owner_user_id=$1 AND generation_key=$2"),
            owner,
            key
        ))
    }

    /// The lowest revision from `from` on.
    pub async fn lowest(&self, owner: &str, id: &str, from: i64) -> Result<Option<i64>> {
        Ok(fetch!(
            self,
            fetch_one,
            query_scalar(
                "SELECT MIN(revision) FROM agent_revisions WHERE owner_user_id=$1 AND agent_id=$2 AND revision>=$3"
            ),
            owner,
            id,
            from
        ))
    }

    /// Digest and receipt of a replacement.
    pub async fn replacement(
        &self,
        owner: &str,
        operation: &str,
    ) -> Result<Option<(String, String)>> {
        Ok(fetch!(
            self,
            fetch_optional,
            query_as(
                "SELECT digest,receipt FROM agent_replacements WHERE owner_user_id=$1 AND operation_id=$2"
            ),
            owner,
            operation
        ))
    }

    /// Only index columns cross the Store boundary. One extra row signals an
    /// incomplete index and prevents partial counts.
    pub async fn index(&self, owner: &str) -> Result<Vec<(String, String, bool)>> {
        Ok(fetch!(
            self,
            fetch_all,
            query_as(
                "SELECT id,name,archived FROM agents WHERE owner_user_id=$1 ORDER BY id LIMIT 4097"
            ),
            owner
        ))
    }

    /// Both engines support the JSON text extraction operator. Restrict the
    /// join to already authorized keys, including for policy counting.
    pub async fn policy_count(&self, owner: &str, keys: &str) -> Result<i64> {
        Ok(fetch!(
            self,
            fetch_one,
            query_scalar(
                concat!(
                    "SELECT COUNT(*) FROM (SELECT DISTINCT ",
                    agent_join!(
                        "r.payload::jsonb->>'backend_id',r.payload::jsonb->>'account_id'",
                        "SELECT jsonb_array_elements_text($2::jsonb)"
                    ),
                    ") AS pairs"
                ),
                concat!(
                    "SELECT COUNT(*) FROM (SELECT DISTINCT ",
                    agent_join!(
                        "r.payload->>'backend_id',r.payload->>'account_id'",
                        "SELECT value FROM json_each($2)"
                    ),
                    ") AS pairs"
                )
            ),
            owner,
            keys
        ))
    }

    pub async fn decisions(&self, owner: &str, keys: &str) -> Result<Vec<AgentDecision>> {
        Ok(fetch!(
            self,
            fetch_all,
            query_as(
                concat!(
                    "SELECT ",
                    agent_join!(
                        "a.id,a.name,a.archived,r.payload::jsonb->>'runtime' AS runtime,r.payload::jsonb->>'backend_id' AS backend,r.payload::jsonb->>'account_id' AS account,r.payload::jsonb->'override_policy'->>'preset' AS preset,r.payload::jsonb->>'model' AS model,r.payload::jsonb->>'effort' AS effort,r.payload::jsonb->>'tools' AS tools,r.payload::jsonb->>'skills' AS skills",
                        "SELECT jsonb_array_elements_text($2::jsonb)"
                    )
                ),
                concat!(
                    "SELECT ",
                    agent_join!(
                        "a.id,a.name,a.archived,r.payload->>'runtime' AS runtime,r.payload->>'backend_id' AS backend,r.payload->>'account_id' AS account,r.payload->'override_policy'->>'preset' AS preset,r.payload->>'model' AS model,r.payload->>'effort' AS effort,r.payload->>'tools' AS tools,r.payload->>'skills' AS skills",
                        "SELECT value FROM json_each($2)"
                    )
                )
            ),
            owner,
            keys
        ))
    }
}

/// Routes.
impl Source<'_> {
    pub async fn route(&self, owner: &str, id: &str) -> Result<Option<RouteRow>> {
        Ok(fetch!(
            self,
            fetch_optional,
            query_as(
                "SELECT role,class,schema_version,agent_ids,pinned_revisions,revision,overlay FROM routes WHERE owner_user_id=$1 AND id=$2"
            ),
            owner,
            id
        ))
    }

    pub async fn route_revision(&self, owner: &str, id: &str) -> Result<i64> {
        Ok(fetch!(
            self,
            fetch_one,
            query_scalar("SELECT revision FROM routes WHERE owner_user_id=$1 AND id=$2"),
            owner,
            id
        ))
    }

    pub async fn route_members(
        &self,
        owner: &str,
        id: &str,
    ) -> Result<Option<(String, Option<String>)>> {
        Ok(fetch!(
            self,
            fetch_optional,
            query_as(
                "SELECT agent_ids,pinned_revisions FROM routes WHERE owner_user_id=$1 AND id=$2 AND schema_version=1"
            ),
            owner,
            id
        ))
    }

    pub async fn route_index(&self, owner: &str) -> Result<Vec<(String, String)>> {
        Ok(fetch!(
            self,
            fetch_all,
            query_as(
                "SELECT id,agent_ids FROM routes WHERE owner_user_id=$1 AND schema_version=1 ORDER BY id LIMIT 4097"
            ),
            owner
        ))
    }
}

/// Resources. `table` is one of the three registries.
impl Source<'_> {
    pub async fn cards(&self, owner: &str) -> Result<Vec<ProfileRow>> {
        Ok(fetch!(
            self,
            fetch_all,
            query_as(
                "SELECT p.id,p.revision,p.payload,p.digest,b.agent_id,EXISTS(SELECT 1 FROM agent_policy_profiles x WHERE x.owner_user_id=b.owner_user_id AND x.resource_id=b.resource_id AND x.agent_id<>b.agent_id) AS shared FROM policy_profiles p JOIN agent_policy_profiles b ON b.owner_user_id=p.owner_user_id AND b.resource_id=p.id AND b.resource_revision=p.revision JOIN agents a ON a.owner_user_id=b.owner_user_id AND a.id=b.agent_id AND a.current_revision=b.agent_revision WHERE p.owner_user_id=$1 AND a.archived=FALSE ORDER BY p.id,p.revision,b.agent_id"
            ),
            owner
        ))
    }

    /// The profiles a revision is bound to, with the limits of each.
    pub async fn profiles(
        &self,
        owner: &str,
        agent: &str,
        revision: i64,
    ) -> Result<Vec<pins::Row>> {
        Ok(fetch!(
            self,
            fetch_all,
            query_as(
                "SELECT p.id,p.revision,b.constraints,p.payload,p.digest FROM policy_profiles p JOIN agent_policy_profiles b ON b.owner_user_id=p.owner_user_id AND b.resource_id=p.id AND b.resource_revision=p.revision WHERE b.owner_user_id=$1 AND b.agent_id=$2 AND b.agent_revision=$3 ORDER BY p.id"
            ),
            owner,
            agent,
            revision
        ))
    }

    /// Every resource a revision is bound to, by registry and ID.
    pub async fn bound(&self, owner: &str, agent: &str, revision: i64) -> Result<Vec<pins::Row>> {
        let of = |(place, table): (usize, &str)| {
            format!(
                "SELECT {place} AS place,b.resource_id AS id,b.resource_revision AS revision,b.constraints AS constraints,r.payload AS payload,r.digest AS digest FROM agent_{table} b JOIN {table} r ON r.owner_user_id=b.owner_user_id AND r.id=b.resource_id AND r.revision=b.resource_revision WHERE b.owner_user_id=$1 AND b.agent_id=$2 AND b.agent_revision=$3 AND r.schema_version=1"
            )
        };
        let tables = ["policy_profiles", "skills", "mcp_servers"];
        let parts: Vec<_> = tables.into_iter().enumerate().map(of).collect();
        // One statement, so that all of them are from one commit.
        let query = format!(
            "SELECT id,revision,constraints,payload,digest FROM ({}) x ORDER BY place,id",
            parts.join(" UNION ALL ")
        );
        Ok(fetch!(
            self,
            fetch_all,
            query_as(&query),
            owner,
            agent,
            revision
        ))
    }

    pub async fn profile_head(&self, owner: &str, id: &str) -> Result<Option<ProfileHead>> {
        Ok(fetch!(
            self,
            fetch_optional,
            query_as(
                "SELECT revision,payload,digest,archived FROM policy_profiles WHERE owner_user_id=$1 AND id=$2 ORDER BY revision DESC LIMIT 1"
            ),
            owner,
            id
        ))
    }

    /// This revision, if it is the newest and not archived.
    pub async fn resource(
        &self,
        table: &str,
        owner: &str,
        id: &str,
        revision: i64,
    ) -> Result<pins::Row> {
        let query = format!(
            "SELECT id,revision,CAST(NULL AS TEXT),payload,digest FROM {table} r WHERE owner_user_id=$1 AND id=$2 AND revision=$3 AND NOT archived AND schema_version=1 AND NOT EXISTS(SELECT 1 FROM {table} h WHERE h.owner_user_id=r.owner_user_id AND h.id=r.id AND h.revision>r.revision)"
        );
        Ok(fetch!(
            self,
            fetch_one,
            query_as(&query),
            owner,
            id,
            revision
        ))
    }

    /// The newest revisions that are not archived. A limited read returns one
    /// row more than a full index may have.
    pub async fn heads(&self, table: &str, owner: &str, limited: bool) -> Result<Vec<pins::Row>> {
        let limit = if limited { "LIMIT 301" } else { "" };
        let query = format!(
            "SELECT id,revision,CAST(NULL AS TEXT),payload,digest FROM {table} r WHERE owner_user_id=$1 AND NOT archived AND schema_version=1 AND NOT EXISTS(SELECT 1 FROM {table} h WHERE h.owner_user_id=r.owner_user_id AND h.id=r.id AND h.revision>r.revision) ORDER BY id {limit}"
        );
        Ok(fetch!(self, fetch_all, query_as(&query), owner))
    }

    /// The same heads, with how many agents use each.
    pub async fn keys(&self, table: &str, owner: &str) -> Result<Vec<(String, i64, i64)>> {
        let query = format!("SELECT r.id,r.revision,COUNT(a.id)
            FROM {table} r LEFT JOIN agent_{table} b ON b.owner_user_id=r.owner_user_id AND b.resource_id=r.id
            LEFT JOIN agents a ON a.owner_user_id=b.owner_user_id AND a.id=b.agent_id AND a.current_revision=b.agent_revision AND NOT a.archived
            WHERE r.owner_user_id=$1 AND NOT r.archived AND r.schema_version=1 AND NOT EXISTS(SELECT 1 FROM {table} h WHERE h.owner_user_id=r.owner_user_id AND h.id=r.id AND h.revision>r.revision)
            GROUP BY r.id,r.revision ORDER BY r.id LIMIT 301");
        Ok(fetch!(self, fetch_all, query_as(&query), owner))
    }

    /// Give every use of a resource to `each`, from one statement snapshot.
    pub async fn uses(
        &self,
        table: &str,
        owner: &str,
        id: &str,
        mut each: impl FnMut(i64, String),
    ) -> Result<()> {
        use futures::TryStreamExt as _;
        let query = format!(
            "SELECT b.resource_revision,b.agent_id FROM agent_{table} b JOIN agents a ON a.owner_user_id=b.owner_user_id AND a.id=b.agent_id AND a.current_revision=b.agent_revision WHERE b.owner_user_id=$1 AND b.resource_id=$2 AND NOT a.archived ORDER BY b.agent_id,b.resource_revision"
        );
        macro_rules! each {
            ($db:expr) => {{
                let mut rows = sql::query_as::<_, (i64, String)>(&query)
                    .bind(owner)
                    .bind(id)
                    .fetch(&$db.pool);
                while let Some((revision, agent)) = rows.try_next().await? {
                    each(revision, agent);
                }
            }};
        }
        match (self.place.home(), self.main) {
            (Some(home), _) => {
                let bound = vec![owner.to_owned().into(), id.to_owned().into()];
                let rows: Vec<(i64, String)> = ledger::fetch_all(home, &query, bound).await?;
                for (revision, agent) in rows {
                    each(revision, agent);
                }
            }
            (None, StorageBackend::Postgres(db)) => each!(db),
            (None, StorageBackend::Sqlite(db)) => each!(db),
        }
        Ok(())
    }
}
