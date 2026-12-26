//! The details of a moved session in the Home ledger. No release makes these tables
//! yet: [`STEP`] joins the steps of `SessionTables` with the reader of `SESSION_STATE`,
//! because a released step can never change.

use anyhow::{Context as _, Result, ensure};
use rusqlite::params;
use serde_json::Value;

use super::{
    ACTIVE_SPEC, AGENTS, BTreeMap, COLUMNS, COMPLETIONS, COPIED, Details, FROZEN, OBSERVED, POLICY,
    Row, SEGMENTS, SETTINGS, TABLES, Table,
};
use crate::actor_ledger::{Connection, LocalCas};
use crate::session_rows::{Body, Tx};

pub const STEP: &str = "
    -- One row for each field, or for each row of a table of the main Store, as JSON.
    CREATE TABLE core_session_details(
        session_id TEXT NOT NULL,
        part TEXT NOT NULL CHECK(part IN ('frozen','column','observed','setting',
            'agent','segment','policy','active_spec')),
        key TEXT NOT NULL,
        body TEXT,
        object TEXT,
        PRIMARY KEY(session_id, part, key),
        CHECK((body IS NULL) <> (object IS NULL))
    ) STRICT;
    -- Turns that are over.
    CREATE TABLE core_session_completions(
        session_id TEXT NOT NULL,
        context_generation INTEGER NOT NULL,
        message_id TEXT NOT NULL,
        before_seq INTEGER NOT NULL,
        created_at_ms INTEGER NOT NULL,
        PRIMARY KEY(session_id, context_generation, message_id)
    ) STRICT;
";

/// The groups of single fields.
const FIELDS: [(&str, &[&str]); 4] = [
    ("frozen", FROZEN),
    ("column", COLUMNS),
    ("observed", OBSERVED),
    ("setting", SETTINGS),
];

const fn part(table: Table) -> Option<&'static str> {
    match table.name.as_bytes() {
        b"session_agents" => Some("agent"),
        b"session_agent_segments" => Some("segment"),
        b"session_policy_intents" => Some("policy"),
        b"session_active_spec" => Some("active_spec"),
        _ => None,
    }
}

/// An agent of the session, and whose conversations it has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub agent_no: i64,
    pub active: bool,
    pub provider: String,
    pub account: Option<String>,
    /// How the worker of a retired one ended.
    pub exit: Option<Value>,
}

/// Details that are ready for a commit.
pub struct Staged {
    fields: Vec<(&'static str, String, Body)>,
    completions: Vec<(i64, String, i64, i64)>,
}

impl Staged {
    /// Publish the large values. It syncs files, so it runs before the commit.
    ///
    /// # Errors
    /// When a value cannot be written, or has not the form of its table.
    pub fn new(cas: &LocalCas, details: &Details) -> Result<Self> {
        let mut fields = Vec::new();
        let mut add = |part: &'static str, key: String, value: &Value| -> Result<()> {
            fields.push((part, key, Body::stage(cas, value.to_string())?));
            Ok(())
        };
        let groups = [
            &details.frozen,
            &details.columns,
            &details.observed,
            &details.settings,
        ];
        for ((part, _), values) in FIELDS.into_iter().zip(groups) {
            for (name, value) in values {
                add(part, (*name).to_owned(), value)?;
            }
        }
        for table in TABLES {
            let Some(part) = part(*table) else { continue };
            for row in details.rows_of(*table) {
                let mut row = row.clone();
                if *table == AGENTS && is_active(&row) {
                    COPIED.iter().for_each(|name| drop(row.remove(*name)));
                }
                let key = table.key.first().map(|name| number(&row, name));
                let key = key
                    .transpose()?
                    .map_or(String::new(), |key| key.to_string());
                add(part, key, &Value::Object(row))?;
            }
        }
        let completion = |row: &Row| {
            let message = row.get("message_id").and_then(Value::as_str);
            Ok((
                number(row, "context_generation")?,
                message
                    .context("a completion without its message")?
                    .to_owned(),
                number(row, "before_seq")?,
                number(row, "created_at_ms")?,
            ))
        };
        let completions = details.rows_of(COMPLETIONS).iter().map(completion);
        let completions = completions.collect::<Result<_>>()?;
        Ok(Self {
            fields,
            completions,
        })
    }
}

fn number(row: &Row, name: &str) -> Result<i64> {
    let value = row.get(name).and_then(Value::as_i64);
    value.with_context(|| format!("{name} is not a number"))
}

