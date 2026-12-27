//! Revision-checked storage. An older copy cannot be opened for use.
use crate::{Journal, id};
use account_authority::{State, Store};
use rusqlite::{OptionalExtension, params};

fn checked(bytes: &[u8], rev: u64) -> Result<(), String> {
    let state = State::read(bytes).map_err(|_| "invalid state")?;
    if state.rev != rev {
        return Err("invalid revision".into());
    }
    Ok(())
}

impl Store for Journal {
    fn load(&self, account: &str) -> Result<Option<Vec<u8>>, String> {
        id(account).map_err(|e| e.to_string())?;
        let db = self.lock().map_err(|e| e.to_string())?;
        if db.blocked {
            return Err("review required".into());
        }
        let row = db
            .db
            .query_row(
                "SELECT revision,state FROM snapshots WHERE scope=?",
                [account],
                |r| Ok((r.get::<_, u64>(0)?, r.get::<_, Vec<u8>>(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        row.map(|(rev, bytes)| {
            checked(&bytes, rev)?;
            Ok(bytes)
        })
        .transpose()
    }

    fn save(&self, account: &str, was: u64, state: &[u8]) -> Result<(), String> {
        id(account).map_err(|e| e.to_string())?;
        let rev = was.checked_add(1).ok_or("revision exhausted")?;
        checked(state, rev)?;
        self.lock()
            .map_err(|e| e.to_string())?
            .write(|tx| {
                let old = tx
                    .query_row(
                        "SELECT revision,state FROM snapshots WHERE scope=?",
                        [account],
                        |r| Ok((r.get::<_, u64>(0)?, r.get::<_, Vec<u8>>(1)?)),
                    )
                    .optional()?;
                if let Some((revision, bytes)) = old {
                    anyhow::ensure!(revision == was, "stale revision");
                    checked(&bytes, revision).map_err(anyhow::Error::msg)?;
                } else {
                    anyhow::ensure!(was == 0, "missing revision");
                }
                tx.execute(
                    "INSERT INTO snapshots VALUES(?,?,?) ON CONFLICT(scope) DO UPDATE SET
                revision=excluded.revision,state=excluded.state",
                    params![account, rev, state],
                )?;
                Ok(())
            })
            .map_err(|e| e.to_string())
    }
}
