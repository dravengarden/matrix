//! The caller supplies no raw model or effort. Only a preset chosen in the
//! person's settings can override the allowed child defaults.
use super::*;
use crate::preferences::{SessionPolicy, SessionRules};
use rusqlite::Transaction;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Preset {
    Astra,
    AstraLow,
    LunaLow,
    Neon,
    Helium,
    NeonLow,
    HeliumLow,
}

impl Preset {
    pub(super) fn kind(self) -> ProviderKind {
        match self {
            Self::Astra | Self::AstraLow | Self::LunaLow => ProviderKind::Codex,
            _ => ProviderKind::Antigravity,
        }
    }
    pub(super) fn apply(self, map: &mut serde_json::Map<String, Value>) {
        let (model, key, value) = match self {
            Self::Astra => ("gpt-6.3-astra", "reasoning_effort", "medium"),
            Self::LunaLow => ("gpt-6-luna", "reasoning_effort", "low"),
            Self::AstraLow => ("gpt-6.3-astra", "reasoning_effort", "low"),
            Self::NeonLow => ("gemini-4-neon", "thought_level", "low"),
            Self::HeliumLow => ("gemini-helium", "thought_level", "low"),
            Self::Neon => ("gemini-4-neon", "thought_level", "high"),
            Self::Helium => ("gemini-helium", "thought_level", "high"),
        };
        map.insert("model".into(), json!(model));
        map.insert(key.into(), json!(value));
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
    } else if enabled && provider == Some(ProviderKind::Antigravity) {
        // A personal Antigravity session can default to Claude. An agent
        // without a model choice gets a Gemini model at its lowest effort.
        Preset::NeonLow.apply(initial);
    }
    Ok(())
}

fn choice(r: Option<&SessionRules>, target: &str) -> Result<Option<Preset>> {
    let Some(r) = r else { return Ok(None) };
    let id = match target {
        "codex" => r.codex_preset.as_deref(),
        "antigravity" => r.antigravity_preset.as_deref(),
        _ => None,
    };
    id.map(|id| named(target, id)).transpose()
}

fn named(target: &str, id: &str) -> Result<Preset> {
    Ok(match (target, id) {
        ("codex", "astra-6-3-medium") => Preset::Astra,
        ("codex", "astra-6-3-low") => Preset::AstraLow,
        ("codex", "luna-6-low") => Preset::LunaLow,
        ("antigravity", "gemini-neon-low") => Preset::NeonLow,
        ("antigravity", "gemini-helium-low") => Preset::HeliumLow,
        ("antigravity", "gemini-neon-high") => Preset::Neon,
        ("antigravity", "gemini-helium-high") => Preset::Helium,
        _ => bail!("unsupported task preset"),
    })
}

// An explicit task must match every applicable owner restriction. No
// selection is permission to use the normal defaults only.
fn permitted(
    tx: &Transaction<'_>,
    session: &str,
    owner: &str,
    provider: &str,
    target: &str,
) -> Result<Option<String>> {
    let rules = session_tools::stored(tx, session)?.and_then(|r| r.rules);
    let settings = agent_defaults::read(tx, owner, provider)?.settings;
    let (local, global) = match target {
        "codex" => (
            rules.and_then(|r| r.codex_preset),
            settings.and_then(|s| s.codex_preset),
        ),
        "antigravity" => (
            rules.and_then(|r| r.antigravity_preset),
            settings.and_then(|s| s.antigravity_preset),
        ),
        _ => return Ok(None),
    };
    ensure!(
        local.is_none() || global.is_none() || local == global,
        calls::PresetDenied
    );
    Ok(local.or(global))
}

pub(super) fn requested(
    tx: &Transaction<'_>,
    session: &str,
    owner: &str,
    provider: &str,
    target: &str,
    request: Option<&str>,
) -> Result<Option<Preset>> {
    let pin = permitted(tx, session, owner, provider, target)?;
    ensure!(
        request.is_none() || request == pin.as_deref(),
        calls::PresetDenied
    );
    pin.map(|id| named(target, &id)).transpose()
}

