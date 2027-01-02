//! Confirm a selected mode before a prompt, including after restart.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

/// The modes of a released worker with its own names, narrowest first. The
/// number compares them between the providers: what a mode allows without
/// asking is allowed by every one with a higher number.
type Modes = &'static [(u8, &'static str, &'static str)];
const CODEX: Modes = &[
    (0, "read-only", "Read-only"),
    (3, "workspace-write", "Workspace access"),
    (4, "agent", "Auto review"),
    (FULL, "agent-full-access", "Full access"),
];
const ANTIGRAVITY: Modes = &[
    (0, "plan", "Plan"),
    (1, "default", "Default"),
    (2, "accept-edits", "Accept edits"),
    (4, "auto", "Auto"),
    (FULL, "bypassPermissions", "Bypass permissions"),
];
/// The first Matrix runs Claude without asking, so this is its default too.
const CLAUDE: Modes = &[
    (0, "plan", "Plan"),
    (1, "default", "Default"),
    (2, "acceptEdits", "Accept edits"),
    (4, "auto", "Auto"),
    (FULL, "bypassPermissions", "Bypass permissions"),
];
const GROK: Modes = &[
    (1, "default", "Default (Ask)"),
    (4, "auto", "Auto"),
    (FULL, "always-approve", "Always Approve"),
];
pub(super) fn wire_name<'a>(provider: &str, name: &'a str) -> &'a str {
    if provider == "grok" && name == OPTION {
        "permission_mode"
    } else if provider == "claude-code" && name == "reasoning_effort" {
        "effort"
    } else {
        name
    }
}
const FULL: u8 = 5;
pub(super) const OPTION: &str = "mode";

fn list(provider: &str) -> Option<Modes> {
    match provider {
        "codex" | "codex-deepseek" => Some(CODEX),
        "grok" => Some(GROK),
        "antigravity" => Some(ANTIGRAVITY),
        "claude-code" => Some(CLAUDE),
        _ => None,
    }
}

pub(super) fn rank(value: &Value) -> Result<u8> {
    CODEX
        .iter()
        .chain(ANTIGRAVITY)
        .chain(CLAUDE)
        .chain(GROK)
        .find(|(_, id, _)| value == id)
        .map(|(rank, ..)| *rank)
        .context("not accepted: unknown access mode")
}

/// For the creation form, in the same order.
pub(super) fn default_mode(provider: &str) -> &'static str {
    match provider {
        "grok" | "antigravity" => "default",
        "codex-deepseek" => "read-only",
        "claude-code" => "bypassPermissions",
        _ => "agent-full-access",
    }
}

pub(crate) fn offer(provider: &str) -> Option<Value> {
    let rows = list(provider)?.iter().map(|(_, id, name)| {
        let mut row = json!({"value":id,"name":name});
        if *id == default_mode(provider) {
            row["default"] = json!(true);
        }
        row
    });
    Some(rows.collect())
}

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    // The columns of service_options. An older service refuses a name it does
    // not know there, but ignores this table.
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_modes(
 session TEXT NOT NULL, name TEXT NOT NULL CHECK(name='mode'), initial TEXT, desired TEXT NOT NULL,
 revision INTEGER NOT NULL, sent TEXT, sent_revision INTEGER, after_seq INTEGER, PRIMARY KEY(session,name)
 ) STRICT;",
    )?;
    Ok(())
}

fn chosen(tx: &Transaction<'_>, session: &str) -> Result<Option<Value>> {
    let text: Option<String> = tx
        .kept_row(
            "SELECT desired FROM service_modes WHERE session=?",
            [session],
            |r| r.get(0),
        )
        .optional()?;
    Ok(text.map(|t| serde_json::from_str(&t)).transpose()?)
}

/// The mode option of the last worker, absent before its first report.
fn reported(tx: &Transaction<'_>, session: &str) -> Result<Option<Value>> {
    let reg = Joined::registration_in(tx, session)?;
    let id = wire_name(reg.as_ref().map_or("", |r| r.provider.as_str()), OPTION);
    Ok(
        summary::latest(tx, session, "config_options")?.and_then(|mut event| {
            event["options"]
                .as_array_mut()?
                .iter_mut()
                .find(|o| o["id"] == id)
                .map(Value::take)
        }),
    )
}

pub(super) fn offers(option: &Value, value: &Value) -> bool {
    option["options"]
        .as_array()
        .is_some_and(|list| list.iter().any(|o| o["value"] == *value))
}

pub(super) fn check(
    tx: &Transaction<'_>,
    session: &str,
    provider: &str,
    value: &Value,
) -> Result<()> {
    ensure!(
        list(provider).is_some_and(|modes| modes.iter().any(|(_, id, _)| value == id)),
        "not accepted: unknown access mode"
    );
    ensure!(
        reported(tx, session)?.is_none_or(|o| offers(&o, value)),
        "not accepted: the worker does not offer this access mode"
    );
    Ok(())
}

/// A running turn keeps its mode. New text for it would run in that one.
pub(super) fn changed(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    let Some(value) = chosen(tx, session)? else {
        return Ok(false);
    };
    Ok(reported(tx, session)?.is_none_or(|o| o["currentValue"] != value))
}

