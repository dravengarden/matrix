//! The catalog of all owners in the Home ledger: agents, their revisions,
//! resources, links and routes. Only an owner's actor changes them, in the
//! commit of its own turn, and only a move adds or removes them all. `payload` and `digest` are the stored texts of the
//! main Store; nothing parses and writes them again.
use crate::actor_ledger::{Connection, CoreTables, CoreTx};
use anyhow::{Result, ensure};
use rusqlite::{
    Row, ToSql, params, params_from_iter,
    types::{ToSqlOutput, ValueRef},
};
use std::collections::{BTreeMap, BTreeSet};

pub struct CatalogTables;

impl CoreTables for CatalogTables {
    const NAME: &'static str = "catalog";
    const STEPS: &'static [&'static str] = &[
        "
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
    ",
        "
        -- What a change also writes in the main Store, until it is there.
        CREATE TABLE core_catalog_owed(
            owner TEXT NOT NULL,
            write TEXT NOT NULL,
            rows TEXT NOT NULL,
            PRIMARY KEY(owner, write)
        ) STRICT;
    ",
        "
        -- The last writes of each owner, and the digest of all its rows after
        -- each. A copy that names one of them is older than this ledger.
        CREATE TABLE core_catalog_past(
            seq INTEGER PRIMARY KEY,
            owner TEXT NOT NULL,
            write TEXT NOT NULL,
            digest TEXT NOT NULL,
            UNIQUE(owner, write)
        ) STRICT;
    ",
        "ALTER TABLE core_catalog_moved ADD COLUMN generation TEXT NOT NULL DEFAULT ''",
    ];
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
    /// The columns that make the key, in the main Store.
    pub key: &'static [&'static str],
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
        key: &["owner_user_id", "id"],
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
        key: &["owner_user_id", "agent_id", "revision"],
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
        key: &["owner_user_id", "id", "revision"],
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
        key: &["owner_user_id", "agent_id", "agent_revision", "resource_id"],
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
        key: &["owner_user_id", "id"],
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
        key: &["owner_user_id", "operation_id"],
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
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Domain(Vec<StoredRow>);

/// Table of the ledger, kind and columns.
pub(in crate::store) type StoredRow = (&'static str, &'static str, Vec<Cell>);

impl Domain {
    #[must_use]
    pub(in crate::store) fn new(mut rows: Vec<StoredRow>) -> Self {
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
        let start = format!("move-{:032x}", rand::random::<u128>());
        for owner in self.owners()? {
            remember(tx, owner, &start, &self.of(owner))?;
        }
        tx.execute(
            "INSERT INTO core_catalog_moved(singleton,rows,digest,at_ms) VALUES(1,?,?,?)",
            params![self.0.len(), self.digest()?, at_ms],
        )?;
        Ok(())
    }

    /// Leave the ledger without a catalog.
    ///
    /// # Errors
    /// When the ledger cannot be written.
    pub fn clear(tx: &CoreTx<'_, CatalogTables>) -> Result<()> {
        for table in &TABLES {
            tx.execute(&format!("DELETE FROM {}", table.ledger), [])?;
        }
        tx.execute("DELETE FROM core_catalog_past", [])?;
        tx.execute("DELETE FROM core_catalog_moved", [])?;
        Ok(())
    }

    pub(in crate::store) fn rows(&self) -> &[StoredRow] {
        &self.0
    }

    pub(super) fn owners(&self) -> Result<BTreeSet<&str>> {
        self.0
            .iter()
            .map(|row| match &row.2[0] {
                Cell::Text(owner) => Ok(owner.as_str()),
                _ => anyhow::bail!("a row without an owner"),
            })
            .collect()
    }

    /// The rows of one owner.
    pub(super) fn of(&self, owner: &str) -> Self {
        let is = |row: &&StoredRow| matches!(&row.2[0], Cell::Text(of) if of == owner);
        Self(self.0.iter().filter(is).cloned().collect())
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// # Errors
    /// Never for rows that were read.
    pub fn digest(&self) -> Result<String> {
        Ok(crate::digest::hex_sha256(&serde_json::to_vec(self)?))
    }
}

/// Owner, write and what it still owes the main Store.
pub(super) fn owed(db: &Connection) -> Result<Vec<(String, String, super::Owed)>> {
    let mut query =
        db.prepare("SELECT owner,write,rows FROM core_catalog_owed ORDER BY owner,write")?;
    let rows = query.query_map([], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get::<_, String>(2)?))
    })?;
    rows.map(|row| {
        let (owner, write, rows) = row?;
        Ok((owner, write, serde_json::from_str(&rows)?))
    })
    .collect()
}

/// How many writes of one owner the ledger can recognise in an older copy.
pub const PAST: i64 = 256;