impl Joined {
    pub(crate) fn task_presets(&self, session: &str) -> Result<String> {
        self.db.read_with(|tx| {
            let reg = Self::registration_in(tx, session)?.context("session")?;
            let Principal::Person(owner) = reg.owner else {
                bail!("person required")
            };
            let mut settings = agent_defaults::effective(tx, &owner, &reg.provider, 1)?;
            session_tools::narrow(tx, session, &reg.provider, &mut settings["calls"])?;
            let calls = &settings["calls"];
            let mut ids = vec![];
            for target in ["codex", "antigravity"] {
                if calls["enabled"] == true
                    && !self.person_only_account(target)
                    && calls["targets"]
                        .as_array()
                        .is_some_and(|ts| ts.iter().any(|t| t["agent"] == target))
                    && let Some(id) = match permitted(tx, session, &owner, &reg.provider, target) {
                        Err(e) if e.is::<calls::PresetDenied>() => None,
                        other => other?,
                    }
                    && named(target, &id).is_ok()
                {
                    ids.push(format!("{target} {id}"));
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
    for target in ["codex", "antigravity"] {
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
            ensure!(on, "unsupported task preset");
            ensure!(recent, session_tools::RECENT);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_call_never_inherits_the_personal_claude_default() -> Result<()> {
        let mut initial = serde_json::Map::new();
        models::complete(&mut initial);
        let worker = Some(ProviderKind::Antigravity);
        apply(None, true, worker, &mut initial)?;
        assert_eq!(initial["model"], "gemini-4-neon");
        assert_eq!(initial["thought_level"], "low");
        apply(Some(Preset::HeliumLow), true, worker, &mut initial)?;
        assert_eq!(initial["model"], "gemini-helium");
        assert!(apply(Some(Preset::LunaLow), true, worker, &mut initial).is_err());
        assert!(apply(Some(Preset::HeliumLow), false, worker, &mut initial).is_err());
        assert!(
            apply(
                Some(Preset::HeliumLow),
                true,
                Some(ProviderKind::Claude),
                &mut initial
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn explicit_tasks_recheck_owner_and_session_choices_together() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let tx = db.transaction()?;
        agent_defaults::install(&tx)?;
        let pick = |name: &str| requested(&tx, "n-a", "owner", "codex", "codex", Some(name));
        let medium = "astra-6-3-medium";
        let low = "astra-6-3-low";
        assert!(pick(low).is_err());
        let mut row = agent_defaults::read(&tx, "owner", "codex")?;
        row.settings = Some(crate::preferences::CallDefaults {
            codex_preset: Some(low.into()),
            antigravity_preset: None,
            enabled: true,
            targets: vec!["codex".into()],
            preferred: "auto".into(),
            concurrent: 1,
            per_turn: 4,
        });
        assert!(agent_defaults::change(&tx, "owner", row, 2, &["codex"], true)?.is_ok());
        assert!(matches!(pick(low)?, Some(Preset::AstraLow)));
        assert!(pick(medium).is_err());
        assert!(matches!(
            requested(&tx, "n-a", "owner", "codex", "codex", None)?,
            Some(Preset::AstraLow)
        ));
        // A conflicting session choice arriving before commit invalidates
        // the selection. Neither policy can widen the other.
        let rules = json!({"targets":["codex"],"codex_preset":medium});
        let policy =
            json!({"session":"n-a","provider":"codex","revision":1,"base":1,"rules":rules});
        tx.execute(
            "INSERT INTO service_session_tools VALUES('n-a',?)",
            [policy.to_string()],
        )?;
        assert!(pick(low).is_err());
        assert!(pick(medium).is_err());
        assert!(requested(&tx, "n-a", "owner", "codex", "codex", None).is_err());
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
