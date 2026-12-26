//! Dispatch is external. A successful mark_may_have_sent is the one-shot
//! permission to dispatch. No network operation holds a SQLite transaction.
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};

use super::{
    Authority, HomeWriter,
    ledger::{authorize, check_epoch},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectClass {
    Idempotent = 1,
    Authoritative = 2,
    Unverifiable = 3,
}

pub struct EffectIntent<'a> {
    pub effect_id: &'a str,
    pub class: EffectClass,
    pub payload: &'a [u8],
    pub reservation: i64,
}

impl EffectIntent<'_> {
    pub(super) fn prepare(&self, tx: &Connection, receipt: i64, day: i64) -> Result<()> {
        ensure!(
            !self.effect_id.is_empty() && self.reservation >= 0,
            "invalid intent"
        );
        tx.execute("INSERT OR IGNORE INTO budget VALUES(?,0,0)", [day])?;
        // Outstanding work carries across UTC midnight. Only settled
        // spend resets. Subtract first to avoid overflowing a large request.
        ensure!(
            tx.execute(
                "UPDATE budget SET reserved=reserved+?1 WHERE day=?2
            AND ?1 <= (SELECT daily_limit FROM home)-settled
                -(SELECT coalesce(sum(reserved),0) FROM budget)",
                params![self.reservation, day]
            )? == 1,
            "daily budget exhausted"
        );
        tx.execute(
            "INSERT INTO effects(effect_id,receipt,class,payload,day,cost) VALUES(?,?,?,?,?,?)",
            params![
                self.effect_id,
                receipt,
                self.class as i64,
                self.payload,
                day,
                self.reservation
            ],
        )?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionState {
    Prepared,
    Running,
    Stopped,
    WorkerLost,
    Abandoned,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectOutcome {
    NotSent,
    Applied,
    NotApplied,
    Unknown,
    PartiallyApplied,
}

#[derive(Debug, Clone)]
pub struct Attempt {
    pub effect_id: String,
    pub home_epoch: i64,
    pub attempt_generation: i64,
}

#[derive(Debug)]
pub struct Effect {
    pub attempt: Attempt,
    pub class: EffectClass,
    pub execution: ExecutionState,
    pub outcome: EffectOutcome,
    pub may_have_sent: bool,
    pub sent_generation: Option<i64>,
    pub charged: Option<i64>,
    pub payload: Vec<u8>,
}

pub(super) fn class(value: i64) -> rusqlite::Result<EffectClass> {
    match value {
        1 => Ok(EffectClass::Idempotent),
        2 => Ok(EffectClass::Authoritative),
        3 => Ok(EffectClass::Unverifiable),
        _ => Err(rusqlite::Error::InvalidQuery),
    }
}

pub(super) fn execution(value: &str) -> rusqlite::Result<ExecutionState> {
    match value {
        "Prepared" => Ok(ExecutionState::Prepared),
        "Running" => Ok(ExecutionState::Running),
        "Stopped" => Ok(ExecutionState::Stopped),
        "WorkerLost" => Ok(ExecutionState::WorkerLost),
        "Abandoned" => Ok(ExecutionState::Abandoned),
        _ => Err(rusqlite::Error::InvalidQuery),
    }
}

pub(super) fn recover(tx: &Connection, restore: bool) -> Result<()> {
    // Even a snapshot of a prepared attempt cannot prove it was never sent.
    tx.execute(
        "UPDATE effects SET
        execution=CASE WHEN class=3 AND (?1 OR may_have_sent) THEN 'Abandoned' ELSE 'WorkerLost' END,
        outcome=CASE WHEN ?1 THEN 'Unknown' WHEN may_have_sent THEN outcome ELSE 'NotSent' END,
        sent_generation=CASE WHEN ?1 THEN attempt_generation ELSE sent_generation END,
        may_have_sent=?1 OR may_have_sent
        WHERE charged IS NULL AND (?1 OR execution='Running')",
        [restore],
    )?;
    Ok(())
}

fn fence(tx: &Connection, attempt: &Attempt) -> Result<()> {
    check_epoch(tx, attempt.home_epoch)?;
    ensure!(
        tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM effects JOIN log USING(receipt)
        WHERE effect_id=? AND attempt_generation=? AND charged IS NULL
        AND actor NOT IN (SELECT actor FROM deleted))",
            params![attempt.effect_id, attempt.attempt_generation],
            |r| r.get::<_, bool>(0)
        )?,
        "stale, terminal or deleted attempt"
    );
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub struct NegativeCharge(pub i64);

impl std::fmt::Display for NegativeCharge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "negative effect charge: {}", self.0)
    }
}

