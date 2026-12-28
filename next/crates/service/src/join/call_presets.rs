//! The caller supplies no model or effort. Only a preset chosen in the
//! person's session settings may override the child worker's initial values.
use super::*;
use crate::preferences::{SessionPolicy, SessionRules};
use rusqlite::Transaction;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Preset {
    Astra,
    Neon,
    Helium,
}

impl Preset {
    pub(super) fn kind(self) -> ProviderKind {
        match self {
            Self::Astra => ProviderKind::Codex,
            _ => ProviderKind::Antigravity,
        }
    }
    pub(super) fn apply(self, map: &mut serde_json::Map<String, Value>) {
        let (model, key, value) = match self {
            Self::Astra => ("gpt-6.3-astra", "reasoning_effort", "medium"),
            Self::Neon => ("gemini-4-neon", "thought_level", "high"),
            Self::Helium => ("gemini-helium", "thought_level", "high"),
        };
        map.insert("model".into(), json!(model));
        map.insert(key.into(), json!(value));
    }
}

fn choice(r: Option<&SessionRules>, target: &str) -> Result<Option<Preset>> {
    let Some(r) = r else { return Ok(None) };
    Ok(match target {
        "codex" => match r.codex_preset.as_deref() {
            Some("astra-6-3-medium") => Some(Preset::Astra),
            None => None,
            _ => bail!("unsupported Codex preset"),
        },
        "antigravity" => match r.antigravity_preset.as_deref() {
            Some("gemini-neon-high") => Some(Preset::Neon),
            Some("gemini-helium-high") => Some(Preset::Helium),
            None => None,
            _ => bail!("unsupported Antigravity preset"),
        },
        _ => None,
    })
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
        ensure!(
            preset == choice(before.rules.as_ref(), target)? || (on && recent),
            "recent sign-in required"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_person_selected_provider_presets_and_fresh_resets() -> Result<()> {
        let before: SessionPolicy = serde_json::from_value(
            json!({"session":"n-x","provider":"codex","revision":0,"base":0}),
        )?;
        for (provider, preset, model) in [
            ("codex", "astra-6-3-medium", "gpt-6.3-astra"),
            ("antigravity", "gemini-neon-high", "gemini-4-neon"),
            ("antigravity", "gemini-helium-high", "gemini-helium"),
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
        }
        Ok(())
    }
}
