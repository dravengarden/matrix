//! The everyday values of the old service file, `matrix-service.toml`, read
//! while running. They can only lower what the release and service.json allow.
use super::calls::Policy;
use anyhow::{Context as _, Result};
use matrix_config::{Config, Handle, Key, Scope, Source, schema as keys};
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub(crate) struct Everyday(Handle, Option<PathBuf>);

impl Default for Everyday {
    fn default() -> Self {
        Self(Handle::new(Config::defaults(Scope::Service)), None)
    }
}

/// Beside the ledger, as in the data directory of the old service.
fn path(ledger: &Path) -> PathBuf {
    Scope::Service.path_in(ledger.parent().unwrap_or(ledger))
}

impl Everyday {
    /// A missing file is the default. An invalid one refuses the start.
    pub(super) fn read(ledger: &Path) -> Result<Self> {
        let path = path(ledger);
        let file = matrix_config::load(Scope::Service, &path)?;
        Ok(Self(Handle::new(file), Some(path)))
    }
    pub(super) fn watch(&self, ledger: &Path) {
        drop(self.0.watch(Scope::Service, path(ledger)));
    }
    pub(crate) fn handle(&self) -> Handle {
        self.0.clone()
    }
    /// The file itself, not what of it is in effect now. It may wait for the
    /// lock of another writer, so never ask on the network thread.
    pub(crate) fn saved(&self) -> Result<serde_json::Value> {
        let path = self.1.as_deref().context("no Service file")?;
        matrix_config::editable(Scope::Service, path)
    }
    /// Change the file if it is still `expected`. `allowed` is asked again
    /// just before the new file takes the place of the old one.
    pub(crate) fn save(
        &self,
        expected: &str,
        changes: &serde_json::Value,
        allowed: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let path = self.1.as_deref().context("no Service file")?;
        matrix_config::patch_checked(Scope::Service, path, expected, changes, allowed)?;
        Ok(())
    }
    fn least(&self, key: &Key<i64>, reviewed: u32) -> u32 {
        let file = self.0.current();
        if file.source(key.path) != Some(Source::File) {
            return reviewed;
        }
        reviewed.min(file.get(key).try_into().unwrap_or(u32::MAX))
    }
    /// The authority always takes the lower one of these and the reviewed limits.
    pub(super) fn account(&self) -> account_authority::Extra {
        account_authority::Extra {
            limits: Some(account_authority::Limits {
                sessions_at_once: self.least(&keys::ACCOUNT_MAX_SESSIONS, u32::MAX),
                turns_at_once: self.least(&keys::ACCOUNT_MAX_TURNS, u32::MAX),
                starts_per_hour: self.least(&keys::ACCOUNT_MAX_STARTS_PER_HOUR, u32::MAX),
                sessions_kept: u32::MAX,
            }),
            ..Default::default()
        }
    }
    pub(super) fn open_calls(&self, reviewed: u32) -> u32 {
        self.least(&keys::CALLS_MAX_ACTIVE_PER_PARENT, reviewed)
    }
    pub(super) fn calls(&self, mut policy: Policy) -> Policy {
        let l = &mut policy.limits;
        l.open = self.open_calls(l.open);
        l.children = self.least(&keys::CALLS_MAX_CHILDREN_PER_PARENT, l.children);
        l.hourly = self.least(&keys::CALLS_MAX_PER_HOUR_PER_PARENT, l.hourly);
        l.total_hourly = self.least(&keys::CALLS_MAX_PER_HOUR, l.total_hourly);
        policy
    }
}

/// The framework reports through `tracing`: a change that took effect and an
/// edit that was ignored. Nothing else of the service uses it.
pub(super) fn report() {
    use tracing_subscriber::{Layer, filter, fmt, layer::SubscriberExt, util::SubscriberInitExt};
    let only = filter::Targets::new().with_target("matrix_config", filter::LevelFilter::INFO);
    let lines = fmt::layer()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .without_time()
        .with_filter(only);
    let _ = tracing_subscriber::registry().with(lines).try_init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_only_lowers_the_call_limits() -> Result<()> {
        let root = tempfile::tempdir()?;
        let ledger = root.path().join("ledger");
        let policy: Policy = serde_json::from_value(serde_json::json!({"mode":"tasks"}))?;
        let before = policy.limits;
        let now = Everyday::read(&ledger)?.calls(policy).limits;
        assert_eq!(
            (now.open, now.children, now.hourly, now.total_hourly),
            (
                before.open,
                before.children,
                before.hourly,
                before.total_hourly
            )
        );
        std::fs::create_dir(root.path().join("config"))?;
        let file = root.path().join("config/matrix-service.toml");
        let write = |text: &str| std::fs::write(&file, format!("schema = 1\n{text}"));
        write("[calls]\nmax_active_per_parent = 2\nmax_per_hour = 1024\n")?;
        let now = Everyday::read(&ledger)?.calls(policy).limits;
        assert_eq!(
            (now.open, now.total_hourly),
            (2, before.total_hourly.min(1024))
        );
        write("[calls]\nmax_active_per_parent = 4\n")?;
        assert!(Everyday::read(&ledger).is_err());
        Ok(())
    }
}