impl std::error::Error for NegativeCharge {}

enum Settlement<'a> {
    Completion,
    Reconciliation,
    Evidence(&'a str),
}

fn release(tx: &Connection, cost: i64, day: i64, charge: i64) -> Result<()> {
    ensure!(
        tx.execute(
            "UPDATE budget SET reserved=reserved-?,settled=settled+? WHERE day=?",
            params![cost, charge, day]
        )? == 1,
        "missing reservation"
    );
    Ok(())
}

/// Effects of deleted actors that were certainly never sent.
const UNSENT_OF_DELETED: &str = "charged IS NULL AND may_have_sent=0
    AND receipt IN (SELECT receipt FROM log JOIN deleted USING(actor))";

pub(super) fn has_deleted(db: &Connection) -> Result<bool> {
    let sql = format!("SELECT EXISTS(SELECT 1 FROM effects WHERE {UNSENT_OF_DELETED})");
    Ok(db.query_row(&sql, [], |row| row.get(0))?)
}

/// Settle at most `limit` of them. The rest stays fenced meanwhile.
pub(super) fn cancel_deleted(tx: &Connection, limit: usize) -> Result<()> {
    let mut stmt = tx.prepare(&format!(
        "UPDATE effects SET execution='Stopped',outcome='NotSent',charged=0 WHERE rowid IN
         (SELECT rowid FROM effects WHERE {UNSENT_OF_DELETED} LIMIT {limit}) RETURNING cost,day"
    ))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        release(tx, row.get(0)?, row.get(1)?, 0)?;
    }
    Ok(())
}

/// Nobody knows any more what became of the open effects of `actor`, and it will not hear
/// of them. As with others that were given up, the reservation stays.
pub(super) fn give_up(tx: &Connection, actor: &str) -> Result<()> {
    let open = "charged IS NULL AND receipt IN (SELECT receipt FROM log WHERE actor=?)";
    tx.execute(
        &format!(
            "INSERT INTO effect_schedule(effect_id,reported)
             SELECT effect_id,1 FROM effects WHERE {open}
             ON CONFLICT(effect_id) DO UPDATE SET reported=1"
        ),
        [actor],
    )?;
    tx.execute(
        &format!(
            "UPDATE effects SET execution='Abandoned',outcome='Unknown',may_have_sent=1,
             sent_generation=attempt_generation WHERE {open}"
        ),
        [actor],
    )?;
    Ok(())
}

pub(super) fn find(db: &Connection, auth: Authority<'_>, id: &str) -> Result<Effect> {
    authorize(db, auth)?;
    let sql = "SELECT epoch,attempt_generation,class,execution,outcome,may_have_sent,
               charged,payload,sent_generation FROM effects JOIN log USING(receipt)
               JOIN actors USING(actor) CROSS JOIN home
               WHERE effect_id=? AND owner_scope=? AND actor NOT IN (SELECT actor FROM deleted)";
    Ok(db.query_row(sql, params![id, auth.owner_scope], |r| {
        use rusqlite::Error::InvalidQuery;
        Ok(Effect {
            attempt: Attempt {
                effect_id: id.into(),
                home_epoch: r.get(0)?,
                attempt_generation: r.get(1)?,
            },
            class: class(r.get(2)?)?,
            execution: execution(&r.get::<_, String>(3)?)?,
            outcome: match r.get::<_, String>(4)?.as_str() {
                "NotSent" => EffectOutcome::NotSent,
                "Applied" => EffectOutcome::Applied,
                "NotApplied" => EffectOutcome::NotApplied,
                "Unknown" => EffectOutcome::Unknown,
                "PartiallyApplied" => EffectOutcome::PartiallyApplied,
                _ => return Err(InvalidQuery),
            },
            may_have_sent: r.get(5)?,
            charged: r.get(6)?,
            payload: r.get(7)?,
            sent_generation: r.get(8)?,
        })
    })?)
}

