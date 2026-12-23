//! The catalog of all owners in the Home ledger: agents, their revisions,
//! resources, links and routes. Only an owner's actor writes them, in the
//! commit of its own turn. `payload` and `digest` are the stored texts of the
//! main Store; nothing parses and writes them again.
use crate::actor_ledger::{Connection, CoreTables, CoreTx};
use anyhow::{Result, ensure};
use rusqlite::{
    OptionalExtension as _, Row, ToSql, params, params_from_iter,
    types::{ToSqlOutput, ValueRef},
};
use std::collections::BTreeMap;

pub struct CatalogTables;

impl CoreTables for CatalogTables {
    const NAME: &'static str = "catalog";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_catalog_agents(
            owner TEXT NOT NULL,
            id TEXT NOT NULL,
            name TEXT NOT NULL,
            current_revision INTEGER NOT NULL CHECK(current_revision>0),
            archived INTEGER NOT NULL CHECK(archived IN (0,1)),
            generation_key TEXT,
            slug TEXT,
            alias_of TEXT CHECK(alias_of IS NULL OR (archived AND alias_of<>id)),
            model_override TEXT,
            PRIMARY KEY(owner, id)
        ) STRICT;
        CREATE UNIQUE INDEX core_catalog_agent_names ON core_catalog_agents(owner, name);
        CREATE UNIQUE INDEX core_catalog_agent_keys ON core_catalog_agents(owner, generation_key);
        CREATE UNIQUE INDEX core_catalog_agent_slugs ON core_catalog_agents(owner, slug);
        CREATE TABLE core_catalog_revisions(
            owner TEXT NOT NULL,
            agent TEXT NOT NULL,
            revision INTEGER NOT NULL CHECK(revision>0),
            schema_version INTEGER NOT NULL,
            payload TEXT NOT NULL,
            PRIMARY KEY(owner, agent, revision)
        ) STRICT;
        -- `kind` is the name of the table in the main Store.
        CREATE TABLE core_catalog_resources(
            owner TEXT NOT NULL,
            kind TEXT NOT NULL CHECK(kind IN ('policy_profiles','skills','mcp_servers')),
            id TEXT NOT NULL,
            revision INTEGER NOT NULL CHECK(revision>0),
            schema_version INTEGER NOT NULL,
            payload TEXT NOT NULL,
            digest TEXT NOT NULL,
            archived INTEGER NOT NULL CHECK(archived IN (0,1)),
            PRIMARY KEY(owner, kind, id, revision)
        ) STRICT;
        CREATE TABLE core_catalog_links(
            owner TEXT NOT NULL,
            kind TEXT NOT NULL,
            agent TEXT NOT NULL,
            agent_revision INTEGER NOT NULL,
            resource TEXT NOT NULL,
            resource_revision INTEGER NOT NULL,
            constraints TEXT,
            PRIMARY KEY(owner, kind, agent, agent_revision, resource)
        ) STRICT;
        CREATE INDEX core_catalog_link_uses ON core_catalog_links(owner, kind, resource);
        CREATE TABLE core_catalog_routes(
            owner TEXT NOT NULL,
            id TEXT NOT NULL,
            role TEXT NOT NULL,
            class TEXT NOT NULL,
            schema_version INTEGER NOT NULL,
            agent_ids TEXT NOT NULL,
            revision INTEGER NOT NULL,
            pinned_revisions TEXT,
            overlay TEXT,
            PRIMARY KEY(owner, id)
        ) STRICT;
        CREATE TABLE core_catalog_replacements(
            owner TEXT NOT NULL,
            operation TEXT NOT NULL,
            digest TEXT NOT NULL,
            receipt TEXT NOT NULL,
            PRIMARY KEY(owner, operation)
        ) STRICT;
        -- Present once this ledger, and not the main Store, has the domain.
        CREATE TABLE core_catalog_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            rows INTEGER NOT NULL,
            digest TEXT NOT NULL,
            at_ms INTEGER NOT NULL
        ) STRICT;
    "];
}

