//! The times and the preset of a plan, which stand in its binding.
use super::*;
pub(super) use cron::plan::{Runs, digest_of};
use cron::plan::{Said, interval};

/// The plan as stored and the binding with what the plan does not hold.
pub(super) fn stored(plan: &AutomationPlan, digest: String) -> Result<(Vec<u8>, String)> {
    let mut plan = plan.clone();
    let said = Said {
        cron: plan.cron.take(),
        timezone: plan.timezone.take(),
        preset: plan.preset.take(),
        uncounted: (plan.every_ms > 0).then_some(true),
        approved: None,
    };
    Ok((serde_json::to_vec(&plan)?, said.binding(&digest)?))
}

/// The plan as it was staged.
pub(in crate::join) fn plan(bytes: &[u8], binding: &str) -> Result<AutomationPlan> {
    let mut plan: AutomationPlan = serde_json::from_slice(bytes)?;
    let said = Said::of(binding)?;
    plan.cron = said.cron;
    plan.timezone = said.timezone;
    plan.preset = said.preset;
    Ok(plan)
}

/// Looks at years of slots: before a write, never inside one.
pub(super) fn check(plan: &AutomationPlan) -> Result<()> {
    runs(plan)?;
    interval(plan.every_ms)?;
    match (&plan.cron, &plan.timezone) {
        (None, None) => Ok(()),
        (Some(expr), Some(zone)) if plan.every_ms == 0 => Ok(cron::check(expr, zone)?),
        _ => bail!("invalid plan"),
    }
}

/// How often it starts by itself on one day at most. Its approval says so.
pub(super) fn a_day(plan: &AutomationPlan, binding: &str) -> Option<u64> {
    Said::of(binding).ok()?.a_day(plan.every_ms)
}

/// The binding as a person approves it, with the model and the effort that
/// the approval shows.
pub(super) fn approve(plan: &AutomationPlan, binding: &str) -> Result<String> {
    let mut said = Said::of(binding)?;
    if said != Said::default() {
        said.approved = Some(runs(plan)?);
    }
    Ok(said.binding(digest_of(binding))?)
}

/// Why an approval does not cover what the plan would do now.
pub(super) fn outdated(plan: &AutomationPlan, binding: &str) -> Result<Option<String>> {
    Ok(Said::of(binding)?.outdated(runs(plan).ok().as_ref()))
}

/// The release before this one shows a plan without what stands behind its
/// digest, and can approve it. What the person saw was not this plan, so it
/// waits for a Resume here. The same for a cron plan that a Resume there left
/// without a next time.
pub(super) fn stop_unseen(tx: &Transaction<'_>) -> Result<()> {
    tx.execute(
        "UPDATE automations SET state='paused',due=NULL,challenge=NULL,revision=revision+1
         WHERE state='active' AND instr(binding,' {')>0
         AND (instr(binding,'\"approved\":')=0 OR due IS NULL AND instr(binding,' {\"cron\"')>0)",
        [],
    )?;
    Ok(())
}

/// The model and the effort of the preset. It is asked again at each start: a
/// preset can be retired after the approval.
pub(super) fn runs(plan: &AutomationPlan) -> Result<Runs> {
    let (model, effort) = match &plan.preset {
        Some(id) => control::create::preset_of("codex", id)?,
        None => (None, None),
    };
    Ok(Runs { model, effort })
}

/// The first time after an approval or a Resume. One calculation in memory.
pub(super) fn first(every: u64, binding: &str, now: u64) -> Result<Option<u64>> {
    Ok(Said::of(binding)?.first(every, now)?)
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
        let said = Said::of(&self.binding).ok()?;
        said.step(self.at, self.every, self.window, now)
    }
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
