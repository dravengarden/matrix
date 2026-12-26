//! The highest epoch this Home has issued, kept beside its ledger. Backups
//! leave it out, like the revocation floors, so it still tells how far the
//! original Home got after an older ledger is put back (req-ab5305).
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::startup::{create_private, secure_open};
use crate::actor_ledger::{LedgerOrigin, Startup};

const RECORD: &str = "home-epoch.json";
const SCHEMA: &str = "dravengarden.matrix.home-epoch/v1";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    schema: String,
    home_id: String,
    epoch: i64,
}

/// Offline admission under the Controller lock. Open authorizes recovery only.
pub fn start_without_main(
    home: &cowboy::home_start::Home<'_>,
    fresh: bool,
) -> cowboy::home_start::Decision {
    match read(home.dir, home.id) {
        Ok(epoch) => home.inspect(epoch, fresh),
        Err(_) => cowboy::home_start::Decision::Stop("invalid Home epoch record"),
    }
}

fn read(dir: &Path, home_id: &str) -> Result<Option<i64>> {
    let file = match secure_open()?.open(dir.join(RECORD)) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    ensure!(file.metadata()?.is_file(), "invalid Home epoch record");
    let mut bytes = Vec::new();
    file.take(4096).read_to_end(&mut bytes)?;
    let saved: Record = serde_json::from_slice(&bytes).context("invalid Home epoch record")?;
    ensure!(
        saved.schema == SCHEMA && saved.home_id == home_id && saved.epoch > 0,
        "incompatible Home epoch record"
    );
    Ok(Some(saved.epoch))
}

/// How to open the ledger in `dir`. A snapshot, or a ledger older than the
/// record, was put back and must be recovered as one.
pub(super) fn startup(dir: &Path, home_id: &str) -> Result<Startup> {
    let recorded = read(dir, home_id)?;
    let Some(ledger) = LedgerOrigin::read(dir)? else {
        ensure!(recorded.is_none(), "missing ledger in initialized Home");
        return Ok(Startup::Live);
    };
    if !ledger.snapshot && recorded.is_none_or(|epoch| ledger.epoch >= epoch) {
        return Ok(Startup::Live);
    }
    let epoch_floor = recorded.context("restored Home has no epoch record")?;
    tracing::warn!(
        epoch_floor,
        ledger_epoch = ledger.epoch,
        snapshot = ledger.snapshot,
        "Recovering a restored Home ledger"
    );
    Ok(Startup::Restore { epoch_floor })
}

/// Call before anything can use `epoch`.
pub(super) fn record(dir: &Path, home_id: &str, epoch: i64) -> Result<()> {
    let bytes = serde_json::to_vec(&Record {
        schema: SCHEMA.into(),
        home_id: home_id.into(),
        epoch,
    })?;
    let tmp = dir.join(format!(".home-epoch-{:032x}.tmp", rand::random::<u128>()));
    let mut file = create_private(&tmp)?;
    let result = (|| {
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(&tmp, dir.join(RECORD))?;
        File::open(dir)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
