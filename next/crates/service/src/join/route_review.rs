//! Policy-selected review starts. The worker's initial options are written
//! with the child receipt. Neither a retry nor continuation selects again.
use super::*;
use crate::preferences::{CallDefaults, Candidate, Review};
use rusqlite::Transaction;
#[derive(Clone, Copy)]
pub(crate) struct Preset {
    id: &'static str,
    model: &'static str,
    key: &'static str,
    effort: &'static str,
}
const MEDIUM: Preset = Preset {
    id: "astra-6-3-medium",
    model: "gpt-6.3-astra",
    key: "reasoning_effort",
    effort: "medium",
};
const LOW: Preset = Preset {
    id: "astra-6-3-low",
    effort: "low",
    ..MEDIUM
};
const NEON: Preset = Preset {
    id: "gemini-neon-high",
    model: "gemini-4-neon",
    key: "thought_level",
    effort: "high",
};
const HELIUM: Preset = Preset {
    id: "gemini-helium-high",
    model: "gemini-helium",
    ..NEON
};
const LUNA: Preset = Preset {
    id: "luna-6-low",
    model: "gpt-6-luna",
    ..LOW
};
const NEON_LOW: Preset = Preset {
    id: "gemini-neon-low",
    effort: "low",
    ..NEON
};
const HELIUM_LOW: Preset = Preset {
    id: "gemini-helium-low",
    effort: "low",
    ..HELIUM
};
fn presets(provider: &str) -> &'static [Preset] {
    match provider {
        "codex" => &[MEDIUM, LOW, LUNA],
        "antigravity" => &[NEON, HELIUM, NEON_LOW, HELIUM_LOW],
        _ => &[],
    }
}
fn named(provider: &str, id: &str) -> Option<Preset> {
    presets(provider).iter().copied().find(|p| p.id == id)
}
pub(crate) fn valid(s: &CallDefaults) -> bool {
    [
        ("codex", &s.codex_preset),
        ("antigravity", &s.antigravity_preset),
    ]
    .into_iter()
    .all(|(provider, id)| {
        id.as_ref().is_none_or(|id| {
            named(provider, id).is_some() && s.targets.iter().any(|t| t == provider)
        })
    })
}
fn choice(c: &Candidate) -> Option<Preset> {
    presets(&c.provider).iter().copied().find(|p| {
        (c.family == "default" || c.family == p.model)
            && (c.effort == "default" || c.effort == p.effort)
    })
}
pub(super) fn candidate(c: &Candidate) -> bool {
    choice(c).is_some()
}
fn selected(c: &Candidate, s: Option<&CallDefaults>) -> Option<Preset> {
    let pin = s.and_then(|s| {
        if c.provider == "codex" {
            s.codex_preset.as_ref()
        } else {
            s.antigravity_preset.as_ref()
        }
    });
    if let Some(id) = pin {
        return named(&c.provider, id);
    }
    choice(c)
}
pub(crate) fn catalog(review: &Review, providers: &[String]) -> Value {
    let mut table = BTreeMap::new();
    let mut choices = BTreeMap::new();
    for provider in providers {
        let rows = |tier: &[Candidate]| {
            tier.iter()
                .filter(|c| c.provider == *provider)
                .filter_map(choice)
                .map(|p| json!({"family":p.model,"efforts":[p.effort]}))
                .collect::<Vec<_>>()
        };
        table.insert(
            provider,
            json!({"routine":{"auto":rows(&review.tiers.routine)},
            "high":{"auto":rows(&review.tiers.high)}}),
        );
        choices.insert(provider,presets(provider).iter().map(|p|json!({
            "id":p.id,"name":format!("{} · {}",p.model,p.effort),"detail":p.id,"is_default":p.id == MEDIUM.id || p.id == NEON_LOW.id,
            "values":{"model":p.model,(p.key):p.effort}
        })).collect::<Vec<_>>());
    }
    json!({"presets":choices,"review_routing":{"providers":table,"evidence":"Matrix Skills","costs":{}}})
}

#[derive(Clone)]
pub(super) struct Selection {
    owner: String,
    caller: String,
    defaults: u64,
    skills: u64,
    preset: Preset,
}
impl Selection {
    pub(super) fn check(&self, tx: &Transaction<'_>) -> Result<()> {
        ensure!(
            agent_defaults::read(tx, &self.owner, &self.caller)?.revision == self.defaults
                && skills::read(tx, &self.owner)?.0 == self.skills,
            "review routing changed"
        );
        Ok(())
    }
    pub(super) fn apply(&self, options: &mut serde_json::Map<String, Value>) {
        options.insert("model".into(), json!(self.preset.model));
        options.insert(self.preset.key.into(), json!(self.preset.effort));
    }
}
#[derive(Debug)]
pub(crate) struct ReviewPresetDenied(pub &'static str);
impl std::fmt::Display for ReviewPresetDenied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("preset outside review tier")
    }
}
impl std::error::Error for ReviewPresetDenied {}

