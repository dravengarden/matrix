//! The caller supplies no raw model or effort. Only a preset chosen in the
//! person's settings can override the allowed child defaults.
use super::*;
use crate::preferences::{SessionPolicy, SessionRules};
use rusqlite::Transaction;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Preset {
    pub(super) id: &'static str,
    pub(super) model: &'static str,
    pub(super) key: &'static str,
    pub(super) effort: &'static str,
}
pub(super) const MEDIUM: Preset = Preset {
    id: "astra-6-3-medium",
    model: "gpt-6.3-astra",
    key: "reasoning_effort",
    effort: "medium",
};
pub(super) const LOW: Preset = Preset {
    id: "astra-6-3-low",
    effort: "low",
    ..MEDIUM
};
pub(super) const NEON: Preset = Preset {
    id: "gemini-neon-high",
    model: "gemini-4-neon",
    key: "thought_level",
    effort: "high",
};
pub(super) const NEON_XHIGH: Preset = Preset {
    id: "gemini-neon-xhigh",
    effort: "xhigh",
    ..NEON
};
pub(super) const HELIUM: Preset = Preset {
    id: "gemini-helium-high",
    model: "gemini-helium",
    ..NEON
};
pub(super) const LUNA: Preset = Preset {
    id: "luna-6-low",
    model: "gpt-6-luna",
    ..LOW
};
pub(super) const NEON_LOW: Preset = Preset {
    id: "gemini-neon-low",
    effort: "low",
    ..NEON
};
pub(super) const HELIUM_LOW: Preset = Preset {
    id: "gemini-helium-low",
    effort: "low",
    ..HELIUM
};
/// As in the first Matrix. Fable and the maximum are never offered to agents.
pub(super) const OPUS: Preset = Preset {
    id: "opus-default",
    model: "opus",
    key: "reasoning_effort",
    effort: "default",
};
pub(super) const OPUS_HIGH: Preset = Preset {
    id: "opus-high",
    effort: "high",
    ..OPUS
};
pub(super) fn presets(provider: &str) -> &'static [Preset] {
    match provider {
        "codex" => &[MEDIUM, LOW, LUNA],
        "antigravity" => &[NEON, NEON_XHIGH, HELIUM, NEON_LOW, HELIUM_LOW],
        "claude-code" => &[OPUS, OPUS_HIGH],
        _ => &[],
    }
}
/// Only the owner can allow these, once and for one call. No setting has them.
const RESTRICTED: &[Preset] = &[
    Preset {
        id: "astra-6-3-xhigh",
        effort: "xhigh",
        ..MEDIUM
    },
    Preset {
        id: "astra-6-3-max",
        effort: "max",
        ..MEDIUM
    },
    Preset {
        id: "astra-6-3-ultra",
        effort: "ultra",
        ..MEDIUM
    },
];
pub(super) fn restricted(provider: &str, id: &str) -> Option<Preset> {
    let all = RESTRICTED.iter().filter(|_| provider == "codex");
    all.copied().find(|p| p.id == id)
}
/// The preset for what a saved agent runs. Without a model and an effort the
/// defaults of the calls count.
pub(super) fn of_agent(
    provider: &str,
    model: Option<&str>,
    effort: Option<&str>,
) -> Option<Preset> {
    let others = RESTRICTED.iter().filter(|_| provider == "codex");
    presets(provider)
        .iter()
        .chain(others)
        .copied()
        .find(|p| model.is_none_or(|m| m == p.model) && effort.is_none_or(|e| e == p.effort))
}
pub(super) fn named(provider: &str, id: &str) -> Option<Preset> {
    presets(provider).iter().copied().find(|p| p.id == id)
}

impl Preset {
    pub(super) fn restricted(self) -> bool {
        RESTRICTED.contains(&self)
    }
    fn kind(self) -> ProviderKind {
        match self.key {
            "reasoning_effort" if self.model == OPUS.model => ProviderKind::Claude,
            "reasoning_effort" => ProviderKind::Codex,
            _ => ProviderKind::Antigravity,
        }
    }
    pub(super) fn apply(self, map: &mut serde_json::Map<String, Value>) {
        map.insert("model".into(), json!(self.model));
        map.insert(self.key.into(), json!(self.effort));
    }
}