/// The registries, by the name of their table in the main Store.
pub const KINDS: [&str; 3] = ["policy_profiles", "skills", "mcp_servers"];

/// One column of a stored row.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(untagged)]
pub enum Cell {
    Null,
    Number(i64),
    Text(String),
}

impl Cell {
    fn read(value: ValueRef<'_>) -> Result<Self> {
        Ok(match value {
            ValueRef::Null => Self::Null,
            ValueRef::Integer(number) => Self::Number(number),
            ValueRef::Text(text) => Self::Text(std::str::from_utf8(text)?.to_owned()),
            _ => anyhow::bail!("unexpected column type"),
        })
    }
}

impl ToSql for Cell {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        match self {
            Self::Null => Ok(ToSqlOutput::Borrowed(ValueRef::Null)),
            Self::Number(number) => Ok(ToSqlOutput::Borrowed(ValueRef::Integer(*number))),
            Self::Text(text) => text.to_sql(),
        }
    }
}

/// A table of the ledger, and the same rows in the main Store.
pub(in crate::store) struct Table {
    pub ledger: &'static str,
    /// Of the main Store. `{}` stands for the kind.
    pub main: &'static str,
    /// Columns of the ledger and of the main Store. The owner comes first.
    pub columns: &'static [(&'static str, &'static str)],
    pub kinds: bool,
}

/// In the order in which they are stored.
pub(in crate::store) const TABLES: [Table; 6] = [
    Table {
        ledger: "core_catalog_agents",
        main: "agents",
        columns: &[
            ("owner", "owner_user_id"),
            ("id", "id"),
            ("name", "name"),
            ("current_revision", "current_revision"),
            ("archived", "archived"),
            ("generation_key", "generation_key"),
            ("slug", "slug"),
            ("alias_of", "alias_of"),
            ("model_override", "model_override"),
        ],
        kinds: false,
    },
    Table {
        ledger: "core_catalog_revisions",
        main: "agent_revisions",
        columns: &[
            ("owner", "owner_user_id"),
            ("agent", "agent_id"),
            ("revision", "revision"),
            ("schema_version", "schema_version"),
            ("payload", "payload"),
        ],
        kinds: false,
    },
    Table {
        ledger: "core_catalog_resources",
        main: "{}",
        columns: &[
            ("owner", "owner_user_id"),
            ("id", "id"),
            ("revision", "revision"),
            ("schema_version", "schema_version"),
            ("payload", "payload"),
            ("digest", "digest"),
            ("archived", "archived"),
        ],
        kinds: true,
    },
    Table {
        ledger: "core_catalog_links",
        main: "agent_{}",
        columns: &[
            ("owner", "owner_user_id"),
            ("agent", "agent_id"),
            ("agent_revision", "agent_revision"),
            ("resource", "resource_id"),
            ("resource_revision", "resource_revision"),
            ("constraints", "constraints"),
        ],
        kinds: true,
    },
    Table {
        ledger: "core_catalog_routes",
        main: "routes",
        columns: &[
            ("owner", "owner_user_id"),
            ("id", "id"),
            ("role", "role"),
            ("class", "class"),
            ("schema_version", "schema_version"),
            ("agent_ids", "agent_ids"),
            ("revision", "revision"),
            ("pinned_revisions", "pinned_revisions"),
            ("overlay", "overlay"),
        ],
        kinds: false,
    },
    Table {
        ledger: "core_catalog_replacements",
        main: "agent_replacements",
        columns: &[
            ("owner", "owner_user_id"),
            ("operation", "operation_id"),
            ("digest", "digest"),
            ("receipt", "receipt"),
        ],
        kinds: false,
    },
];

