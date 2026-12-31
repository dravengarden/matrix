//! Account observations are independent of session history and turn totals.
//! Only the capability belongs to a particular session and worker epoch.
use super::Joined;
use crate::account_contract::Quota;
use anyhow::Result;
use machine_link::Session;
use rusqlite::{OptionalExtension, Transaction};

pub(crate) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS settings_quota_worker(
        session TEXT PRIMARY KEY, epoch TEXT NOT NULL) STRICT;
        CREATE TABLE IF NOT EXISTS settings_quota(
        scope TEXT PRIMARY KEY, generation INTEGER, at INTEGER, reading TEXT,
        attempted INTEGER, reply INTEGER) STRICT;",
    )?;
    Ok(())
}

pub(crate) fn latest(tx: &Transaction<'_>, scope: &str, generation: u64) -> Result<Option<Quota>> {
    let text: Option<String> = tx
        .query_row(
            "SELECT reading FROM settings_quota WHERE scope=? AND generation=?",
            (scope, generation),
            |r| r.get(0),
        )
        .optional()?;
    Ok(text.map(|s| serde_json::from_str(&s)).transpose()?)
}

fn save(tx: &Transaction<'_>, scope: &str, generation: u64, id: &str, q: &Quota) -> Result<()> {
    let present = q.short.is_some() || q.week.is_some() || q.limits.is_some();
    if present {
        tx.execute("INSERT INTO settings_quota(scope,generation,at,reading) VALUES(?,?,?,?)
          ON CONFLICT(scope) DO UPDATE SET generation=excluded.generation,at=excluded.at,reading=excluded.reading
          WHERE generation IS NULL OR generation<excluded.generation OR (generation=excluded.generation AND at<=excluded.at)",
          (scope,generation,q.read_ms,serde_json::to_string(q)?))?;
    }
    if let Some(at) = id
        .strip_prefix("windows:")
        .and_then(|s| s.parse::<u64>().ok())
    {
        tx.execute(
            "UPDATE settings_quota SET reply=? WHERE scope=? AND attempted=?",
            (present, scope, at),
        )?;
    }
    Ok(())
}

// A new sign-in hides old figures, but must not reset the minute.
fn reserve(tx: &Transaction<'_>, scope: &str, at: u64) -> Result<bool> {
    Ok(tx.execute(
        "INSERT INTO settings_quota(scope,attempted) VALUES(?,?)
        ON CONFLICT(scope) DO UPDATE SET attempted=excluded.attempted,reply=NULL
        WHERE attempted IS NULL OR attempted+60000<=excluded.attempted",
        (scope, at),
    )? == 1)
}

impl Joined {
    pub(crate) fn record_windows(
        &self,
        b: &Session,
        id: &str,
        report: &str,
        now: u64,
    ) -> Result<()> {
        let (Some(epoch), Some(generation)) = (&b.worker, b.launch.provider_auth_generation) else {
            return Ok(());
        };
        if !self.offers.quota
            || b.launch.provider != "codex"
            || self.side_lane(&b.launch.session_id).is_err()
        {
            return Ok(());
        }
        let q: Quota = serde_json::from_str(report)?;
        // Named limits come from the Machine's reader, never from a worker.
        if q.limits.is_some() || q.read_ms == 0 || q.read_ms > now.saturating_add(60000) {
            return Ok(());
        }
        self.db.write_with(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO settings_quota_worker VALUES(?,?)",
                (&b.launch.session_id, epoch),
            )?;
            save(tx, &b.account, generation, id, &q)
        })
    }

    pub(crate) fn claim_windows(&self, b: &Session, at: u64) -> Result<Option<bool>> {
        let s = &b.launch.session_id;
        if !self.offers.quota
            || b.launch.provider != "codex"
            || self.side_lane(s).is_err()
            || self.check_side(s).is_err()
        {
            return Ok(None);
        }
        self.db.write_with(|tx| {
            if super::manage::trashed(tx, s)?.is_some() {
                return Ok(None);
            }
            if !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM settings_quota_worker WHERE session=? AND epoch=?)",
                (s, &b.worker),
                |r| r.get::<_, bool>(0),
            )? {
                return Ok(None);
            }
            reserve(tx, &b.account, at).map(Some)
        })
    }
}

/// The reader of a Google account runs on the Machine and needs no worker.
/// Both providers share the minute per account and the stored reading.
pub(crate) fn reserve_limits(db: &ledger::Journal, scope: &str, at: u64) -> Result<bool> {
    db.write_with(|tx| reserve(tx, scope, at))
}

/// The minute counts from the question to Google, which leaves after the one
/// for the profile. Without the reservation of this press nothing leaves.
pub(crate) fn dispatch_limits(
    db: &ledger::Journal,
    scope: &str,
    reserved: u64,
    at: u64,
) -> Result<bool> {
    db.write_with(|tx| {
        Ok(tx.execute(
            "UPDATE settings_quota SET attempted=max(attempted,?) WHERE scope=? AND attempted=?",
            (at, scope, reserved),
        )? == 1)
    })
}

pub(crate) fn record_limits(
    db: &ledger::Journal,
    scope: &str,
    generation: u64,
    q: &Quota,
) -> Result<()> {
    db.write_with(|tx| save(tx, scope, generation, "limits", q))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    #[test]
    fn one_read_across_reopen_and_preserve_missing_fields() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("quota");
        {
            let mut c = Connection::open(&path)?;
            let tx = c.transaction()?;
            install(&tx)?;
            let q = serde_json::from_str(r#"{"read_ms":50,"week":{"used":10}}"#)?;
            save(&tx, "one", 3, "passive", &q)?;
            assert!(reserve(&tx, "one", 1000)?);
            tx.commit()?;
        }
        let mut c = Connection::open(path)?;
        let tx = c.transaction()?;
        assert!(!reserve(&tx, "one", 60999)?);
        assert!(reserve(&tx, "two", 60999)?);
        save(
            &tx,
            "one",
            3,
            "windows:1000",
            &serde_json::from_str(r#"{"read_ms":1001}"#)?,
        )?;
        save(
            &tx,
            "one",
            3,
            "passive",
            &serde_json::from_str(r#"{"read_ms":49,"short":{"used":2}}"#)?,
        )?;
        let q = latest(&tx, "one", 3)?.unwrap();
        assert!(q.short.is_none() && q.week.unwrap().reset.is_none());
        assert!(latest(&tx, "one", 4)?.is_none());
        assert!(latest(&tx, "two", 3)?.is_none());
        assert!(reserve(&tx, "one", 61000)?);
        Ok(())
    }
}