pub(super) fn apply(
    preset: Option<Preset>,
    enabled: bool,
    provider: Option<ProviderKind>,
    initial: &mut serde_json::Map<String, Value>,
) -> Result<()> {
    if let Some(preset) = preset {
        ensure!(
            enabled && provider == Some(preset.kind()),
            "target worker unavailable"
        );
        preset.apply(initial);
    }
    Ok(())
}

fn choice(r: Option<&SessionRules>, target: &str) -> Result<Option<Preset>> {
    let Some(r) = r else { return Ok(None) };
    let id = match target {
        "codex" => r.codex_preset.as_deref(),
        "antigravity" => r.antigravity_preset.as_deref(),
        "claude-code" => r.claude_preset.as_deref(),
        _ => None,
    };
    id.map(|id| {
        named(target, id)
            .or_else(|| restricted(target, id))
            .context("unsupported task preset")
    })
    .transpose()
}

#[derive(Clone, Copy)]
pub(super) struct Policy {
    pub(super) review: Option<Preset>,
    /// What the owner chose for this call: by an answer, or in a saved agent.
    pub(super) named: Option<Preset>,
    pub(super) tiers: bool,
    pub(super) options: bool,
}
impl Policy {
    pub(super) fn resolve(
        self,
        target: &str,
        local: Option<Preset>,
        settings: Option<&crate::preferences::CallDefaults>,
        request: Option<&str>,
    ) -> Result<Option<Preset>> {
        if let Some(preset) = self.named {
            // Only an answer goes beyond the choice for this session.
            ensure!(
                preset.restricted() || local.is_none_or(|p| p == preset),
                calls::PresetDenied
            );
            return Ok(Some(preset));
        }
        let global = settings.and_then(|s| match target {
            "codex" => s.codex_preset.as_deref(),
            "antigravity" => s.antigravity_preset.as_deref(),
            "claude-code" => s.claude_preset.as_deref(),
            _ => None,
        });
        let pin = match local {
            Some(p) => Some(p),
            None => global
                .map(|id| named(target, id).context("unsupported task preset"))
                .transpose()?,
        };
        ensure!(
            self.tiers || pin.is_none() || (self.review.is_some() && local.is_none()),
            calls::PresetDenied
        );
        let chosen = pin.or(self.review).or(match target {
            "codex" if self.options => Some(MEDIUM),
            "antigravity" if self.options => Some(NEON),
            "claude-code" if self.options => Some(OPUS),
            _ => None,
        });
        if request.is_some() && request != chosen.map(|p| p.id) {
            if self.review.is_some()
                && let Some(p) = chosen
            {
                bail!(route_review::ReviewPresetDenied(p.id));
            }
            bail!(calls::PresetDenied);
        }
        Ok(chosen)
    }
    pub(super) fn requested(
        self,
        tx: &Transaction<'_>,
        session: &str,
        owner: &str,
        provider: &str,
        target: &str,
        request: Option<&str>,
    ) -> Result<Option<Preset>> {
        let local = read(tx, session, target)?;
        let defaults = agent_defaults::read(tx, owner, provider)?;
        self.resolve(target, local, defaults.settings.as_ref(), request)
    }
}