impl Table {
    pub fn kinds(&self) -> &'static [&'static str] {
        if self.kinds { &KINDS } else { &[""] }
    }

    /// The tables in the main Store that hold these rows, by kind.
    pub fn main(&self, kind: &str) -> String {
        self.main.replace("{}", kind)
    }

    fn insert(&self) -> String {
        let mut names: Vec<_> = self.columns.iter().map(|(name, _)| *name).collect();
        if self.kinds {
            names.push("kind");
        }
        format!(
            "INSERT INTO {}({}) VALUES({})",
            self.ledger,
            names.join(","),
            vec!["?"; names.len()].join(",")
        )
    }
}

/// All rows of the domain. Table, kind and columns, in byte order, whatever
/// collation the main Store sorts by.
#[derive(Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Domain(Vec<(&'static str, &'static str, Vec<Cell>)>);

impl Domain {
    #[must_use]
    pub fn new(mut rows: Vec<(&'static str, &'static str, Vec<Cell>)>) -> Self {
        rows.sort();
        Self(rows)
    }

    /// # Errors
    /// When a row cannot be read.
    pub fn read(db: &Connection) -> Result<Self> {
        let mut found = Vec::new();
        for table in &TABLES {
            let names: Vec<_> = table.columns.iter().map(|(name, _)| *name).collect();
            for &kind in table.kinds() {
                let filter = if table.kinds { " WHERE kind=?" } else { "" };
                let query = format!("SELECT {} FROM {}{filter}", names.join(","), table.ledger);
                let mut query = db.prepare(&query)?;
                let bound: Vec<_> = table.kinds.then_some(kind).into_iter().collect();
                let mut rows = query.query(params_from_iter(bound))?;
                while let Some(row) = rows.next()? {
                    let cells = (0..names.len())
                        .map(|index| Cell::read(row.get_ref(index)?))
                        .collect::<Result<_>>()?;
                    found.push((table.ledger, kind, cells));
                }
            }
        }
        Ok(Self::new(found))
    }

    /// Store these rows unchanged, compare them, and take over the domain.
    ///
    /// # Errors
    /// When the ledger already has a catalog or stored something else.
    pub fn import(&self, tx: &CoreTx<'_, CatalogTables>, at_ms: i64) -> Result<()> {
        ensure!(
            Self::read(tx)? == Self::default() && !moved(tx)?,
            "the ledger already has a catalog"
        );
        for table in &TABLES {
            let mut insert = tx.prepare(&table.insert())?;
            for (_, kind, cells) in self.0.iter().filter(|row| row.0 == table.ledger) {
                let kind = table.kinds.then(|| Cell::Text((*kind).into()));
                insert.execute(params_from_iter(cells.iter().chain(kind.as_ref())))?;
            }
        }
        ensure!(Self::read(tx)? == *self, "the imported catalog differs");
        tx.execute(
            "INSERT INTO core_catalog_moved VALUES(1,?,?,?)",
            params![self.0.len(), self.digest()?, at_ms],
        )?;
        Ok(())
    }

    /// # Errors
    /// Never for rows that were read.
    pub fn digest(&self) -> Result<String> {
        Ok(crate::digest::hex_sha256(&serde_json::to_vec(self)?))
    }
}

