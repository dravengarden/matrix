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

fn save(
    tx: &Transaction<'_>,
    scope: &str,
    generation: u64,
    id: &str,
    q: &Quota,
    legacy: Option<u64>,
) -> Result<bool> {
    let present = q.short.is_some() || q.week.is_some() || q.limits.is_some();
    let stored = present && tx.execute("INSERT INTO settings_quota(scope,generation,at,reading) VALUES(?,?,?,?)
          ON CONFLICT(scope) DO UPDATE SET generation=excluded.generation,at=excluded.at,reading=excluded.reading
          WHERE generation IS NULL OR generation<excluded.generation OR ((generation=excluded.generation OR generation=?) AND at<=excluded.at)",
          (scope,generation,q.read_ms,serde_json::to_string(q)?,legacy))? == 1;
    if let Some(at) = id
        .strip_prefix("windows:")
        .and_then(|s| s.parse::<u64>().ok())
    {
        tx.execute(
            "UPDATE settings_quota SET reply=? WHERE scope=? AND attempted=?",
            (stored, scope, at),
        )?;
    }
    Ok(stored)
}

/// The interval of the old service, for automatic and manual readings alike.
pub(crate) const INTERVAL: u64 = 300_000;
const LONGEST: u64 = 3_600_000;
const QUICK: i64 = 2;
/// A refused sign-in waits the longest time at once.
const REFUSED: i64 = 6;

/// `reply` holds how the last question ended: nothing while it is open or was
/// lost, 1 with figures, a negative number for that many failures in a row.
/// An open question keeps the failures before it.
fn failures(reply: Option<i64>) -> i64 {
    reply.map_or(0, |n| n.min(0).saturating_neg())
}
/// How the next question of an account is found.
#[derive(Clone, Copy, Default)]
pub(crate) struct Due {
    /// A later sign-in ends the wait of a refused one, not the interval.
    pub renewed: bool,
    /// The first two failures are tried again early: one minute after the
    /// answer, then two. The old service counts an answer that comes from a
    /// Machine as 45 seconds after the question, the longest it waits.
    pub early: bool,
}
impl From<bool> for Due {
    fn from(renewed: bool) -> Self {
        Self {
            renewed,
            early: false,
        }
    }
}
/// The longest wait for the reader of Codex.
pub(crate) const ANSWER: u64 = 45_000;
fn wait(failures: i64, early: bool) -> u64 {
    if early && (1..=QUICK).contains(&failures) {
        ANSWER + 60_000 * failures.unsigned_abs()
    } else if failures <= QUICK {
        INTERVAL
    } else {
        (INTERVAL << (failures - QUICK).min(10)).min(LONGEST)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Read,
    Failed,
    Throttled,
    SignIn,
}

/// The last question for this account and when the next one may leave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pace {
    pub last: u64,
    pub next: u64,
    pub failures: i64,
}
pub(crate) fn pace(tx: &Transaction<'_>, scope: &str, due: impl Into<Due>) -> Result<Option<Pace>> {
    let due = due.into();
    Ok(tx
        .query_row(
            "SELECT attempted,reply FROM settings_quota WHERE scope=? AND attempted IS NOT NULL",
            [scope],
            |r| Ok((r.get::<_, u64>(0)?, r.get::<_, Option<i64>>(1)?)),
        )
        .optional()?
        .map(|(last, reply)| {
            let failures = if due.renewed { 0 } else { failures(reply) };
            Pace {
                last,
                next: last.saturating_add(wait(failures, due.early)),
                failures,
            }
        }))
}

/// Taken before anything leaves, so a restart keeps the interval. A new
/// sign-in hides old figures, but must not reset it.
fn reserve(tx: &Transaction<'_>, scope: &str, at: u64, due: impl Into<Due>) -> Result<bool> {
    if pace(tx, scope, due)?.is_some_and(|p| at < p.next) {
        return Ok(false);
    }
    tx.execute(
        "INSERT INTO settings_quota(scope,attempted) VALUES(?,?)
        ON CONFLICT(scope) DO UPDATE SET attempted=excluded.attempted,
        reply=CASE WHEN reply<0 THEN reply END",
        (scope, at),
    )?;
    Ok(true)
}

/// A reset takes the place of the next question of its account, but it waits
/// for no interval and says nothing about the figures.
pub(crate) fn charge(tx: &Transaction<'_>, scope: &str, at: u64) -> Result<()> {
    tx.execute(
        "INSERT INTO settings_quota(scope,attempted,reply) VALUES(?,?,1)
        ON CONFLICT(scope) DO UPDATE SET attempted=excluded.attempted",
        (scope, at),
    )?;
    Ok(())
}

/// The end of the only open question of this account. Returns the failures
/// in a row.
pub(crate) fn settle(db: &ledger::Journal, scope: &str, outcome: Outcome) -> Result<i64> {
    db.write_with(|tx| {
        let before = pace(tx, scope, false)?.map_or(0, |p| p.failures);
        let failures = match outcome {
            Outcome::Read => 0,
            Outcome::Failed => before.saturating_add(1),
            Outcome::Throttled => before.saturating_add(1).max(QUICK + 1),
            Outcome::SignIn => before.saturating_add(1).max(REFUSED),
        };
        let reply = if failures == 0 { 1 } else { -failures };
        tx.execute(
            "UPDATE settings_quota SET reply=? WHERE scope=?",
            (reply, scope),
        )?;
        Ok(failures)
    })
}