impl Joined {
    pub fn task_presets(&self, session: &str) -> Result<String> {
        self.db.read_with(|tx| {
            let reg = Self::registration_in(tx, session)?.context("session")?;
            let Principal::Person(owner) = reg.owner else {
                bail!("person required")
            };
            let mut settings = agent_defaults::effective(tx, &owner, &reg.provider, 1)?;
            session_tools::narrow(tx, session, &reg.provider, &mut settings["calls"])?;
            let calls = &settings["calls"];
            let mut ids = vec![];
            let policy = Policy {
                review: None,
                named: None,
                tiers: self.session_tiers,
                options: self.session_options,
            };
            for target in ["codex", "antigravity", "claude-code"] {
                if calls["enabled"] == true
                    && !self.person_only_account(target)
                    && calls["targets"]
                        .as_array()
                        .is_some_and(|ts| ts.iter().any(|t| t["agent"] == target))
                    && let Some(p) =
                        policy.requested(tx, session, &owner, &reg.provider, target, None)?
                {
                    ids.push(format!("{target} {}", p.id));
                }
            }
            Ok(if ids.is_empty() {
                "none".into()
            } else {
                ids.join(", ")
            })
        })
    }
}

pub(super) fn read(tx: &Transaction<'_>, session: &str, target: &str) -> Result<Option<Preset>> {
    choice(
        session_tools::stored(tx, session)?
            .and_then(|row| row.rules)
            .as_ref(),
        target,
    )
}

