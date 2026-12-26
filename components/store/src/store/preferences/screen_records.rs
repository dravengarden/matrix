//! Dark binding only. The host supplies the authenticated owner, the command
//! and the generation retained outside a restorable ledger. No route installs
//! these tables or moves a document.
use super::{
    PreferenceChange, Preferences,
    rows::{self, PreferenceTables},
    rules::{self, Authority, Decided},
};
use crate::actor_ledger::{
    Connection, CoreTx,
    records::{Choice, Collection, Head, Row, Tables},
};
use anyhow::{Result, ensure};
use serde_json::Value;

const SHAPE: &str = "1e89bd1856cfb640e45f823d90146227162d6a50da80be4b55416632de824a7b";
const KEY: &str = "about";

fn validate(shape: &str, revision: i64, body: &Value) -> Result<()> {
    ensure!(
        shape == SHAPE && body.as_object().is_some_and(|fields| fields.len() == 3),
        "unknown screen document"
    );
    let document: Preferences = serde_json::from_value(body.clone())?;
    ensure!(
        document.scope == KEY
            && document.revision == revision
            && super::valid(&PreferenceChange {
                scope: document.scope,
                expected_revision: revision,
                changes: document.values
            }),
        "invalid screen document"
    );
    Ok(())
}

fn binding(owner: &str) -> Collection<'_> {
    Collection {
        component: "screen-preferences",
        owner,
        shape: SHAPE,
        validate,
    }
}

// Only the Home preferences document can be the source. Fence both sides
// of a rename, including a change to a different owner or scope.
fn fence(tx: &CoreTx<'_, PreferenceTables>) -> Result<()> {
    for (name, event, reference) in [
        ("insert", "INSERT", "NEW"),
        ("delete", "DELETE", "OLD"),
        ("before", "UPDATE", "OLD"),
        ("after", "UPDATE", "NEW"),
    ] {
        tx.execute_batch(&format!(
            "CREATE TRIGGER IF NOT EXISTS core_preferences_screen_{name}
            BEFORE {event} ON core_preferences_documents
            WHEN {reference}.scope='about' AND EXISTS(
              SELECT 1 FROM core_records_heads WHERE component='screen-preferences'
              AND owner={reference}.owner AND active=1)
            BEGIN SELECT RAISE(ABORT,'screen records own this document'); END;"
        ))?;
    }
    Ok(())
}

/// Explicit migration after preferences import. The first move alone takes None.
pub fn forward(tx: &CoreTx<'_, Tables>, owner: &str, previous: Option<&str>) -> Result<String> {
    let document = rows::facts(tx, owner, KEY, None)?.document;
    let mut initial = Vec::new();
    if let Some(body) = document {
        let revision = serde_json::from_str::<Preferences>(&body)?.revision;
        initial.push(Row {
            key: KEY.into(),
            revision,
            shape: SHAPE.into(),
            body,
        });
    }
    fence(&tx.of())?;
    binding(owner).import(tx, previous, &initial)
}

fn document(mut rows: Vec<Row>) -> Result<Option<String>> {
    ensure!(
        rows.len() <= 1 && rows.first().is_none_or(|r| r.key == KEY),
        "unexpected screen rows"
    );
    Ok(rows.pop().map(|r| r.body))
}

/// The snapshot for the Pack. Only an explicitly empty collection returns None.
pub fn read(db: &Connection, owner: &str, generation: &str) -> Result<Option<String>> {
    document(binding(owner).read(db, generation)?)
}

/// Only a proposal for the exact authorized patch may replace this record.
/// The surrounding operation remains responsible for receipts and audit.
pub fn commit(
    tx: &CoreTx<'_, Tables>,
    owner: &str,
    generation: &str,
    change: &PreferenceChange,
    authority: Authority,
    proposal: &Value,
) -> Result<String> {
    ensure!(
        change.scope == KEY && change.expected_revision < (1_i64 << 53) - 1,
        "not a screen change"
    );
    let current = read(tx, owner, generation)?;
    let Decided::Store {
        next,
        privileged: false,
    } = rules::decide(current.as_deref(), change, authority)?
    else {
        anyhow::bail!("screen change refused");
    };
    ensure!(
        *proposal == serde_json::to_value(next)?,
        "proposal does not match command"
    );
    binding(owner).put(
        tx,
        generation,
        KEY,
        change.expected_revision,
        &serde_json::to_string(proposal)?,
    )
}

pub fn restore(tx: &CoreTx<'_, Tables>, owner: &str, generation: &str) -> Result<()> {
    binding(owner).restore(tx, generation)
}

/// The old copy stays fenced until export retires the head in this transaction.
pub fn back(tx: &CoreTx<'_, Tables>, owner: &str, generation: &str) -> Result<String> {
    let original = rows::facts(tx, owner, KEY, None)?.document;
    let (returned, rows) = binding(owner).export(tx, generation)?;
    let latest = document(rows)?;
    if let Some(body) = &latest {
        rows::store_document(&tx.of(), owner, KEY, body)?;
    } else {
        ensure!(original.is_none(), "unexpected source document");
    }
    ensure!(
        rows::facts(tx, owner, KEY, None)?.document == latest,
        "screen return mismatch"
    );
    Ok(returned)
}

/// Verify the inactive generation before resuming the previous writer.
pub fn returned(db: &Connection, owner: &str, generation: &str) -> Result<()> {
    binding(owner).returned(db, generation)
}

/// Compare the retained witness with the verified ledger head, without writes.
pub fn inspect(db: &Connection, owner: &str, retained: Option<&str>) -> Result<Head> {
    binding(owner).inspect(db, retained)
}

/// Update only the host's witness. The Pack cannot choose a generation.
pub fn adopt(
    db: &Connection,
    owner: &str,
    retained: &mut Option<String>,
    choice: Choice<'_>,
) -> Result<Head> {
    binding(owner).adopt(db, retained, choice)
}