impl Joined {
    /// Only offers the choice. A stored mode is kept without it.
    pub(crate) fn with_modes(mut self, on: bool) -> Self {
        self.access_modes = on;
        self
    }
    fn modes(&self, reg: &Registration) -> Option<Modes> {
        list(match self.provider_kinds.get(&reg.digest)? {
            ProviderKind::Codex => "codex",
            ProviderKind::DeepSeek => &reg.provider,
            ProviderKind::Grok => "grok",
            ProviderKind::Antigravity => "antigravity",
            ProviderKind::Claude if self.own_claude(&reg.provider, Some(&reg.digest)) => {
                "claude-code"
            }
            ProviderKind::PiAnthropic | ProviderKind::PiOpenAi | ProviderKind::Claude => {
                return None;
            }
        })
    }
    fn has_modes(&self, reg: &Registration) -> bool {
        self.modes(reg).is_some()
    }
    pub(super) fn mode_option(&self, caller: &Principal, reg: &Registration) -> Result<String> {
        ensure!(
            self.access_modes,
            "not accepted: access modes are unavailable"
        );
        ensure!(
            caller.signed_in()
                && (caller == &reg.owner || matches!(reg.owner, Principal::Agent(_))),
            "person required"
        );
        self.check_provider(reg)?;
        ensure!(
            self.has_modes(reg),
            "not accepted: this provider has no access modes"
        );
        Ok(OPTION.into())
    }
    /// The mode of the next turn.
    pub(super) fn describe_mode(
        &self,
        tx: &Transaction<'_>,
        row: &mut Summary,
        reg: &Registration,
    ) -> Result<()> {
        if self.modes(reg).is_some() && self.access_modes {
            let mode = chosen(tx, &row.session)?;
            row.mode = Some(match mode {
                Some(value) => value.as_str().context("invalid stored mode")?.into(),
                None => default_mode(&reg.provider).into(),
            });
        }
        Ok(())
    }
    /// What this session may do without asking, as far as anybody knows.
    fn allowed_mode(&self, tx: &Transaction<'_>, s: &str, reg: &Registration) -> Result<u8> {
        let mut most = chosen(tx, s)?.map_or(Ok(FULL), |v| rank(&v))?;
        if self.has_modes(reg)
            && let Some(option) = reported(tx, s)?
        {
            most = most.min(rank(&option["currentValue"])?);
        }
        Ok(most)
    }

    /// Whether nothing of what this session does is asked about. Nobody knows it
    /// of a session without a chosen or reported mode, and then it is not so.
    pub(super) fn acts_freely(
        &self,
        tx: &Transaction<'_>,
        s: &str,
        reg: &Registration,
    ) -> Result<bool> {
        let known = chosen(tx, s)?.is_some() || self.has_modes(reg) && reported(tx, s)?.is_some();
        Ok(known && self.allowed_mode(tx, s, reg).is_ok_and(|most| most == FULL))
    }

    /// A session must not have a wider one do what it may not do itself.
    pub(super) fn wider_mode(
        &self,
        tx: &Transaction<'_>,
        target: &str,
        caller: &str,
        sender: &Registration,
    ) -> Result<bool> {
        let most = self.allowed_mode(tx, caller, sender)?;
        // Its worker may not have taken a narrower choice yet.
        Ok(most < FULL && chosen(tx, target)?.map_or(Ok(FULL), |v| rank(&v))? > most)
    }

    /// A session prompted by another one runs with no more than that one has:
    /// the narrower of its chosen mode and the one its turn runs with.
    pub(super) fn limit_mode(
        &self,
        tx: &Transaction<'_>,
        session: &str,
        reg: &Registration,
        caller: &Principal,
    ) -> Result<()> {
        let Principal::Agent(parent) = caller else {
            return Ok(());
        };
        let Some(source) = Self::registration_in(tx, parent)? else {
            return Ok(());
        };
        let most = self.allowed_mode(tx, parent, &source)?;
        if most == FULL {
            return Ok(());
        }
        let (_, widest, _) = self
            .modes(reg)
            .and_then(|m| m.iter().rfind(|(rank, ..)| *rank <= most))
            .context(
                "not accepted: this provider cannot keep the access mode of the calling session",
            )?;
        if chosen(tx, session)?.map_or(Ok(FULL), |v| rank(&v))? > most {
            tx.execute(
                "INSERT INTO service_modes(session,name,desired,revision) VALUES(?,'mode',?,1)
 ON CONFLICT(session,name) DO UPDATE SET desired=excluded.desired,revision=revision+1",
                (session, json!(widest).to_string()),
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn safe_provider_defaults() {
        for (id, mode) in [
            ("codex-deepseek", "read-only"),
            ("grok", "default"),
            ("codex", "agent-full-access"),
            ("claude-code", "bypassPermissions"),
        ] {
            let offered = offer(id).unwrap();
            assert_eq!(
                offered
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|row| row["default"] == true)
                    .map(|row| row["value"].as_str().unwrap())
                    .collect::<Vec<_>>(),
                [mode]
            );
        }
    }
    #[test]
    fn every_provider_has_a_mode_for_every_limit() {
        for modes in [CODEX, ANTIGRAVITY, CLAUDE] {
            assert!(modes.is_sorted_by(|a, b| a.0 < b.0));
            assert_eq!((modes[0].0, modes[modes.len() - 1].0), (0, FULL));
            for (rank_, id, _) in modes {
                assert_eq!(rank(&json!(id)).unwrap(), *rank_);
            }
        }
        // What asks before an edit lets no other session edit without asking.
        assert!(rank(&json!("default")).unwrap() < rank(&json!("workspace-write")).unwrap());
    }
}
