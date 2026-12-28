//! Directory preferences only. They grant no placement or account rights.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS service_folder_defaults(folder TEXT PRIMARY KEY,settings TEXT NOT NULL) STRICT;")?;
    Ok(())
}

fn valid(setting: &FolderSetting) -> bool {
    let Some(value) = setting.value.as_deref() else {
        return true;
    };
    if value.chars().any(char::is_control) {
        return false;
    }
    if setting.field == DefaultField::ReviewDirectory {
        let parts: Vec<_> = value.split("::").collect();
        return parts.iter().all(|p| !p.is_empty())
            && matches!(
                parts.as_slice(),
                ["project"] | ["workspace", _, _] | ["session", _] | ["worktree", _, _, _]
            );
    }
    value.len() <= 256
        && match setting.field {
            DefaultField::Machine | DefaultField::RuntimeMachine => value != "local",
            DefaultField::Preset => value
                .split_once('/')
                .is_some_and(|(p, s)| !p.is_empty() && !s.is_empty()),
            DefaultField::LanguageServers => matches!(value, "on" | "off"),
            _ => true,
        }
}

pub(super) fn read(tx: &Transaction<'_>, id: &str) -> Result<Option<FolderSettings>> {
    let raw: Option<String> = tx
        .query_row(
            "SELECT settings FROM service_folder_defaults WHERE folder=?",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(raw) = raw else { return Ok(None) };
    let settings: FolderSettings = serde_json::from_str(&raw)?;
    ensure!(
        settings.len() <= 8 && settings.iter().all(valid),
        "invalid stored folder defaults"
    );
    Ok(Some(settings))
}

pub(super) fn update(
    tx: &Transaction<'_>,
    id: &str,
    values: &[FolderSetting],
    inherit: &[DefaultField],
    enabled: bool,
) -> Result<()> {
    ensure!(enabled, "not accepted: folder defaults unavailable");
    let mut settings = read(tx, id)?.unwrap_or_default();
    settings.retain(|s| !inherit.contains(&s.field) && !values.iter().any(|v| v.field == s.field));
    for setting in values {
        ensure!(
            valid(setting)
                && !inherit.contains(&setting.field)
                && !settings.iter().any(|s| s.field == setting.field),
            "not accepted: invalid folder default"
        );
        settings.push(setting.clone());
    }
    tx.execute(
        "INSERT OR REPLACE INTO service_folder_defaults VALUES(?,?)",
        (id, serde_json::to_string(&settings)?),
    )?;
    Ok(())
}
