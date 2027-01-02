//! What a plan says beside its stored form: its times, its limit and its
//! preset. They stand behind the digest in `binding`: a release that does not
//! know them reads the plan as it always did, finds another binding than its
//! own and never starts the run.
use crate::{Cron, GRACE_MS, Refusal, SHORTEST_MS, Step};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Said {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    /// An interval that was staged with the limits of the old Matrix: five
    /// minutes or more, and no count a day. One without it was approved with
    /// at most 24 runs a day and keeps them until it is approved again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uncounted: Option<bool>,
    /// Written by the approval, never by staging. A release that does not
    /// know this part approves without it, and then the plan does not start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved: Option<Runs>,
}

/// The model and the effort of a preset.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Runs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

impl std::fmt::Display for Runs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.model.as_deref().unwrap_or("the usual model"))?;
        match &self.effort {
            Some(effort) => write!(f, ", {effort} effort"),
            None => Ok(()),
        }
    }
}

const DAY: u64 = 86_400_000;

/// What the plan depends on, without what it says itself.
#[must_use]
pub fn digest_of(binding: &str) -> &str {
    binding
        .split_once(' ')
        .map_or(binding, |(digest, _)| digest)
}

/// Whether an interval is as long as the old Matrix asked. None is no interval.
pub const fn interval(every: u64) -> Result<(), Refusal> {
    if every > 0 && every < SHORTEST_MS.unsigned_abs() {
        return Err(Refusal::TooOften);
    }
    Ok(())
}

/// A number with `s`, `m`, `h` or `d`, in milliseconds.
#[must_use]
pub fn duration(s: &str) -> Option<u64> {
    let (n, unit) = s.split_at_checked(s.len().checked_sub(1)?)?;
    if !n.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    n.parse::<u64>().ok()?.checked_mul(match unit {
        "s" => 1000,
        "m" => 60000,
        "h" => 3600000,
        "d" => 86400000,
        _ => return None,
    })
}

/// Two things of an old plan that no run ever had: the old Matrix refused
/// them with these codes, or its Machine did at every start.
pub fn unused(args: &Value) -> Result<(), (String, String)> {
    let file = args["files"]["automation.jsonc"].as_str();
    let file = file.and_then(|text| serde_json::from_str::<Value>(text).ok());
    let spec = file.as_ref().unwrap_or(&args["spec"]);
    let scopes = &spec["agent"]["cowboy_read_scopes"];
    for (asked, code, why) in [
        (
            !scopes.is_null() && *scopes != json!([]),
            "incompatible_mcp_scopes",
            "A run has no Matrix tools, so it can read nothing of Matrix. Leave cowboy_read_scopes out.",
        ),
        (
            !spec["preflight"].is_null(),
            "preflight_runtime_not_pinned",
            "No script runs before a run here, and none did in the old Matrix. Leave preflight out.",
        ),
    ] {
        if asked {
            return Err((code.into(), why.into()));
        }
    }
    Ok(())
}

impl Said {
    /// What the binding says beside its digest.
    pub fn of(binding: &str) -> serde_json::Result<Self> {
        match binding.split_once(' ') {
            Some((_, said)) => serde_json::from_str(said),
            None => Ok(Self::default()),
        }
    }

    pub fn binding(&self, digest: &str) -> serde_json::Result<String> {
        Ok(if *self == Self::default() {
            digest.into()
        } else {
            format!("{digest} {}", serde_json::to_string(self)?)
        })
    }

    fn cron(&self) -> Result<Option<Cron>, Refusal> {
        match (&self.cron, &self.timezone) {
            (Some(expr), Some(zone)) => Cron::parse(expr, zone).map(Some),
            _ => Ok(None),
        }
    }

    /// How often it starts by itself on one day at most.
    #[must_use]
    pub fn a_day(&self, every: u64) -> Option<u64> {
        if let Some(cron) = self.cron().ok()? {
            return Some(cron.a_day());
        }
        let most = DAY.div_ceil((every > 0).then_some(every)?);
        Some(if self.uncounted == Some(true) {
            most
        } else {
            most.min(24)
        })
    }

    /// The first time after an approval or a Resume.
    pub fn first(&self, every: u64, now: u64) -> Result<Option<u64>, Refusal> {
        Ok(match self.cron()? {
            Some(cron) => cron.next(now),
            None => (every > 0).then_some(now + every),
        })
    }

    /// What follows a due time, or none if the row makes no sense.
    #[must_use]
    pub fn step(&self, due: u64, every: u64, window: u64, now: u64) -> Option<Step> {
        match self.cron().ok()? {
            Some(cron) => cron.step(due, window, now),
            None => advance(due, every, window, now),
        }
    }

    /// Why an approval does not cover what the plan would do now. None in
    /// `now` is a preset that can no longer be used.
    #[must_use]
    pub fn outdated(&self, now: Option<&Runs>) -> Option<String> {
        if *self == Self::default() {
            return None;
        }
        let Some(approved) = &self.approved else {
            let mut why = String::from(
                "An older version approved it, which did not show everything that this plan says.",
            );
            if let (Some(_), Some(now)) = (&self.preset, now) {
                why += &format!(" It runs with {now}.");
            }
            return Some(why);
        };
        let preset = self.preset.as_deref().unwrap_or("none");
        match now {
            Some(now) if now == approved => None,
            Some(now) => Some(format!(
                "Its preset {preset} now means {now}. It was approved with {approved}."
            )),
            None => Some(format!(
                "Its preset {preset} can no longer be used. It was approved with {approved}."
            )),
        }
    }
}

// Consume the whole backlog, retaining at most its newest slot. The old
// scheduler treats a dispatch up to a minute late as on time even for skip.
fn advance(due: u64, every: u64, window: u64, now: u64) -> Option<Step> {
    if due > now || every == 0 {
        return None;
    }
    let latest = now - (now - due) % every;
    Some(Step {
        next: latest.checked_add(every)?,
        run: (now - latest <= window.max(GRACE_MS)).then_some(latest),
    })
}

#[test]
fn an_interval_is_five_minutes_or_none() {
    assert!(interval(0).is_ok() && interval(300_000).is_ok());
    assert!(interval(1).is_err() && interval(299_999).is_err());
}