impl HomeWriter {
    /// Compare and advance the generation observed by the scheduler.
    pub fn start_attempt(&mut self, previous: &Attempt) -> Result<Attempt> {
        let tx = self.immediate()?;
        fence(&tx, previous)?;
        let generation = tx.query_row(
            "UPDATE effects SET execution='Running',
            attempt_generation=attempt_generation+1 WHERE effect_id=?
            AND (execution='Prepared' OR
                 (execution='WorkerLost' AND sent_generation IS NOT attempt_generation)) RETURNING attempt_generation",
            [&previous.effect_id],
            |r| r.get(0),
        )?;
        tx.commit()?;
        Ok(Attempt {
            attempt_generation: generation,
            ..previous.clone()
        })
    }

    pub fn mark_may_have_sent(&mut self, attempt: &Attempt) -> Result<()> {
        let tx = self.immediate()?;
        fence(&tx, attempt)?;
        ensure!(
            tx.execute(
                "UPDATE effects SET may_have_sent=1,sent_generation=attempt_generation,outcome='Unknown'
            WHERE effect_id=? AND execution='Running' AND sent_generation IS NOT attempt_generation",
                [&attempt.effect_id]
            )? == 1,
            "dispatch already claimed or fenced"
        );
        #[cfg(test)]
        super::tests::crash_at("before-send");
        tx.commit()?;
        #[cfg(test)]
        super::tests::crash_at("after-send");
        Ok(())
    }

    pub fn worker_lost(&mut self, attempt: &Attempt) -> Result<()> {
        let tx = self.immediate()?;
        fence(&tx, attempt)?;
        ensure!(
            tx.execute(
                "UPDATE effects SET execution=CASE WHEN class=3 AND may_have_sent
            THEN 'Abandoned' ELSE 'WorkerLost' END WHERE effect_id=? AND execution='Running'",
                [&attempt.effect_id]
            )? == 1,
            "worker already fenced"
        );
        tx.commit()?;
        Ok(())
    }

    /// Only after Class 1 idempotency or Class 2 authoritative evidence
    /// permits another dispatch. Retain the original identity and reservation.
    pub fn reconcile_retry(&mut self, attempt: &Attempt) -> Result<()> {
        let tx = self.immediate()?;
        fence(&tx, attempt)?;
        ensure!(
            tx.execute(
                "UPDATE effects SET execution='Prepared',
            outcome=CASE WHEN class=2 THEN 'NotApplied' ELSE 'Unknown' END
            WHERE effect_id=? AND execution='WorkerLost' AND sent_generation=attempt_generation
            AND class IN (1,2)",
                [&attempt.effect_id]
            )? == 1,
            "not eligible for reconciliation"
        );
        tx.commit()?;
        Ok(())
    }

