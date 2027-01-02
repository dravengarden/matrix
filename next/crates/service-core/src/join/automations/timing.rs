//! When a plan runs. A cron expression stands behind the digest in `binding`,
//! not in the stored plan: the release before this one reads the plan as it
//! always did, finds another binding than its own and never starts the run.
use super::*;
use cron::Cron;

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Cadence {
    cron: String,
    timezone: String,
}

/// What the binding says beside its digest.
fn cadence(binding: &str) -> Result<Option<Cadence>> {
    let said = binding.split_once(' ').map(|(_, said)| said);
    Ok(said.map(serde_json::from_str).transpose()?)
}

/// The plan as stored and the binding with what the plan does not hold.
pub(super) fn stored(plan: &AutomationPlan, digest: String) -> Result<(Vec<u8>, String)> {
    let mut plan = plan.clone();
    let binding = match (plan.cron.take(), plan.timezone.take()) {
        (Some(cron), Some(timezone)) => {
            let said = serde_json::to_string(&Cadence { cron, timezone })?;
            format!("{digest} {said}")
        }
        _ => digest,
    };
    Ok((serde_json::to_vec(&plan)?, binding))
}

/// The plan as it was staged.
pub(in crate::join) fn plan(bytes: &[u8], binding: &str) -> Result<AutomationPlan> {
    let mut plan: AutomationPlan = serde_json::from_slice(bytes)?;
    if let Some(Cadence { cron, timezone }) = cadence(binding)? {
        (plan.cron, plan.timezone) = (Some(cron), Some(timezone));
    }
    Ok(plan)
}

/// Looks at years of slots: before a write, never inside one.
pub(super) fn check(plan: &AutomationPlan) -> Result<()> {
    match (&plan.cron, &plan.timezone) {
        (None, None) => Ok(()),
        (Some(expr), Some(zone)) if plan.every_ms == 0 => Ok(cron::check(expr, zone)?),
        _ => bail!("invalid plan"),
    }
}

const DAY: u64 = 86_400_000;

/// How often it starts by itself on one day at most. Its approval says so.
pub(super) fn a_day(plan: &AutomationPlan) -> Option<u64> {
    match (&plan.cron, &plan.timezone) {
        (Some(expr), Some(zone)) => Some(Cron::parse(expr, zone).ok()?.a_day()),
        _ if plan.every_ms == 0 => None,
        _ => Some(DAY.div_ceil(plan.every_ms).min(24)),
    }
}

/// The release before this one shows a cron plan without its times, and an
/// approval there leaves it active without a next one. What the person saw
/// was not this plan, so it waits for a Resume, which calculates the time.
pub(super) fn stop_timeless(tx: &Transaction<'_>) -> Result<()> {
    tx.execute(
        "UPDATE automations SET state='paused',challenge=NULL,revision=revision+1
         WHERE state='active' AND due IS NULL AND instr(binding,' {\"cron\"')>0",
        [],
    )?;
    Ok(())
}

/// The first time after an approval or a Resume. One calculation in memory.
pub(super) fn first(every: u64, binding: &str, now: u64) -> Result<Option<u64>> {
    Ok(match cadence(binding)? {
        Some(said) => Cron::parse(&said.cron, &said.timezone)?.next(now),
        None => (every > 0).then_some(now + every),
    })
}

/// A plan whose time has come.
pub(super) struct Due {
    pub(super) owner: String,
    pub(super) id: String,
    at: u64,
    every: u64,
    window: u64,
    binding: String,
}

impl Due {
    /// What follows, or none if the row makes no sense.
    pub(super) fn step(&self, now: u64) -> Option<cron::Step> {
        match cadence(&self.binding).ok()? {
            Some(said) => {
                let cron = Cron::parse(&said.cron, &said.timezone).ok()?;
                cron.step(self.at, self.window, now)
            }
            None => advance(self.at, self.every, self.window, now),
        }
    }
}

// Consume the whole backlog, retaining at most its newest slot. The old
// scheduler treats a dispatch up to a minute late as on time even for skip.
fn advance(due: u64, every: u64, window: u64, now: u64) -> Option<cron::Step> {
    if due > now || every == 0 {
        return None;
    }
    let latest = now - (now - due) % every;
    Some(cron::Step {
        next: latest.checked_add(every)?,
        run: (now - latest <= window.max(60_000)).then_some(latest),
    })
}

/// At most 32 at a time; the rest follows at the next look.
pub(super) fn due(tx: &Transaction<'_>, account: &str, now: u64) -> Result<Vec<Due>> {
    let mut stmt = tx.prepare(
        "SELECT owner,id,due,every_ms,window_ms,binding FROM automations
         WHERE account=? AND state='active' AND due<=? ORDER BY due LIMIT 32",
    )?;
    Ok(stmt
        .query_map((account, now), |r| {
            Ok(Due {
                owner: r.get(0)?,
                id: r.get(1)?,
                at: r.get(2)?,
                every: r.get(3)?,
                window: r.get(4)?,
                binding: r.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

impl Due {
    /// Whether the row still is the one that was calculated. A pause or a new
    /// plan in between makes the next look calculate again.
    pub(super) fn moved(&self, tx: &Transaction<'_>, next: u64) -> Result<bool> {
        Ok(tx.execute(
            "UPDATE automations SET due=?1 WHERE owner=?2 AND id=?3 AND state='active'
             AND due=?4 AND every_ms=?5 AND window_ms=?6 AND binding=?7",
            (
                next,
                &self.owner,
                &self.id,
                self.at,
                self.every,
                self.window,
                &self.binding,
            ),
        )? == 1)
    }
}
