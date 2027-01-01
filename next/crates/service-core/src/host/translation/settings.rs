//! The person's own switch for translation, with the receipts of its changes.
use super::{Settings, digest};
use crate::preferences::*;
use anyhow::{Result, ensure};
use axum::http::StatusCode as Code;
use rusqlite::{OptionalExtension, Transaction};

pub(crate) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS reader_settings(
      owner TEXT PRIMARY KEY,revision INTEGER NOT NULL,prefs BLOB NOT NULL) STRICT;
      CREATE TABLE IF NOT EXISTS reader_receipts(
      owner TEXT NOT NULL,operation TEXT NOT NULL,digest TEXT NOT NULL,PRIMARY KEY(owner,operation)) STRICT;
      CREATE TABLE IF NOT EXISTS reader_dataset(id TEXT PRIMARY KEY) STRICT;
      INSERT INTO reader_dataset SELECT lower(hex(randomblob(16))) WHERE NOT EXISTS(SELECT 1 FROM reader_dataset);",
    )?;
    tx.execute_batch(super::erase::TABLE)?;
    Ok(())
}

/// The tables, then each index in a write of its own, so that other work gets the
/// ledger between. A ledger that has them already does nothing here.
pub(super) fn prepare(db: &ledger::Journal) -> Result<()> {
    db.write_with(install)?;
    for index in super::erase::INDEXES {
        db.write_with(|tx| Ok(tx.execute_batch(index)?))?;
    }
    Ok(())
}

fn valid(r: &Reader) -> bool {
    matches!(r.default_mode.as_str(), "en" | "bilingual" | "zh")
}

/// The destination is part of the name of the settings: nobody has agreed yet
/// that their text goes to another one.
pub(super) fn view(tx: &Transaction<'_>, cfg: &Settings, owner: &str) -> Result<ReaderView> {
    let id: String = tx.query_row("SELECT id FROM reader_dataset", [], |r| r.get(0))?;
    let dataset = digest(serde_json::to_vec(&(id, owner, &cfg.destination))?);
    let row: Option<(u64, Vec<u8>)> = tx
        .query_row(
            "SELECT revision,prefs FROM reader_settings WHERE owner=?",
            [&dataset],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (revision, values) = match row {
        Some((revision, bytes)) => {
            let values: Reader = serde_json::from_slice(&bytes)?;
            ensure!(
                valid(&values) && (1..=100_000).contains(&revision),
                "invalid reader settings"
            );
            (revision, values)
        }
        None => (
            0,
            Reader {
                enabled: false,
                default_mode: "en".into(),
            },
        ),
    };
    Ok(ReaderView {
        dataset,
        revision,
        values,
        destination: cfg.destination.clone(),
    })
}

pub(super) fn edit(
    tx: &Transaction<'_>,
    cfg: &Settings,
    owner: &str,
    q: ReaderWrite,
    recent: bool,
) -> Result<(Code, ReaderView)> {
    let before = view(tx, cfg, owner)?;
    if q.dataset != before.dataset || !valid(&q.values) {
        return Ok((Code::UNPROCESSABLE_ENTITY, before));
    }
    let fingerprint = digest(serde_json::to_vec(&q)?);
    let previous: Option<String> = tx
        .query_row(
            "SELECT digest FROM reader_receipts WHERE owner=? AND operation=?",
            (owner, &q.operation),
            |r| r.get(0),
        )
        .optional()?;
    if let Some(old) = previous {
        let code = if old == fingerprint {
            Code::OK
        } else {
            Code::CONFLICT
        };
        return Ok((code, before));
    }
    if q.expected_revision != before.revision || before.revision >= 100_000 {
        return Ok((Code::CONFLICT, before));
    }
    // Only turning off needs no recent approval by the issuer.
    let mut permitted = before.values.clone();
    permitted.enabled &= q.values.enabled;
    if !recent && permitted != q.values {
        return Ok((Code::PRECONDITION_REQUIRED, before));
    }
    tx.execute(
        "INSERT INTO reader_settings VALUES(?,?,?) ON CONFLICT(owner) DO UPDATE SET revision=excluded.revision,prefs=excluded.prefs",
        (&q.dataset, before.revision + 1, serde_json::to_vec(&q.values)?),
    )?;
    tx.execute(
        "INSERT INTO reader_receipts VALUES(?,?,?)",
        (owner, q.operation, fingerprint),
    )?;
    Ok((Code::OK, view(tx, cfg, owner)?))
}