/// The rows of this owner after this write.
fn remember(
    tx: &CoreTx<'_, CatalogTables>,
    owner: &str,
    write: &str,
    after: &Domain,
) -> Result<()> {
    tx.execute(
        "INSERT INTO core_catalog_past(owner,write,digest) VALUES(?,?,?)",
        params![owner, write, after.digest()?],
    )?;
    tx.execute(
        "DELETE FROM core_catalog_past WHERE owner=?1 AND seq NOT IN (
             SELECT seq FROM core_catalog_past WHERE owner=?1 ORDER BY seq DESC LIMIT ?2)",
        params![owner, PAST],
    )?;
    Ok(())
}

/// Owner, write and digest, the oldest first.
pub(super) fn past(db: &Connection) -> Result<Vec<(String, String, String)>> {
    let mut query = db.prepare("SELECT owner,write,digest FROM core_catalog_past ORDER BY seq")?;
    let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// For each owner its last write.
pub(super) fn newest(db: &Connection) -> Result<Vec<(String, String)>> {
    let mut query = db.prepare(
        "SELECT owner,write FROM core_catalog_past
         WHERE seq IN (SELECT max(seq) FROM core_catalog_past GROUP BY owner) ORDER BY owner",
    )?;
    let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Note what a write owes the main Store.
///
/// # Errors
/// When the ledger cannot be written.
pub fn owe(
    tx: &CoreTx<'_, CatalogTables>,
    owner: &str,
    write: &super::Write,
    after: &Rows,
) -> Result<()> {
    remember(tx, owner, &write.id, &after.domain(owner))?;
    tx.execute(
        "INSERT INTO core_catalog_owed(owner,write,rows) VALUES(?,?,?)",
        params![owner, write.id, serde_json::to_string(&write.owed)?],
    )?;
    Ok(())
}

/// # Errors
/// When the ledger cannot be written.
pub fn settle(tx: &CoreTx<'_, CatalogTables>, owner: &str, write: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM core_catalog_owed WHERE owner=? AND write=?",
        params![owner, write],
    )?;
    Ok(())
}

/// A person has chosen the main Store, which lacks these changes.
pub(super) fn forget_owed(tx: &CoreTx<'_, CatalogTables>) -> Result<()> {
    tx.execute("DELETE FROM core_catalog_owed", [])?;
    Ok(())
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

fn text(value: &str) -> Cell {
    Cell::Text(value.to_owned())
}

fn maybe(value: Option<&String>) -> Cell {
    value.map_or(Cell::Null, |value| Cell::Text(value.clone()))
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

impl Rows {
    /// The same rows as cells, to compare them with those of the main Store.
    #[must_use]
    pub fn domain(&self, owner: &str) -> Domain {
        use Cell::Number;
        let bool = |value: bool| Number(i64::from(value));
        let mut rows: Vec<StoredRow> = Vec::new();
        for (id, row) in &self.agents {
            rows.push((
                "core_catalog_agents",
                "",
                vec![
                    text(owner),
                    text(id),
                    text(&row.name),
                    Number(row.current_revision),
                    bool(row.archived),
                    maybe(row.generation_key.as_ref()),
                    maybe(row.slug.as_ref()),
                    maybe(row.alias_of.as_ref()),
                    maybe(row.model_override.as_ref()),
                ],
            ));
        }
        for ((agent, revision), (schema, payload)) in &self.revisions {
            rows.push((
                "core_catalog_revisions",
                "",
                vec![
                    text(owner),
                    text(agent),
                    Number(*revision),
                    Number(*schema),
                    text(payload),
                ],
            ));
        }
        for ((kind, id, revision), row) in &self.resources {
            rows.push((
                "core_catalog_resources",
                kind,
                vec![
                    text(owner),
                    text(id),
                    Number(*revision),
                    Number(row.schema_version),
                    text(&row.payload),
                    text(&row.digest),
                    bool(row.archived),
                ],
            ));
        }
        for ((kind, agent, revision, resource), row) in &self.links {
            rows.push((
                "core_catalog_links",
                kind,
                vec![
                    text(owner),
                    text(agent),
                    Number(*revision),
                    text(resource),
                    Number(row.resource_revision),
                    maybe(row.constraints.as_ref()),
                ],
            ));
        }
        for (id, row) in &self.routes {
            rows.push((
                "core_catalog_routes",
                "",
                vec![
                    text(owner),
                    text(id),
                    text(&row.role),
                    text(&row.class),
                    Number(row.schema_version),
                    text(&row.agent_ids),
                    Number(row.revision),
                    maybe(row.pinned_revisions.as_ref()),
                    maybe(row.overlay.as_ref()),
                ],
            ));
        }
        for (operation, (digest, receipt)) in &self.replacements {
            rows.push((
                "core_catalog_replacements",
                "",
                vec![text(owner), text(operation), text(digest), text(receipt)],
            ));
        }
        Domain::new(rows)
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
