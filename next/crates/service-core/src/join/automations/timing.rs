//! What a plan says beside its stored form: a cron expression with its zone,
//! and a preset. They stand behind the digest in `binding`: the release before
//! this one reads the plan as it always did, finds another binding than its
//! own and never starts the run.
use super::*;
use cron::Cron;

#[derive(Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Said {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cron: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    timezone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preset: Option<String>,
    /// An interval that was staged with the limits of the old Matrix: five
    /// minutes or more, and no count a day. One without it was approved with
    /// at most 24 runs a day and keeps them until it is approved again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    uncounted: Option<bool>,
}

impl Said {
    fn cron(&self) -> Result<Option<Cron>> {
        Ok(match (&self.cron, &self.timezone) {
            (Some(expr), Some(zone)) => Some(Cron::parse(expr, zone)?),
            _ => None,
        })
    }
}

/// What the binding says beside its digest.
fn said(binding: &str) -> Result<Said> {
    Ok(match binding.split_once(' ') {
        Some((_, said)) => serde_json::from_str(said)?,
        None => Said::default(),
    })
}

/// The plan as stored and the binding with what the plan does not hold.
pub(super) fn stored(plan: &AutomationPlan, digest: String) -> Result<(Vec<u8>, String)> {
    let mut plan = plan.clone();
    let said = Said {
        cron: plan.cron.take(),
        timezone: plan.timezone.take(),
        preset: plan.preset.take(),
        uncounted: (plan.every_ms > 0).then_some(true),
    };
    let binding = if said == Said::default() {
        digest
    } else {
        format!("{digest} {}", serde_json::to_string(&said)?)
    };
    Ok((serde_json::to_vec(&plan)?, binding))
}

/// The plan as it was staged.
pub(in crate::join) fn plan(bytes: &[u8], binding: &str) -> Result<AutomationPlan> {
    let mut plan: AutomationPlan = serde_json::from_slice(bytes)?;
    let said = said(binding)?;
    plan.cron = said.cron;
    plan.timezone = said.timezone;
    plan.preset = said.preset;
    Ok(plan)
}

/// What the plan depends on, without what it says itself.
pub(super) fn digest_of(binding: &str) -> &str {
    binding
        .split_once(' ')
        .map_or(binding, |(digest, _)| digest)
}

/// `automations.min_interval` of the old Matrix, for plans from now on.
const LEAST_MS: u64 = 300_000;

/// Looks at years of slots: before a write, never inside one.
pub(super) fn check(plan: &AutomationPlan) -> Result<()> {
    runs(plan)?;
    if (1..LEAST_MS).contains(&plan.every_ms) {
        return Err(cron::Refusal::TooOften.into());
    }
    match (&plan.cron, &plan.timezone) {
        (None, None) => Ok(()),
        (Some(expr), Some(zone)) if plan.every_ms == 0 => Ok(cron::check(expr, zone)?),
        _ => bail!("invalid plan"),
    }
}

const DAY: u64 = 86_400_000;

/// How often it starts by itself on one day at most. Its approval says so.
pub(super) fn a_day(plan: &AutomationPlan, binding: &str) -> Option<u64> {
    match (&plan.cron, &plan.timezone) {
        (Some(expr), Some(zone)) => Some(Cron::parse(expr, zone).ok()?.a_day()),
        _ if plan.every_ms == 0 => None,
        _ => {
            let most = DAY.div_ceil(plan.every_ms);
            let uncounted = said(binding).ok()?.uncounted == Some(true);
            Some(if uncounted { most } else { most.min(24) })
        }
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

/// The model and the effort of the preset. It is asked again at each start: a
/// preset can be retired after the approval.
pub(super) fn runs(plan: &AutomationPlan) -> Result<(Option<String>, Option<String>)> {
    match &plan.preset {
        Some(id) => control::create::preset_of("codex", id),
        None => Ok((None, None)),
    }
}

/// The first time after an approval or a Resume. One calculation in memory.
pub(super) fn first(every: u64, binding: &str, now: u64) -> Result<Option<u64>> {
    Ok(match said(binding)?.cron()? {
        Some(cron) => cron.next(now),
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
        match said(&self.binding).ok()?.cron().ok()? {
            Some(cron) => cron.step(self.at, self.window, now),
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
