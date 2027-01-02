//! The live release must be able to start on the ledger after this one ran. It
//! refuses rows in a table or column that it does not know. So whatever is new
//! here stands in `new.txt` with its way back.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

type Tables = BTreeMap<String, BTreeSet<String>>;

/// `table: column column`, in `new.txt` with ` | way back` behind it.
fn read(text: &str, explained: bool) -> Result<Tables> {
    let mut tables = Tables::new();
    for line in text
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let (names, back) = line.split_once('|').unwrap_or((line, ""));
        ensure!(
            explained != back.trim().is_empty(),
            "{line}: write the way back behind a |"
        );
        let (table, columns) = names.split_once(':').context("expected table: columns")?;
        let columns = columns.split_whitespace().map(str::to_owned);
        tables.entry(table.into()).or_default().extend(columns);
    }
    Ok(tables)
}

/// Every table that a configuration of this service installs or its sources create.
fn ours() -> Result<Tables> {
    let (_tmp, db) = reference()?;
    let mut tables: Tables = written()?
        .into_keys()
        .map(|table| (table, BTreeSet::new()))
        .collect();
    let mut all = db.prepare(
        "SELECT t.name,c.name FROM sqlite_schema t JOIN pragma_table_xinfo(t.name) c
         WHERE t.type='table' AND t.name NOT LIKE 'sqlite\\_%' ESCAPE '\\'",
    )?;
    let mut all = all.query([])?;
    while let Some(row) = all.next()? {
        tables.entry(row.get(0)?).or_default().insert(row.get(1)?);
    }
    Ok(tables)
}

/// What `tables` has and `known` lacks, as `table` or `table.column`.
fn beyond(tables: &Tables, known: &Tables) -> Vec<String> {
    let mut found = Vec::new();
    for (table, columns) in tables {
        match known.get(table) {
            None => found.push(table.clone()),
            Some(known) => {
                found.extend(columns.difference(known).map(|c| format!("{table}.{c}")));
            }
        }
    }
    found
}

#[test]
fn the_live_release_knows_every_table_or_its_way_back_is_written_down() -> Result<()> {
    let (ours, new) = (ours()?, read(include_str!("new.txt"), true)?);
    let mut known = read(include_str!("live.txt"), false)?;
    for (table, columns) in &new {
        known
            .entry(table.clone())
            .or_default()
            .extend(columns.clone());
    }
    let unknown = beyond(&ours, &known);
    ensure!(
        unknown.is_empty(),
        "The live release does not know {} and would not start on a ledger with rows in it, \
         so there would be no way back. Keep the value in memory, or write it with its way \
         back into service-core/src/join/return_check/new.txt.",
        unknown.join(", ")
    );
    let stale = beyond(&new, &ours);
    ensure!(
        stale.is_empty(),
        "new.txt names {}, which this service does not create. Remove it there.",
        stale.join(", ")
    );
    Ok(())
}

#[test]
fn a_new_table_or_column_is_named() -> Result<()> {
    let live = read("a: x y\n", false)?;
    assert!(beyond(&read("a: y\n", false)?, &live).is_empty());
    assert_eq!(beyond(&read("a: x z\nb: x\n", false)?, &live), ["a.z", "b"]);
    assert!(read("b: x\n", true).is_err(), "a way back is required");
    Ok(())
}
