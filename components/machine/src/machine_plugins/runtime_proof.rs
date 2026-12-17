//! Proof that an installed runtime still equals its signed artifacts, and the
//! one view that reports what is installed before that proof exists.
//!
//! The first comparison per process decompresses and hashes whole runtimes,
//! more than a minute of work on a Machine with many Plugins. The Controller
//! hello must not wait for it: until the hello arrives the Machine is offline
//! and every prompt for it is held.

use super::*;

/// One lock per runtime, so concurrent callers share a single comparison.
pub(super) type Checks = std::sync::Arc<
    parking_lot::Mutex<std::collections::HashMap<String, std::sync::Arc<parking_lot::Mutex<()>>>>,
>;

/// What is installed, read from signed contracts without comparing runtime
/// bytes. It exposes observations only: launches, probes and installation use
/// the store itself, which always compares.
pub struct HelloView(MachinePluginStore);

impl HelloView {
    pub(super) fn inventory(&self) -> Result<Vec<PluginInventory>> {
        self.0.inventory()
    }

    /// The installed browser runtime, for its capability only. Starting an
    /// instance resolves the plan again from the store.
    pub fn machine_browser_runtime(
        &self,
    ) -> Result<Option<machine_browser::MachineBrowserRuntimePlan>> {
        self.0.machine_browser_runtime()
    }
}

impl MachinePluginStore {
    pub fn hello_view(&self) -> HelloView {
        let mut store = self.clone();
        store.signed_contract_only = true;
        HelloView(store)
    }

    /// Compare every active runtime without holding the lifecycle guard, so
    /// launches and installs proceed meanwhile. A failure is only logged: a
    /// launch of that Plugin repeats the comparison and is refused.
    pub(super) fn prove_active_runtimes(&self) -> Result<()> {
        if !self.root.exists() {
            return Ok(());
        }
        for entry in fs::read_dir(&self.root).context("reading Provider store")? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let plugin = entry.file_name().to_string_lossy().into_owned();
            if let Err(error) = self.inventory_one(&plugin) {
                tracing::warn!(%plugin, error = %format!("{error:#}"), "installed Plugin runtime could not be proven");
            }
        }
        Ok(())
    }

    /// Integrity check for an already-installed runtime on the launch path.
    ///
    /// The first check per process decompresses and hashes everything. After
    /// it passes, the inode/size/mtime/ctime stamp of every entry is retained;
    /// a later check whose stamp is identical skips the full comparison.
    pub(super) fn retained_runtime_matches(
        &self,
        content: &Path,
        artifacts: &PlatformRuntimeArtifacts,
        metadata: &InstalledRuntimeMetadata,
    ) -> Result<bool> {
        if self.signed_contract_only {
            return Ok(true);
        }
        self.retained_runtime_matches_settled(
            content,
            artifacts,
            metadata,
            SystemTime::now() - RUNTIME_STAMP_SETTLE,
        )
    }

    pub(super) fn retained_runtime_matches_settled(
        &self,
        content: &Path,
        artifacts: &PlatformRuntimeArtifacts,
        metadata: &InstalledRuntimeMetadata,
        settled_before: SystemTime,
    ) -> Result<bool> {
        let key = format!(
            "{}\n{}",
            content.display(),
            serde_json::to_string(artifacts)?
        );
        let check =
            std::sync::Arc::clone(self.runtime_checks.lock().entry(key.clone()).or_default());
        let _check = check.lock();
        // Taken after the wait: the previous holder's proof must match now.
        let before = runtime_stamp(&content.join("runtime"))?;
        if self.runtime_proofs.lock().get(&key) == Some(&before) {
            return Ok(true);
        }
        #[cfg(test)]
        self.runtime_full_comparisons
            .fetch_add(1, Ordering::Relaxed);
        let started = Instant::now();
        let matches = installed_runtime_matches(content, artifacts, metadata)?;
        tracing::info!(
            content = %content.display(),
            matches,
            full_comparison_ms = started.elapsed().as_millis(),
            "retained runtime compared against signed artifacts"
        );
        if matches {
            // A write during the comparison, or a write in the same coarse
            // timestamp tick as the stamp, must never be remembered as proven.
            let after = runtime_stamp(&content.join("runtime"))?;
            let settled = after.iter().all(|entry| entry.changed < settled_before);
            if after == before && settled {
                self.runtime_proofs.lock().insert(key, after);
            } else {
                self.runtime_proofs.lock().remove(&key);
            }
        } else {
            self.runtime_proofs.lock().remove(&key);
        }
        Ok(matches)
    }
}
