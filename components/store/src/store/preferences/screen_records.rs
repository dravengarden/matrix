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
    records::{Collection, Head, Relation, Row, Tables},
};
use crate::store::{Keep, ledger_place::Both};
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
pub fn adopt(db: &Connection, owner: &str, retained: &mut Option<String>) -> Result<Head> {
    binding(owner).adopt(db, retained)
}

// Both documents are already in Home. Main keeps only the generation.
// Use the same evidence and selection as whole domains, without moving
// documents, consuming an operation or releasing an unrelated owner's fence.
fn sides(
    db: &Connection,
    owner: &str,
    retained: Option<&str>,
    head: &Head,
) -> Result<Both<(String, Option<String>)>> {
    ensure!(
        head.relation == Relation::BehindOrUnknown,
        "no record generation in doubt"
    );
    Ok(Both::generations(
        binding(owner).component,
        owner,
        retained,
        &head.generation,
        crate::file_origin::recorded_restore(db)?,
    ))
}

/// The verified generation and the shared acceptance token for this exact pair.
pub fn doubt(
    db: &Connection,
    owner: &str,
    retained: Option<&str>,
) -> Result<Option<(Head, String)>> {
    let head = inspect(db, owner, retained)?;
    if head.relation != Relation::BehindOrUnknown {
        return Ok(None);
    }
    let accept = sides(db, owner, retained, &head)?.accept()?;
    Ok(Some((head, accept)))
}

/// The host holds its witness exclusively and persists it before resuming.
/// Keeping Main retains the hold until a matching ledger is supplied.
/// Keeping Home accepts only the exact generation shown at review.
pub fn settle(
    db: &Connection,
    owner: &str,
    retained: &mut Option<String>,
    keep: Keep,
    accept: &str,
) -> Result<()> {
    let head = inspect(db, owner, retained.as_deref())?;
    let both = sides(db, owner, retained.as_deref(), &head)?;
    let (chosen, _) = both.selected(keep, accept)?;
    retained.clone_from(&chosen.1);
    Ok(())
}

#[cfg(test)]
pub(crate) mod witness {
    use crate::store::Store;
    use anyhow::Result;

    // Test the host boundary with the existing Main mark storage. No live
    // writer is registered for the pilot.
    const NAME: &str = "records:screen-preferences:one";
    pub(crate) async fn save(store: &Store, generation: &str) -> Result<()> {
        store.set_mark(NAME, Some(generation)).await
    }
    pub(crate) async fn read(store: &Store) -> Result<Option<String>> {
        store.mark(NAME).await
    }
}