/// Whether the worker answered the question of `at`, and with figures.
pub(crate) fn answered(db: &ledger::Journal, scope: &str, at: u64) -> Result<Option<bool>> {
    db.read_with(|tx| {
        let reply: Option<i64> = tx.query_row(
            "SELECT reply FROM settings_quota WHERE scope=? AND attempted=?",
            (scope, at),
            |r| r.get(0),
        )?;
        Ok(reply.filter(|n| *n >= 0).map(|n| n == 1))
    })
}

impl Joined {
    /// A session that is not in the trash. One that cannot be read is not kept.
    pub(crate) fn kept(&self, session: &str) -> bool {
        let trashed = self.db.read_with(|tx| super::manage::trashed(tx, session));
        matches!(trashed, Ok(None))
    }
    pub(crate) fn record_windows(
        &self,
        b: &Session,
        (scope, login, legacy): (&str, u64, Option<u64>),
        id: &str,
        report: &str,
        now: u64,
    ) -> Result<()> {
        let Some(epoch) = &b.worker else {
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
            save(tx, scope, login, id, &q, legacy).map(|_| ())
        })
    }

    pub(crate) fn claim_windows(
        &self,
        b: &Session,
        at: u64,
        renewed: bool,
    ) -> Result<Option<bool>> {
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
            reserve(tx, &b.account, at, renewed).map(Some)
        })
    }
}

/// The reader of an account runs on the Machine and needs no worker.
/// Both providers share the interval per account and the stored reading.
pub(crate) fn reserve_limits(
    db: &ledger::Journal,
    scope: &str,
    at: u64,
    due: impl Into<Due>,
) -> Result<bool> {
    db.write_with(|tx| reserve(tx, scope, at, due))
}

/// The interval counts from the question to Google, which leaves after the one
/// for the profile. Without the reservation of this question nothing leaves.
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

// Read before checking the current shared sign-in. Only this exact
// pre-existing generation may be a place number written by service 37.
// A different generation that races the check must not be overwritten.
pub(crate) fn previous_generation(db: &ledger::Journal, scope: &str) -> Result<Option<u64>> {
    db.read_with(|tx| {
        Ok(tx
            .query_row(
                "SELECT generation FROM settings_quota WHERE scope=?",
                [scope],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    })
}

pub(crate) fn record_limits(
    db: &ledger::Journal,
    scope: &str,
    generation: u64,
    q: &Quota,
    legacy: Option<u64>,
) -> Result<()> {
    db.write_with(|tx| {
        anyhow::ensure!(
            save(tx, scope, generation, "limits", q, legacy)?,
            "quota reading not stored"
        );
        Ok(())
    })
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
            save(&tx, "one", 3, "passive", &q, None)?;
            assert!(reserve(&tx, "one", 1000, false)?);
            tx.commit()?;
        }
        let mut c = Connection::open(path)?;
        let tx = c.transaction()?;
        assert!(!reserve(&tx, "one", 300999, false)?);
        assert!(reserve(&tx, "two", 300999, false)?);
        save(
            &tx,
            "one",
            3,
            "windows:1000",
            &serde_json::from_str(r#"{"read_ms":1001}"#)?,
            None,
        )?;
        save(
            &tx,
            "one",
            3,
            "passive",
            &serde_json::from_str(r#"{"read_ms":49,"short":{"used":2}}"#)?,
            None,
        )?;
        let q = latest(&tx, "one", 3)?.unwrap();
        assert!(q.short.is_none() && q.week.unwrap().reset.is_none());
        assert!(latest(&tx, "one", 4)?.is_none());
        assert!(latest(&tx, "two", 3)?.is_none());
        assert!(reserve(&tx, "one", 301000, false)?);
        Ok(())
    }

    #[test]
    fn failures_wait_longer_across_a_restart_and_an_answer_ends_it() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let open = || ledger::Journal::open(&dir.path().join("db"), &dir.path().join("witness"));
        let mut db = ledger::Journal::create(&dir.path().join("db"), &dir.path().join("witness"))?;
        db.write_with(install)?;
        let mut at = 1_000;
        let next = |db: &ledger::Journal, renewed| {
            let p = db.read_with(|tx| pace(tx, "one", renewed)).unwrap();
            p.unwrap().next - p.unwrap().last
        };
        for (outcome, minutes) in [
            (Outcome::Failed, 5),
            (Outcome::Failed, 5),
            (Outcome::Failed, 10),
            (Outcome::Failed, 20),
            (Outcome::Read, 5),
            (Outcome::Throttled, 10),
            (Outcome::Read, 5),
            (Outcome::SignIn, 60),
        ] {
            assert!(reserve_limits(&db, "one", at, false)?);
            settle(&db, "one", outcome)?;
            assert_eq!(next(&db, false), minutes * 60_000, "{outcome:?}");
            // The service ends and starts again.
            drop(db);
            db = open()?;
            let wait = minutes * 60_000;
            assert!(!reserve_limits(&db, "one", at + wait - 1, false)?);
            at += wait;
        }
        // Another sign-in keeps the interval only.
        assert_eq!(next(&db, true), INTERVAL);
        // A question whose answer was lost with the service: again after the
        // interval, and the failures before it still count.
        assert!(reserve_limits(&db, "two", 1_000, false)?);
        assert!(!reserve_limits(&db, "two", 300_999, false)?);
        assert!(reserve_limits(&db, "two", 301_000, false)?);
        for _ in 0..3 {
            settle(&db, "two", Outcome::Failed)?;
        }
        assert!(reserve_limits(&db, "two", 901_000, false)?);
        assert_eq!(answered(&db, "two", 901_000)?, None);
        assert!(!reserve_limits(&db, "two", 1_500_999, false)?);
        Ok(())
    }
}