fn choose<'a>(
    review: &'a Review,
    s: Option<&CallDefaults>,
    q: &CallStart,
    caller: &str,
    available: impl Fn(&str) -> bool,
) -> Result<(&'a str, Preset)> {
    let tier = match q.risk.as_deref().unwrap_or("routine") {
        "routine" => &review.tiers.routine,
        "high" if q.reason.as_ref().is_some_and(|r| !r.trim().is_empty()) => &review.tiers.high,
        _ => bail!("review risk or reason required"),
    };
    let auto = q.provider == "auto";
    ensure!(
        !auto || q.account.is_none(),
        "automatic review cannot name an account"
    );
    let mut candidates = tier
        .iter()
        .filter(|c| {
            (auto || q.provider == c.provider)
                && (!auto
                    || c.provider != "antigravity"
                    || s.is_some_and(|s| {
                        s.preferred == "antigravity" || s.antigravity_preset.is_some()
                    }))
                && available(&c.provider)
                && s.is_none_or(|v| v.enabled && v.targets.contains(&c.provider))
        })
        .collect::<Vec<_>>();
    if auto {
        candidates.sort_by_key(|c| {
            (
                !s.is_some_and(|v| v.preferred == c.provider),
                review.avoid_same_family && c.provider == caller,
            )
        });
    }
    let first = candidates.first().context("no authorized reviewer")?;
    let preset = selected(first, s).context("preset unavailable")?;
    ensure!(
        q.preset.as_ref().is_none_or(|p| p == preset.id),
        ReviewPresetDenied(preset.id)
    );
    Ok((&first.provider, preset))
}
pub(super) fn select(
    root: &Joined,
    reg: &Registration,
    q: &mut CallStart,
) -> Result<Option<Selection>> {
    if !root.review_routing || q.purpose != CallPurpose::Review {
        ensure!(
            q.provider != "auto" && q.preset.is_none() && q.reason.is_none() && q.risk.is_none(),
            "routing unavailable"
        );
        return Ok(None);
    }
    let Principal::Person(owner) = &reg.owner else {
        bail!("person required")
    };
    root.db.read_with(|tx| {
        let defaults = agent_defaults::read(tx, owner, &reg.provider)?;
        let (revision, config) = skills::read(tx, owner)?;
        let (target, preset) = choose(
            &config.review,
            defaults.settings.as_ref(),
            q,
            &reg.provider,
            |p| {
                !root.person_only_account(p)
                    && root.members.values().any(|(provider, _)| provider == p)
            },
        )?;
        q.provider = target.to_owned();
        Ok(Some(Selection {
            owner: owner.clone(),
            caller: reg.provider.clone(),
            defaults: defaults.revision,
            skills: revision,
            preset,
        }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tier_and_owner_choices_control_the_worker_and_stale_routes_are_refused() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let tx = db.transaction()?;
        skills::install(&tx)?;
        agent_defaults::install(&tx)?;
        let mut r = skills::read(&tx, "person")?.1.review;
        let mut q: CallStart = serde_json::from_value(
            json!({"provider":"auto","title":"review","purpose":"review","text":"check"}),
        )?;
        r.tiers.routine[0].effort = "low".into();
        let pick = |q: &CallStart, s: Option<&CallDefaults>| -> Result<Preset> {
            Ok(choose(&r, s, q, "codex", |_| true)?.1)
        };
        assert_eq!(pick(&q, None)?.id, LOW.id);
        assert!(choose(&r, None, &q, "codex", |p| p == "antigravity").is_err());
        q.risk = Some("high".into());
        assert!(pick(&q, None).is_err());
        q.reason = Some("account state".into());
        assert_eq!(pick(&q, None)?.id, MEDIUM.id);
        q.preset = Some("astra-6-3-max".into());
        let denial = pick(&q, None).err().context("wrong model admitted")?;
        assert_eq!(
            denial.downcast_ref::<ReviewPresetDenied>().unwrap().0,
            MEDIUM.id
        );
        q.preset = None;
        let mut policy = agent_defaults::read(&tx, "person", "codex")?;
        policy.settings = Some(CallDefaults {
            enabled: true,
            targets: vec!["antigravity".into()],
            preferred: "antigravity".into(),
            concurrent: 1,
            per_turn: 4,
            codex_preset: None,
            antigravity_preset: Some(HELIUM.id.into()),
        });
        let picked = pick(&q, policy.settings.as_ref())?;
        assert_eq!(picked.id, HELIUM.id);
        let selected = Selection {
            owner: "person".into(),
            caller: "codex".into(),
            defaults: 0,
            skills: 0,
            preset: picked,
        };
        selected.check(&tx)?;
        let mut map = serde_json::Map::new();
        selected.apply(&mut map);
        assert_eq!(map["model"], "gemini-helium");
        assert_eq!(map["thought_level"], "high");
        agent_defaults::change(&tx, "person", policy, 1, &["codex", "antigravity"], true)?
            .map_err(|why| anyhow::anyhow!("{why:?}"))?;
        assert!(selected.check(&tx).is_err());
        Ok(())
    }
}