pub(super) fn validate(
    before: &SessionPolicy,
    after: &SessionPolicy,
    on: bool,
    recent: bool,
) -> Result<()> {
    for target in ["codex", "antigravity", "claude-code"] {
        let preset = choice(after.rules.as_ref(), target)?;
        if preset.is_some() {
            ensure!(
                after
                    .rules
                    .as_ref()
                    .and_then(|r| r.targets.as_ref())
                    .is_some_and(|ts| ts.iter().any(|t| t == target)),
                "preset needs target"
            );
        }
        if preset != choice(before.rules.as_ref(), target)? {
            ensure!(
                on && preset.is_none_or(|p| !p.restricted()),
                "unsupported task preset"
            );
            ensure!(recent, session_tools::RECENT);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_call_runs_the_default_preset_or_the_chosen_one() -> Result<()> {
        let mut initial = serde_json::Map::new();
        models::complete(&mut initial, None);
        let worker = Some(ProviderKind::Antigravity);
        let policy = Policy {
            review: None,
            named: None,
            tiers: true,
            options: true,
        };
        apply(
            policy.resolve("antigravity", None, None, None)?,
            true,
            worker,
            &mut initial,
        )?;
        assert_eq!(initial["model"], "gemini-4-neon");
        assert_eq!(initial["thought_level"], "high");
        apply(Some(HELIUM_LOW), true, worker, &mut initial)?;
        assert_eq!(initial["model"], "gemini-helium");
        assert!(apply(Some(LUNA), true, worker, &mut initial).is_err());
        assert!(apply(Some(HELIUM_LOW), false, worker, &mut initial).is_err());
        assert!(
            apply(
                Some(HELIUM_LOW),
                true,
                Some(ProviderKind::Claude),
                &mut initial
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn a_choice_of_the_session_wins_over_that_of_the_owner() {
        let all = [None, Some(MEDIUM), Some(LUNA)];
        for review in [None, Some(MEDIUM)] {
            let policy = Policy {
                review,
                named: None,
                tiers: true,
                options: true,
            };
            for global in all {
                let settings = crate::preferences::CallDefaults {
                    codex_preset: global.map(|preset| preset.id.into()),
                    antigravity_preset: None,
                    claude_preset: None,
                    enabled: true,
                    targets: vec!["codex".into()],
                    preferred: "auto".into(),
                    concurrent: 1,
                    per_turn: 4,
                };
                for local in all {
                    let chosen = local.or(global).unwrap_or(MEDIUM);
                    let pick = |asked| {
                        let preset = policy.resolve("codex", local, Some(&settings), asked);
                        preset.ok().flatten().map(|preset| preset.id)
                    };
                    assert_eq!(pick(None), Some(chosen.id));
                    for asked in [MEDIUM, LUNA] {
                        let expected = (asked.id == chosen.id).then_some(chosen.id);
                        assert_eq!(pick(Some(asked.id)), expected);
                    }
                }
            }
        }
    }

    #[test]
    fn explicit_tasks_recheck_owner_and_session_choices_together() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let tx = db.transaction()?;
        agent_defaults::install(&tx)?;
        let policy = Policy {
            review: None,
            named: None,
            tiers: true,
            options: true,
        };
        let pick = |name: &str| policy.requested(&tx, "n-a", "owner", "codex", "codex", Some(name));
        let medium = "astra-6-3-medium";
        let low = "astra-6-3-low";
        assert!(pick(low).is_err());
        let mut row = agent_defaults::read(&tx, "owner", "codex")?;
        row.settings = Some(crate::preferences::CallDefaults {
            codex_preset: Some(low.into()),
            antigravity_preset: None,
            claude_preset: None,
            enabled: true,
            targets: vec!["codex".into()],
            preferred: "auto".into(),
            concurrent: 1,
            per_turn: 4,
        });
        assert!(
            agent_defaults::change(&tx, &Default::default(), "owner", row, 2, &["codex"], true)?
                .is_ok()
        );
        assert!(matches!(pick(low)?, Some(LOW)));
        assert!(pick(medium).is_err());
        assert!(matches!(
            policy.requested(&tx, "n-a", "owner", "codex", "codex", None)?,
            Some(LOW)
        ));
        // A session choice overrides the global default. A request
        // made under the old choice must fail at commit.
        let rules = json!({"targets":["codex"],"codex_preset":medium});
        let saved = json!({"session":"n-a","provider":"codex","revision":1,"base":1,"rules":rules});
        tx.execute(
            "INSERT INTO service_session_tools VALUES('n-a',?)",
            [saved.to_string()],
        )?;
        assert!(pick(low).is_err());
        assert!(matches!(pick(medium)?, Some(MEDIUM)));
        assert!(matches!(
            policy.requested(&tx, "n-a", "owner", "codex", "codex", None)?,
            Some(MEDIUM)
        ));
        Ok(())
    }

    #[test]
    fn only_person_selected_provider_presets_and_fresh_resets() -> Result<()> {
        let before: SessionPolicy = serde_json::from_value(
            json!({"session":"n-x","provider":"codex","revision":0,"base":0}),
        )?;
        for (provider, preset, model) in [
            ("codex", "luna-6-low", "gpt-6-luna"),
            ("codex", "astra-6-3-low", "gpt-6.3-astra"),
            ("codex", "astra-6-3-medium", "gpt-6.3-astra"),
            ("antigravity", "gemini-neon-high", "gemini-4-neon"),
            ("antigravity", "gemini-neon-xhigh", "gemini-4-neon"),
            ("antigravity", "gemini-helium-high", "gemini-helium"),
            ("antigravity", "gemini-helium-low", "gemini-helium"),
            ("antigravity", "gemini-neon-low", "gemini-4-neon"),
            ("codex", "astra-6-3-max", ""),
            ("antigravity", "claude-opus-high", ""),
            ("codex", "gemini-neon-high", ""),
        ] {
            let mut after = before.clone();
            after.rules = Some(serde_json::from_value(
                json!({"targets":[provider],(format!("{provider}_preset")):preset}),
            )?);
            assert!(validate(&before, &after, false, true).is_err());
            assert!(validate(&before, &after, true, false).is_err());
            if model.is_empty() {
                assert!(validate(&before, &after, true, true).is_err());
                continue;
            }
            validate(&before, &after, true, true)?;
            assert!(validate(&after, &before, true, false).is_err());
            let mut map = serde_json::Map::new();
            choice(after.rules.as_ref(), provider)?
                .unwrap()
                .apply(&mut map);
            assert_eq!(map["model"], model);
            assert_eq!(map.len(), 2);
            let key = if provider == "codex" {
                "reasoning_effort"
            } else {
                "thought_level"
            };
            assert_eq!(map[key], preset.rsplit('-').next().unwrap());
            let defaults = serde_json::from_value(json!({"enabled":true,"targets":[provider],
                "preferred":"auto","per_turn":4,"concurrent":1,(format!("{provider}_preset")):preset}))?;
            assert!(route_review::valid(&defaults));
        }
        Ok(())
    }
}
