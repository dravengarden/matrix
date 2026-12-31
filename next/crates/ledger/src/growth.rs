//! Once per UTC day on the blocked snapshot, outside the live writer.
use anyhow::Result;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path};

#[derive(Serialize, Deserialize)]
struct Sample {
    utc_day: u64,
    file_bytes: i64,
    table_bytes: BTreeMap<String, i64>,
}

pub(super) fn record(dir: &Path, snapshot: &Path, utc_day: u64) -> Result<()> {
    let path = dir.join("growth.json");
    let mut history: Vec<Sample> = if path.try_exists()? {
        serde_json::from_slice(&fs::read(&path)?)?
    } else {
        Vec::new()
    };
    if history.last().is_some_and(|old| old.utc_day >= utc_day) {
        return Ok(());
    }
    let db = Connection::open_with_flags(snapshot, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    // Charge indexes to their table. Free pages remain in the file total.
    let table_bytes = db
        .prepare(
            "SELECT coalesce(s.tbl_name,d.name), sum(d.pgsize)
         FROM dbstat d LEFT JOIN sqlite_schema s ON s.name=d.name
         WHERE d.aggregate=1 GROUP BY 1",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<BTreeMap<String, i64>>>()?;
    let sample = Sample {
        utc_day,
        file_bytes: fs::metadata(snapshot)?.len().try_into()?,
        table_bytes,
    };
    let report = history.last().map(|old| {
        let mut changes = sample.table_bytes.clone();
        for (name, bytes) in &old.table_bytes {
            *changes.entry(name.clone()).or_default() -= bytes;
        }
        changes.retain(|_, delta| *delta != 0);
        serde_json::json!({"utc_day":utc_day, "days":utc_day-old.utc_day,
            "file_delta_bytes":sample.file_bytes-old.file_bytes,"table_delta_bytes":changes})
    });
    history.push(sample);
    let file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(file.as_file(), &history[history.len().saturating_sub(35)..])?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    fs::File::open(dir)?.sync_all()?;
    if let Some(report) = report {
        eprintln!("Ledger growth {report}");
    }
    Ok(())
}
