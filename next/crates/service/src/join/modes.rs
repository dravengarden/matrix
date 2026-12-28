//! What a worker may do without asking. A worker starts in the widest mode,
//! so a narrower choice is confirmed before every prompt, also after a
//! restart. No prompt leaves while the reported mode differs.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

/// The modes of the released Codex worker with its own names, narrowest first.
const MODES: [(&str, &str); 4] = [
    ("read-only", "Read-only"),
    ("workspace-write", "Workspace access"),
    ("agent", "Auto review"),
    ("agent-full-access", "Full access"),
];
/// The worker sets this mode itself at every start.
const DEFAULT: usize = MODES.len() - 1;
pub(super) const OPTION: &str = "mode";

pub(crate) fn device_offer() -> Value {
    json!([{"value":"default","name":"Default (Ask)"},{"value":"auto","name":"Auto"},{"value":"always-approve","name":"Always Approve","default":true}])
}
pub(super) fn wire_name<'a>(provider: &str, name: &'a str) -> &'a str {
    if provider == "grok" && name == OPTION {
        "permission_mode"
    } else {
        name
    }
}
fn rank(value: &Value) -> Result<usize> {
    MODES
        .iter()
        .position(|(id, _)| value == id)
        .context("not accepted: unknown access mode")
}

/// For the creation form, in the same order.
pub(crate) fn offer() -> Value {
    MODES
        .iter()
        .enumerate()
        .map(|(i, (id, name))| {
            let mut row = json!({"value":id,"name":name});
            if i == DEFAULT {
                row["default"] = json!(true);
            }
            row
        })
        .collect()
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
        .query_row(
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
    value: &Value,
    provider: &str,
) -> Result<()> {
    if provider == "grok" {
        ensure!(
            matches!(value.as_str(), Some("default" | "auto" | "always-approve")),
            "invalid permission mode"
        )
    } else {
        rank(value)?;
    }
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
    fn has_modes(&self, reg: &Registration) -> bool {
        matches!(
            self.provider_kinds.get(&reg.digest),
            Some(ProviderKind::Codex | ProviderKind::Grok)
        ) || (reg.provider == "codex-deepseek"
            && self.provider_kinds.get(&reg.digest) == Some(&ProviderKind::DeepSeek))
    }
    pub(super) fn mode_option(&self, caller: &Principal, reg: &Registration) -> Result<String> {
        ensure!(
            self.access_modes,
            "not accepted: access modes are unavailable"
        );
        ensure!(
            caller.signed_in() && (caller == &reg.owner || !reg.owner.signed_in()),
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
        if self.access_modes && self.has_modes(reg) {
            let mode = chosen(tx, &row.session)?;
            row.mode = Some(match mode {
                Some(value) => value.as_str().context("invalid stored mode")?.into(),
                None if reg.provider == "grok" => "always-approve".into(),
                None => MODES[DEFAULT].0.into(),
            });
        }
        Ok(())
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
        let mut most = chosen(tx, parent)?.map_or(Ok(DEFAULT), |v| rank(&v))?;
        if self.has_modes(&source)
            && let Some(option) = reported(tx, parent)?
        {
            most = most.min(rank(&option["currentValue"])?);
        }
        if most == DEFAULT {
            return Ok(());
        }
        ensure!(
            self.has_modes(reg),
            "not accepted: this provider cannot keep the access mode of the calling session"
        );
        if chosen(tx, session)?.map_or(Ok(DEFAULT), |v| rank(&v))? > most {
            tx.execute(
                "INSERT INTO service_modes(session,name,desired,revision) VALUES(?,'mode',?,1)
 ON CONFLICT(session,name) DO UPDATE SET desired=excluded.desired,revision=revision+1",
                (session, json!(MODES[most].0).to_string()),
            )?;
        }
        Ok(())
    }
}
