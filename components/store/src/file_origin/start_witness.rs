//! Read all three settled observations from a single witness.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Stamp {
    pub count: i64,
    pub run: String,
    pub restored: i64,
}

fn stamp(witness: &Witness, file: DataFile, db: Option<&Connection>) -> Result<Stamp> {
    let entry = witness
        .files
        .get(file.as_str())
        .context("missing file witness")?;
    ensure!(
        entry.pending.is_none() && !entry.pending_restore,
        "unsettled file witness"
    );
    let last = entry.last.as_ref().context("empty file witness")?;
    if let Some(db) = db {
        ensure!(
            !is_marked(db)? && !has_table(db, "snapshot_origin")?,
            "unobserved snapshot"
        );
        let (count, run): (i64, String) =
            db.query_row("SELECT count,run FROM file_start WHERE id=1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        let epoch: i64 = db.query_row(
            "SELECT coalesce(max(epoch),0) FROM file_restores",
            [],
            |r| r.get(0),
        )?;
        ensure!(
            count == last.count && run == last.run && epoch == entry.epoch,
            "file witness mismatch"
        );
    }
    Ok(Stamp {
        count: last.count,
        run: last.run.clone(),
        restored: entry.epoch,
    })
}

pub(crate) fn settled(
    dir: &Path,
    ledger: &Connection,
    auth: &Connection,
) -> Result<(Stamp, Stamp, Stamp)> {
    ensure!(
        dir.join(WITNESS).symlink_metadata()?.is_file(),
        "missing file witness"
    );
    let (witness, _) = read(dir, DataFile::Ledger)?;
    Ok((
        stamp(&witness, DataFile::Main, None)?,
        stamp(&witness, DataFile::Ledger, Some(ledger))?,
        stamp(&witness, DataFile::Auth, Some(auth))?,
    ))
}

pub(crate) fn verify_main(dir: &Path, main: &Connection, expected: &Stamp) -> Result<()> {
    let (witness, _) = read(dir, DataFile::Main)?;
    ensure!(
        stamp(&witness, DataFile::Main, Some(main))? == *expected,
        "wrong Main at closure"
    );
    Ok(())
}
