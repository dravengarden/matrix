//! Runtime configuration handle and atomic file-polling watcher.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::watch;

use super::{Change, Config, FromValue, Key, RELOAD_POLL, Reload, Report, Scope, check_file};

/// The running process's view of its configuration. Live fields follow valid
/// file edits; restart fields keep their startup values; an invalid edit is
/// logged and ignored so a typo never changes running behaviour.
#[derive(Clone)]
pub struct Handle {
    current: Arc<parking_lot::RwLock<Arc<Config>>>,
    live_changes: watch::Sender<()>,
}

impl Handle {
    #[must_use]
    pub fn new(config: Config) -> Self {
        Self {
            current: Arc::new(parking_lot::RwLock::new(Arc::new(config))),
            live_changes: watch::channel(()).0,
        }
    }

    #[must_use]
    pub fn current(&self) -> Arc<Config> {
        Arc::clone(&self.current.read())
    }

    #[must_use]
    pub fn get<T: FromValue>(&self, key: &Key<T>) -> T {
        self.current.read().get(key)
    }

    /// Wake subscribers after effective live values change. Subscribers can
    /// read the latest snapshot, including when several edits arrive together.
    pub fn subscribe_live_changes(&self) -> watch::Receiver<()> {
        self.live_changes.subscribe()
    }

    /// Apply a newly read file's report. Returns the changes that were applied
    /// live and those that wait for a restart.
    pub fn reload(&self, report: &Report) -> Option<(Vec<Change>, Vec<Change>)> {
        let Some(next) = &report.config else {
            tracing::error!(
                scope = report.scope.as_str(),
                diagnostics = %report.render_text(),
                "ignoring invalid configuration edit; the running values are unchanged"
            );
            return None;
        };
        let mut guard = self.current.write();
        let changes = guard.changes(next);
        let (live, restart): (Vec<_>, Vec<_>) = changes
            .into_iter()
            .partition(|change| change.reload == Reload::Live);
        *guard = Arc::new(guard.with_live_fields_from(next));
        drop(guard);
        if !live.is_empty() {
            self.live_changes.send_replace(());
        }
        for change in &live {
            tracing::info!(scope = report.scope.as_str(), key = change.key,
                before = %change.before, after = %change.after, "configuration applied live");
        }
        for change in &restart {
            tracing::warn!(scope = report.scope.as_str(), key = change.key,
                after = %change.after, "configuration change waits for the next restart");
        }
        Some((live, restart))
    }

    /// Poll the file and apply valid changes. Polling, not inotify, keeps one
    /// behaviour on Linux and macOS Devices and survives atomic renames.
    #[must_use]
    pub fn watch(&self, scope: Scope, path: PathBuf) -> tokio::task::JoinHandle<()> {
        let handle = self.clone();
        tokio::spawn(async move {
            let mut last = fingerprint(&path);
            let mut tick = tokio::time::interval(RELOAD_POLL);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let now = fingerprint(&path);
                if now == last {
                    continue;
                }
                last = now;
                let report = check_file(scope, &path);
                handle.reload(&report);
            }
        })
    }
}

fn fingerprint(path: &Path) -> Option<(u64, u64, i64, i64)> {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::symlink_metadata(path).ok().map(|metadata| {
        (
            metadata.ino(),
            metadata.len(),
            metadata.mtime(),
            metadata.mtime_nsec(),
        )
    })
}