fn is_active(row: &Row) -> bool {
    row.get("state").and_then(Value::as_str) == Some("active")
}

fn holder(session: &str, part: &str, key: &str) -> String {
    format!("details/{}/{session}/{part}/{key}", session.len())
}

/// Store the details of a session that has none here.
///
/// # Errors
/// When it has some already.
pub fn put(tx: &Tx<'_>, session: &str, staged: Staged) -> Result<()> {
    for (part, key, body) in staged.fields {
        let (inline, object) = match &body {
            Body::Inline(json) => (Some(json.as_str()), None),
            Body::Object(object) => (None, Some(object.digest())),
        };
        tx.prepare_cached("INSERT INTO core_session_details VALUES(?,?,?,?,?)")?
            .execute(params![session, part, key, inline, object])
            .context("the ledger has details of this session already")?;
        if let Body::Object(object) = body {
            tx.hold(&holder(session, part, &key), object)?;
        }
    }
    for (generation, message, before, at) in staged.completions {
        tx.prepare_cached("INSERT INTO core_session_completions VALUES(?,?,?,?,?)")?
            .execute(params![session, generation, message, before, at])
            .context("the ledger has details of this session already")?;
    }
    Ok(())
}

/// A new value of one of [`OBSERVED`], ready for a commit.
pub struct Observed {
    name: &'static str,
    body: Body,
}

impl Observed {
    /// Publish a large value. It syncs files, so it runs before the commit.
    ///
    /// # Errors
    /// When the value cannot be written, or `name` is not observed.
    pub fn new(cas: &LocalCas, name: &str, value: &Value) -> Result<Self> {
        let known = OBSERVED.iter().find(|known| **known == name);
        Ok(Self {
            name: known.context("not an observed field")?,
            body: Body::stage(cas, value.to_string())?,
        })
    }
}

/// Replace what the worker reported before. The same value again changes nothing. The
/// caller has checked in this commit that the ledger has the session.
///
/// # Errors
/// When the ledger has no details of the session.
pub fn observe(tx: &Tx<'_>, session: &str, observed: Observed) -> Result<()> {
    let Observed { name, body } = observed;
    let (inline, object) = match &body {
        Body::Inline(json) => (Some(json.as_str()), None),
        Body::Object(object) => (None, Some(object.digest())),
    };
    let changed = tx
        .prepare_cached(
            "UPDATE core_session_details SET body=?, object=?
             WHERE session_id=? AND part='observed' AND key=?",
        )?
        .execute(params![inline, object, session, name])?;
    ensure!(changed == 1, "the ledger has no details of this session");
    let holder = holder(session, "observed", name);
    tx.release(&holder)?;
    if let Body::Object(object) = body {
        tx.hold(&holder, object)?;
    }
    Ok(())
}

/// The end of a turn.
#[derive(Clone, Copy, Debug)]
pub struct Completion<'a> {
    pub context_generation: i64,
    pub message_id: &'a str,
    pub before_seq: i64,
    pub at_ms: i64,
}

/// Note the end of a turn, by the rule of the main Store: a second report never moves
/// the end back, and the same one again changes nothing. The caller has checked in this
/// commit that the ledger has the session.
///
/// # Errors
/// When the row cannot be written.
pub fn complete(tx: &Tx<'_>, session: &str, end: Completion<'_>) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO core_session_completions VALUES(?,?,?,?,?)
         ON CONFLICT(session_id, context_generation, message_id) DO UPDATE SET
             before_seq=max(before_seq, excluded.before_seq),
             created_at_ms=excluded.created_at_ms",
    )?
    .execute(params![
        session,
        end.context_generation,
        end.message_id,
        end.before_seq,
        end.at_ms
    ])?;
    Ok(())
}

