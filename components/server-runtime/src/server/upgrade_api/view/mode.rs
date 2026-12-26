//! The host directory lock serializes mode commands across atomic replacements.
use super::*;
use crate::pack_release::Attempt;
use std::{
    fs::{self, File},
    io::Write,
    os::unix::fs::{MetadataExt, PermissionsExt},
};

pub(super) fn change(value: &str, reason: &str) -> Result<()> {
    ensure!(local_operator::uid() == 0, "root operator required");
    let path = Path::new(HOST_FILE);
    let dir = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("missing policy directory"))?;
    local_operator::require_root_path(dir)?;
    let lock = File::open(dir)?;
    lock.lock()?;
    let config = host()?.ok_or_else(|| anyhow::anyhow!("no view host configured"))?;
    apply(
        path,
        config,
        value,
        reason,
        local_operator::require_root_path,
    )
}

fn apply(
    path: &Path,
    mut config: Host,
    value: &str,
    reason: &str,
    trust: fn(&Path) -> Result<()>,
) -> Result<()> {
    ensure!(
        !reason.trim().is_empty() && reason.len() <= 1024,
        "supply a short mode reason"
    );
    let next: Mode = serde_json::from_value(Value::from(value))?;
    let old = match config.mode {
        Mode::Off => "off",
        Mode::Shadow => "shadow",
        Mode::Serve => "serve",
    };
    let intent = trust(&config.release_dir)
        .and_then(|()| Attempt::mode(&config.release_dir, reason, old, value));
    let mut audit = match intent {
        Ok(entry) => Some(entry),
        Err(error) if next == Mode::Off => {
            let _ = writeln!(
                std::io::stderr(),
                "mode {old} -> off: audit unavailable: {error:#}"
            );
            None
        }
        Err(error) => return Err(error),
    };
    config.mode = next;
    let mut replaced = false;
    let result = publish(path, &config, &mut replaced);
    if let Some(entry) = audit.as_mut() {
        entry.stage = "policy";
        let outcome = if result.is_ok() {
            "applied"
        } else if replaced {
            "uncertain"
        } else {
            "refused"
        };
        if let Err(error) = entry.end(outcome, &Value::Null) {
            if next != Mode::Off {
                return Err(error.context("check mode before retrying"));
            }
            let _ = writeln!(
                std::io::stderr(),
                "mode {old} -> off: outcome unavailable: {error:#}"
            );
        }
    }
    result
}

fn publish(path: &Path, config: &Host, replaced: &mut bool) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("missing policy directory"))?;
    let meta = fs::metadata(path)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(local_operator::encode_host_toml(config)?.as_bytes())?;
    std::os::unix::fs::chown(tmp.path(), None, Some(meta.gid()))?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(meta.mode() & 0o777))?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    *replaced = true;
    File::open(dir)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(dir: &Path, mode: Mode) -> Host {
        Host {
            mode,
            release_dir: dir.into(),
            public_key: "/pin".into(),
            workerd: "/worker".into(),
            floor: 42,
        }
    }

    #[test]
    fn view_release_mode_audits_both_directions_and_preserves_policy() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("policy");
        fs::write(
            &path,
            local_operator::encode_host_toml(&policy(tmp.path(), Mode::Off))?,
        )?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640))?;
        for (old, new, target) in [
            (Mode::Off, "serve", Mode::Serve),
            (Mode::Serve, "off", Mode::Off),
        ] {
            apply(&path, policy(tmp.path(), old), new, "compare", |_| Ok(()))?;
            assert_eq!(
                fs::read_to_string(&path)?,
                local_operator::encode_host_toml(&policy(tmp.path(), target))?
            );
            assert_eq!(fs::metadata(&path)?.mode() & 0o777, 0o640);
        }
        let mut changes = vec![];
        for entry in fs::read_dir(tmp.path())? {
            let file = entry?.path();
            if !file.extension().is_some_and(|ext| ext == "intent") {
                continue;
            }
            let intent: Value = serde_json::from_slice(&fs::read(&file)?)?;
            let outcome: Value =
                serde_json::from_slice(&fs::read(file.with_extension("outcome"))?)?;
            assert_eq!(intent["id"], outcome["id"]);
            assert_eq!(outcome["outcome"], "applied");
            assert_eq!(intent["action"], "mode");
            assert_eq!(intent["reason"], "compare");
            assert!(intent["started_ms"].is_u64());
            assert_eq!(intent["uid"], local_operator::uid());
            assert!(intent.get("login_uid").is_some());
            changes.push((intent["old_mode"].clone(), intent["new_mode"].clone()));
        }
        assert_eq!(changes.len(), 2);
        assert!(changes.contains(&("off".into(), "serve".into())));
        assert!(changes.contains(&("serve".into(), "off".into())));
        Ok(())
    }

    #[test]
    fn view_release_mode_off_survives_missing_audit_directory() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("policy");
        let missing = tmp.path().join("missing");
        let current = || policy(&missing, Mode::Serve);
        let bytes = local_operator::encode_host_toml(&current())?;
        fs::write(&path, &bytes)?;
        for new in ["serve", "shadow", "invalid"] {
            assert!(apply(&path, current(), new, "test", |_| Ok(())).is_err());
            assert_eq!(fs::read_to_string(&path)?, bytes);
        }
        apply(&path, current(), "off", "emergency", |_| Ok(()))?;
        assert_eq!(
            fs::read_to_string(&path)?,
            local_operator::encode_host_toml(&policy(&missing, Mode::Off))?
        );
        Ok(())
    }
}
