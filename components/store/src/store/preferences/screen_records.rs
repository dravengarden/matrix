//! Dark binding only. The host supplies the authenticated owner, the command
//! and the operation ID. No route installs
//! these tables or moves a document.
use super::{
    PreferenceChange, Preferences,
    rows::{self, PreferenceTables},
    rules::{self, Authority, Decided},
};
use crate::actor_ledger::{
    Connection, CoreTx,
    records::{Collection, Head, Receipt, Row, Tables},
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
        document: "", // The original single document of screen-preferences.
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
pub fn forward(
    tx: &CoreTx<'_, Tables>,
    owner: &str,
    operation: &str,
    previous: Option<&str>,
) -> Result<String> {
    binding(owner)
        .change(tx, operation, &"forward", |write| {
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
            write.import(previous, &initial)
        })
        .map(|result| result.generation)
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
/// The receipt and row share the enclosing Core transaction. The generation
/// is a host precondition on a new write. A retry may have looked it up again.
pub fn commit(
    tx: &CoreTx<'_, Tables>,
    owner: &str,
    operation: &str,
    generation: &str,
    change: &PreferenceChange,
    authority: Authority,
    proposal: &Value,
) -> Result<Receipt> {
    binding(owner).change(
        tx,
        operation,
        &("commit", change, authority, proposal),
        |write| {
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
            write.put(
                generation,
                KEY,
                change.expected_revision,
                &serde_json::to_string(proposal)?,
            )
        },
    )
}

pub fn restore(tx: &CoreTx<'_, Tables>, owner: &str, generation: &str) -> Result<()> {
    binding(owner).restore(tx, generation)
}

/// The old copy stays fenced until export retires the head in this transaction.
pub fn back(
    tx: &CoreTx<'_, Tables>,
    owner: &str,
    operation: &str,
    generation: &str,
) -> Result<String> {
    binding(owner)
        .change(tx, operation, &"back", |write| {
            let original = rows::facts(tx, owner, KEY, None)?.document;
            let (returned, rows) = write.export(generation)?;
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
        })
        .map(|result| result.generation)
}

/// Verify the inactive generation before resuming the previous writer.
pub fn returned(db: &Connection, owner: &str, generation: &str) -> Result<()> {
    binding(owner).returned(db, generation)
}

pub fn inspect(db: &Connection, owner: &str) -> Result<Head> {
    binding(owner).inspect(db)
}

pub fn accept(tx: &CoreTx<'_, Tables>, owner: &str, shown: &Head) -> Result<()> {
    binding(owner).accept(tx, shown)
}