/// Remove all of them. Repeating it changes nothing.
///
/// # Errors
/// When a row cannot be removed.
pub fn forget(tx: &Tx<'_>, session: &str) -> Result<()> {
    let objects: Vec<(String, String)> = tx
        .prepare(
            "DELETE FROM core_session_details WHERE session_id=?
             RETURNING part, key",
        )?
        .query_map([session], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (part, key) in objects {
        tx.release(&holder(session, &part, &key))?;
    }
    tx.execute(
        "DELETE FROM core_session_completions WHERE session_id=?",
        [session],
    )?;
    Ok(())
}

/// The details as they were given to [`Staged::new`], only that the active agent has
/// none of [`COPIED`]. `None` when the ledger has none.
///
/// # Errors
/// When a value is missing or cannot be read.
pub fn read(db: &Connection, cas: &LocalCas, session: &str) -> Result<Option<Details>> {
    let mut parts: BTreeMap<String, Vec<(String, Value)>> = BTreeMap::new();
    let mut query = db.prepare(
        "SELECT part, key, body, object FROM core_session_details WHERE session_id=?
         ORDER BY part, CAST(key AS INTEGER), key",
    )?;
    let mut found = query.query([session])?;
    while let Some(row) = found.next()? {
        let (inline, object): (Option<String>, Option<String>) = (row.get(2)?, row.get(3)?);
        let json = match inline {
            Some(json) => json.into_bytes(),
            None => cas.read(&object.context("a detail without a value")?)?,
        };
        let part = parts.entry(row.get(0)?).or_default();
        part.push((row.get(1)?, serde_json::from_slice(&json)?));
    }
    if parts.is_empty() {
        return Ok(None);
    }
    let mut group = |part: &str, names: &'static [&'static str], all: bool| {
        let mut values = BTreeMap::new();
        for (key, value) in parts.remove(part).unwrap_or_default() {
            let name = names.iter().find(|name| **name == key);
            values.insert(*name.context("an unknown detail")?, value);
        }
        ensure!(!all || values.len() == names.len(), "a detail is missing");
        anyhow::Ok(values)
    };
    let [frozen, columns, observed, settings] = FIELDS;
    let (frozen, columns) = (
        group(frozen.0, frozen.1, true)?,
        group(columns.0, columns.1, true)?,
    );
    let (observed, settings) = (
        group(observed.0, observed.1, true)?,
        group(settings.0, settings.1, false)?,
    );
    let mut rows = Vec::new();
    for table in TABLES {
        rows.push(match part(*table) {
            Some(part) => objects(parts.remove(part).unwrap_or_default())?,
            None => completions(db, session)?,
        });
    }
    Ok(Some(Details {
        frozen,
        columns,
        observed,
        settings,
        rows,
    }))
}

fn objects(values: Vec<(String, Value)>) -> Result<Vec<Row>> {
    let object = |(_, value)| match value {
        Value::Object(row) => Ok(row),
        _ => anyhow::bail!("a row of a detail is not an object"),
    };
    values.into_iter().map(object).collect()
}

fn completions(db: &Connection, session: &str) -> Result<Vec<Row>> {
    let mut query = db.prepare(
        "SELECT context_generation, message_id, before_seq, created_at_ms
         FROM core_session_completions WHERE session_id=?
         ORDER BY context_generation, message_id",
    )?;
    let rows = query.query_map([session], |row| {
        Ok(Row::from_iter([
            (
                "context_generation".to_owned(),
                row.get::<_, i64>(0)?.into(),
            ),
            ("message_id".to_owned(), row.get::<_, String>(1)?.into()),
            ("before_seq".to_owned(), row.get::<_, i64>(2)?.into()),
            ("created_at_ms".to_owned(), row.get::<_, i64>(3)?.into()),
        ]))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Every agent the session ever had, retired ones too, for its purge.
///
/// # Errors
/// When the ledger has no details of the session, or an agent without its Provider.
pub fn agents(db: &Connection, cas: &LocalCas, session: &str) -> Result<Vec<Agent>> {
    let details = read(db, cas, session)?.context("the ledger has no details of this session")?;
    let agent = |row: &Row| {
        let active = is_active(row);
        let of = |name: &str| {
            let value = if active {
                details.frozen.get(name)
            } else {
                row.get(name)
            };
            match value.context("an agent without its Provider or account")? {
                Value::Null => Ok(None),
                Value::String(text) => Ok(Some(text.clone())),
                _ => anyhow::bail!("{name} of an agent is not a text"),
            }
        };
        Ok(Agent {
            agent_no: number(row, "agent_no")?,
            active,
            provider: of("provider")?.context("an agent without its Provider")?,
            account: of("provider_account_id")?,
            exit: match row
                .get("exit_evidence")
                .context("an agent without its end")?
            {
                Value::Null => None,
                Value::String(json) => Some(serde_json::from_str(json)?),
                _ => anyhow::bail!("the end of an agent is not a text"),
            },
        })
    };
    details.rows_of(AGENTS).iter().map(agent).collect()
}

const _: () = assert!(
    part(AGENTS).is_some()
        && part(SEGMENTS).is_some()
        && part(POLICY).is_some()
        && part(ACTIVE_SPEC).is_some()
        && part(COMPLETIONS).is_none(),
    "each table has its place"
);