    /// Cancel a never-dispatched intent, including a worker that has not
    /// yet claimed dispatch. The same transaction fences a racing send.
    pub fn cancel_never_sent(&mut self, attempt: &Attempt) -> Result<()> {
        let tx = self.immediate()?;
        fence(&tx, attempt)?;
        let (cost, day) = tx.query_row(
            "UPDATE effects SET execution='Stopped',outcome='NotSent',charged=0
             WHERE effect_id=? AND may_have_sent=0 RETURNING cost,day",
            [&attempt.effect_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        release(&tx, cost, day, 0)?;
        tx.commit()?;
        Ok(())
    }

    /// Trusted host only. Record the verified external receipt reference for
    /// an abandoned or deleted effect. This never grants dispatch permission.
    pub fn settle_with_evidence(
        &mut self,
        attempt: &Attempt,
        outcome: EffectOutcome,
        charge: i64,
        evidence_ref: &str,
    ) -> Result<()> {
        ensure!(
            !evidence_ref.trim().is_empty(),
            "missing settlement evidence"
        );
        self.settle(
            attempt,
            outcome,
            charge,
            Settlement::Evidence(evidence_ref),
            None,
        )
    }

    pub fn complete(
        &mut self,
        attempt: &Attempt,
        outcome: EffectOutcome,
        charge: i64,
    ) -> Result<()> {
        self.settle(attempt, outcome, charge, Settlement::Completion, None)
    }

    /// Settle and queue `report` for the actor in one transaction.
    pub fn complete_with_report(
        &mut self,
        attempt: &Attempt,
        outcome: EffectOutcome,
        charge: i64,
        report: &[u8],
    ) -> Result<()> {
        self.settle(
            attempt,
            outcome,
            charge,
            Settlement::Completion,
            Some(report),
        )
    }

    pub fn reconcile_receipt(
        &mut self,
        attempt: &Attempt,
        outcome: EffectOutcome,
        charge: i64,
    ) -> Result<()> {
        self.settle(attempt, outcome, charge, Settlement::Reconciliation, None)
    }

    pub fn reconcile_with_report(
        &mut self,
        attempt: &Attempt,
        outcome: EffectOutcome,
        charge: i64,
        report: &[u8],
    ) -> Result<()> {
        self.settle(
            attempt,
            outcome,
            charge,
            Settlement::Reconciliation,
            Some(report),
        )
    }

    fn settle(
        &mut self,
        attempt: &Attempt,
        outcome: EffectOutcome,
        charge: i64,
        source: Settlement<'_>,
        report: Option<&[u8]>,
    ) -> Result<()> {
        if charge < 0 {
            return Err(NegativeCharge(charge).into());
        }
        let value = match outcome {
            EffectOutcome::Applied => "Applied",
            EffectOutcome::NotApplied => "NotApplied",
            EffectOutcome::PartiallyApplied => "PartiallyApplied",
            _ => anyhow::bail!("inconclusive receipt"),
        };
        let tx = self.immediate()?;
        let evidence = match source {
            Settlement::Evidence(reference) => {
                check_epoch(&tx, attempt.home_epoch)?;
                Some(reference)
            }
            _ => {
                fence(&tx, attempt)?;
                None
            }
        };
        // An actual overrun is still a receipt. Record it in full and
        // let subsequent admissions observe the exhausted cap.
        let sql = "UPDATE effects SET execution='Stopped',outcome=?1,charged=?2,evidence_ref=?3
            WHERE effect_id=?4 AND attempt_generation=?5 AND charged IS NULL AND may_have_sent
            AND ((?3 IS NOT NULL AND ((class=3 AND execution='Abandoned') OR receipt IN
                 (SELECT receipt FROM log JOIN deleted USING(actor))))
              OR (?3 IS NULL AND ?6 AND execution='WorkerLost' AND class IN (1,2))
              OR (?3 IS NULL AND NOT ?6 AND execution='Running' AND sent_generation=attempt_generation))
            RETURNING cost,day";
        let (cost, day) = tx.query_row(
            sql,
            params![
                value,
                charge,
                evidence,
                attempt.effect_id,
                attempt.attempt_generation,
                matches!(source, Settlement::Reconciliation)
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        release(&tx, cost, day, charge)?;
        if let Some(report) = report {
            super::delivery::report(&tx, &attempt.effect_id, report)?;
        }
        #[cfg(test)]
        super::tests::crash_at("before-receipt");
        tx.commit()?;
        #[cfg(test)]
        super::tests::crash_at("after-receipt");
        self.work_queued |= report.is_some();
        Ok(())
    }
}
