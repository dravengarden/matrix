//! Dispatch is external. A successful mark_may_have_sent is the one-shot
//! permission to dispatch. No network operation holds a SQLite transaction.
use anyhow::{Result, ensure};
use rusqlite::{Transaction, params};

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
    pub(super) fn prepare(&self, tx: &Transaction<'_>, receipt: i64, day: i64) -> Result<()> {
        ensure!(
            !self.effect_id.is_empty() && self.reservation >= 0,
            "invalid intent"
        );
        tx.execute("INSERT OR IGNORE INTO budget VALUES(?,0,0)", [day])?;
        // Subtract first so an overflowing sum cannot promote to REAL.
        ensure!(
            tx.execute(
                "UPDATE budget SET reserved=reserved+?1 WHERE day=?2
            AND ?1 <= (SELECT daily_limit FROM home)-settled-reserved",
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
    pub charged: Option<i64>,
    pub payload: Vec<u8>,
}

pub(super) fn recover(tx: &Transaction<'_>, restore: bool) -> Result<()> {
    // Even a snapshot of a prepared attempt cannot prove it was never sent.
    tx.execute(
        "UPDATE effects SET
        execution=CASE WHEN class=3 AND (?1 OR may_have_sent) THEN 'Abandoned' ELSE 'WorkerLost' END,
        outcome=CASE WHEN ?1 OR may_have_sent THEN 'Unknown' ELSE 'NotSent' END,
        may_have_sent=?1 OR may_have_sent
        WHERE charged IS NULL AND (?1 OR execution='Running')",
        [restore],
    )?;
    Ok(())
}

fn fence(tx: &Transaction<'_>, attempt: &Attempt) -> Result<()> {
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

impl HomeWriter {
    pub fn effect(&self, auth: Authority<'_>, id: &str) -> Result<Effect> {
        authorize(&self.db, auth)?;
        let sql = "SELECT epoch,attempt_generation,class,execution,outcome,may_have_sent,
                   charged,payload FROM effects JOIN log USING(receipt)
                   JOIN actors USING(actor) CROSS JOIN home
                   WHERE effect_id=? AND owner_scope=? AND actor NOT IN (SELECT actor FROM deleted)";
        Ok(self.db.query_row(sql, params![id, auth.owner_scope], |r| {
            use rusqlite::Error::InvalidQuery;
            Ok(Effect {
                attempt: Attempt {
                    effect_id: id.into(),
                    home_epoch: r.get(0)?,
                    attempt_generation: r.get(1)?,
                },
                class: match r.get::<_, i64>(2)? {
                    1 => EffectClass::Idempotent,
                    2 => EffectClass::Authoritative,
                    3 => EffectClass::Unverifiable,
                    _ => return Err(InvalidQuery),
                },
                execution: match r.get::<_, String>(3)?.as_str() {
                    "Prepared" => ExecutionState::Prepared,
                    "Running" => ExecutionState::Running,
                    "Stopped" => ExecutionState::Stopped,
                    "WorkerLost" => ExecutionState::WorkerLost,
                    "Abandoned" => ExecutionState::Abandoned,
                    _ => return Err(InvalidQuery),
                },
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
            })
        })?)
    }

    /// Compare and advance the generation observed by the scheduler.
    pub fn start_attempt(&mut self, previous: &Attempt) -> Result<Attempt> {
        let tx = self.immediate()?;
        fence(&tx, previous)?;
        let generation = tx.query_row(
            "UPDATE effects SET execution='Running',
            attempt_generation=attempt_generation+1 WHERE effect_id=? AND may_have_sent=0
            AND execution IN ('Prepared','WorkerLost') RETURNING attempt_generation",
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
                "UPDATE effects SET may_have_sent=1,outcome='Unknown'
            WHERE effect_id=? AND execution='Running' AND may_have_sent=0",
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
                "UPDATE effects SET execution='Prepared',outcome='NotApplied',may_have_sent=0
            WHERE effect_id=? AND execution='WorkerLost' AND may_have_sent AND class IN (1,2)",
                [&attempt.effect_id]
            )? == 1,
            "not eligible for reconciliation"
        );
        tx.commit()?;
        Ok(())
    }

    pub fn complete(
        &mut self,
        attempt: &Attempt,
        outcome: EffectOutcome,
        charge: i64,
    ) -> Result<()> {
        self.settle(attempt, outcome, charge, false)
    }

    pub fn reconcile_receipt(
        &mut self,
        attempt: &Attempt,
        outcome: EffectOutcome,
        charge: i64,
    ) -> Result<()> {
        self.settle(attempt, outcome, charge, true)
    }

    fn settle(
        &mut self,
        attempt: &Attempt,
        outcome: EffectOutcome,
        charge: i64,
        reconciled: bool,
    ) -> Result<()> {
        let value = match outcome {
            EffectOutcome::Applied => "Applied",
            EffectOutcome::NotApplied => "NotApplied",
            EffectOutcome::PartiallyApplied => "PartiallyApplied",
            _ => anyhow::bail!("inconclusive receipt"),
        };
        let tx = self.immediate()?;
        fence(&tx, attempt)?;
        let sql = "UPDATE effects SET execution='Stopped',outcome=?1,charged=?2
            WHERE effect_id=?3 AND may_have_sent AND ?2 BETWEEN 0 AND cost
            AND ((NOT ?4 AND execution='Running') OR (?4 AND execution='WorkerLost' AND class IN (1,2)))
            RETURNING cost,day";
        let (cost, day): (i64, i64) = tx.query_row(
            sql,
            params![value, charge, attempt.effect_id, reconciled],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        ensure!(
            tx.execute(
                "UPDATE budget SET reserved=reserved-?,settled=settled+? WHERE day=?",
                params![cost, charge, day]
            )? == 1,
            "missing reservation"
        );
        #[cfg(test)]
        super::tests::crash_at("before-receipt");
        tx.commit()?;
        #[cfg(test)]
        super::tests::crash_at("after-receipt");
        Ok(())
    }
}