/// # Errors
/// When the ledger cannot be read.
pub(super) fn moved(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_catalog_moved)",
        [],
        |row| row.get(0),
    )?)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Head {
    pub name: String,
    pub current_revision: i64,
    pub archived: bool,
    pub generation_key: Option<String>,
    pub slug: Option<String>,
    pub alias_of: Option<String>,
    pub model_override: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub schema_version: i64,
    pub payload: String,
    pub digest: String,
    pub archived: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Link {
    pub resource_revision: i64,
    pub constraints: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RouteRow {
    pub role: String,
    pub class: String,
    pub schema_version: i64,
    pub agent_ids: String,
    pub revision: i64,
    pub pinned_revisions: Option<String>,
    pub overlay: Option<String>,
}

/// The committed rows of one owner, and the changes a turn makes to them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rows {
    pub(super) agents: BTreeMap<String, Head>,
    /// By agent and number: schema and text.
    pub(super) revisions: BTreeMap<(String, i64), (i64, String)>,
    /// By kind, ID and revision.
    pub(super) resources: BTreeMap<(&'static str, String, i64), Entry>,
    /// By kind, agent, its revision and the resource.
    pub(super) links: BTreeMap<(&'static str, String, i64, String), Link>,
    pub(super) routes: BTreeMap<String, RouteRow>,
    /// By operation: digest and receipt.
    pub(super) replacements: BTreeMap<String, (String, String)>,
}

fn kind(name: &str) -> rusqlite::Result<&'static str> {
    KINDS
        .into_iter()
        .find(|kind| *kind == name)
        .ok_or(rusqlite::Error::InvalidQuery)
}

fn collect<K: Ord, V>(
    db: &Connection,
    query: &str,
    owner: &str,
    read: impl Fn(&Row<'_>) -> rusqlite::Result<(K, V)>,
) -> Result<BTreeMap<K, V>> {
    let mut query = db.prepare_cached(query)?;
    let rows = query.query_map([owner], read)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

impl Rows {
    /// The rows of `owner`.
    ///
    /// # Errors
    /// When the ledger cannot be read, or does not have the catalog.
    pub fn read(db: &Connection, owner: &str) -> Result<Self> {
        ensure!(moved(db)?, "the catalog is not in this ledger");
        Ok(Self {
            agents: collect(
                db,
                "SELECT id,name,current_revision,archived,generation_key,slug,alias_of,model_override FROM core_catalog_agents WHERE owner=?",
                owner,
                |row| {
                    let head = Head {
                        name: row.get(1)?,
                        current_revision: row.get(2)?,
                        archived: row.get(3)?,
                        generation_key: row.get(4)?,
                        slug: row.get(5)?,
                        alias_of: row.get(6)?,
                        model_override: row.get(7)?,
                    };
                    Ok((row.get(0)?, head))
                },
            )?,
            revisions: collect(
                db,
                "SELECT agent,revision,schema_version,payload FROM core_catalog_revisions WHERE owner=?",
                owner,
                |row| Ok(((row.get(0)?, row.get(1)?), (row.get(2)?, row.get(3)?))),
            )?,
            resources: collect(
                db,
                "SELECT kind,id,revision,schema_version,payload,digest,archived FROM core_catalog_resources WHERE owner=?",
                owner,
                |row| {
                    let entry = Entry {
                        schema_version: row.get(3)?,
                        payload: row.get(4)?,
                        digest: row.get(5)?,
                        archived: row.get(6)?,
                    };
                    let name: String = row.get(0)?;
                    Ok(((kind(&name)?, row.get(1)?, row.get(2)?), entry))
                },
            )?,
            links: collect(
                db,
                "SELECT kind,agent,agent_revision,resource,resource_revision,constraints FROM core_catalog_links WHERE owner=?",
                owner,
                |row| {
                    let link = Link {
                        resource_revision: row.get(4)?,
                        constraints: row.get(5)?,
                    };
                    let name: String = row.get(0)?;
                    Ok(((kind(&name)?, row.get(1)?, row.get(2)?, row.get(3)?), link))
                },
            )?,
            routes: collect(
                db,
                "SELECT id,role,class,schema_version,agent_ids,revision,pinned_revisions,overlay FROM core_catalog_routes WHERE owner=?",
                owner,
                |row| {
                    let route = RouteRow {
                        role: row.get(1)?,
                        class: row.get(2)?,
                        schema_version: row.get(3)?,
                        agent_ids: row.get(4)?,
                        revision: row.get(5)?,
                        pinned_revisions: row.get(6)?,
                        overlay: row.get(7)?,
                    };
                    Ok((row.get(0)?, route))
                },
            )?,
            replacements: collect(
                db,
                "SELECT operation,digest,receipt FROM core_catalog_replacements WHERE owner=?",
                owner,
                |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))),
            )?,
        })
    }

    /// Store what differs from `before`. Only agents and routes change; any
    /// other row is new or the turn fails. Nothing is ever removed.
    ///
    /// # Errors
    /// When a row cannot be written.
    pub fn store(&self, before: &Self, tx: &CoreTx<'_, CatalogTables>, owner: &str) -> Result<()> {
        for (id, row) in changed(&before.agents, &self.agents) {
            tx.execute(
                "INSERT INTO core_catalog_agents(owner,id,name,current_revision,archived,generation_key,slug,alias_of,model_override) VALUES(?,?,?,?,?,?,?,?,?)
                 ON CONFLICT(owner,id) DO UPDATE SET name=excluded.name,current_revision=excluded.current_revision,archived=excluded.archived,slug=excluded.slug,alias_of=excluded.alias_of,model_override=excluded.model_override",
                params![owner, id, row.name, row.current_revision, row.archived, row.generation_key, row.slug, row.alias_of, row.model_override],
            )?;
        }
        for ((agent, revision), (schema, payload)) in changed(&before.revisions, &self.revisions) {
            tx.execute(
                "INSERT INTO core_catalog_revisions(owner,agent,revision,schema_version,payload) VALUES(?,?,?,?,?)",
                params![owner, agent, revision, schema, payload],
            )?;
        }
        for ((kind, id, revision), row) in changed(&before.resources, &self.resources) {
            tx.execute(
                "INSERT INTO core_catalog_resources(owner,kind,id,revision,schema_version,payload,digest,archived) VALUES(?,?,?,?,?,?,?,?)",
                params![owner, kind, id, revision, row.schema_version, row.payload, row.digest, row.archived],
            )?;
        }
        for ((kind, agent, number, resource), row) in changed(&before.links, &self.links) {
            tx.execute(
                "INSERT INTO core_catalog_links(owner,kind,agent,agent_revision,resource,resource_revision,constraints) VALUES(?,?,?,?,?,?,?)",
                params![owner, kind, agent, number, resource, row.resource_revision, row.constraints],
            )?;
        }
        for (id, row) in changed(&before.routes, &self.routes) {
            tx.execute(
                "INSERT INTO core_catalog_routes(owner,id,role,class,schema_version,agent_ids,revision,pinned_revisions,overlay) VALUES(?,?,?,?,?,?,?,?,?)
                 ON CONFLICT(owner,id) DO UPDATE SET role=excluded.role,class=excluded.class,schema_version=excluded.schema_version,agent_ids=excluded.agent_ids,revision=excluded.revision,pinned_revisions=excluded.pinned_revisions,overlay=excluded.overlay",
                params![owner, id, row.role, row.class, row.schema_version, row.agent_ids, row.revision, row.pinned_revisions, row.overlay],
            )?;
        }
        for (operation, (digest, receipt)) in changed(&before.replacements, &self.replacements) {
            tx.execute(
                "INSERT INTO core_catalog_replacements(owner,operation,digest,receipt) VALUES(?,?,?,?)",
                params![owner, operation, digest, receipt],
            )?;
        }
        Ok(())
    }
}

fn changed<'a, K: Ord, V: PartialEq>(
    before: &'a BTreeMap<K, V>,
    after: &'a BTreeMap<K, V>,
) -> impl Iterator<Item = (&'a K, &'a V)> {
    after
        .iter()
        .filter(|(key, value)| before.get(key) != Some(value))
}

/// Whether the ledger under `home` has the catalog. Creates nothing.
pub(super) fn ledger_has_it(home: &std::path::Path) -> Result<bool> {
    use rusqlite::OpenFlags;
    let path = home.join("home.sqlite3");
    if !path.try_exists()? {
        return Ok(false);
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(std::time::Duration::from_secs(5))?;
    let installed = db
        .query_row(
            "SELECT 1 FROM sqlite_schema WHERE type='table' AND name='core_catalog_moved'",
            [],
            |_| Ok(()),
        )
        .optional()?;
    Ok(installed.is_some() && moved(&db)?)
}
