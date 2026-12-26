//! Test workers have no database path argument. The parent gives each a private
//! working directory, a single-use challenge and a fixed result vocabulary.
use std::{
    fs,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
};

use anyhow::{Result, ensure};

pub struct Step {
    pub root: PathBuf,
    pub home: PathBuf,
    pub floor: PathBuf,
    pub action: String,
    pub domain: String,
}

fn check_tree(dir: &Path) -> Result<()> {
    let owner = rustix::process::geteuid().as_raw();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let item = fs::symlink_metadata(&path)?;
        ensure!(
            item.uid() == owner && item.mode() & 0o777 == item.mode() & 0o700,
            "private files only"
        );
        if item.is_dir() {
            check_tree(&path)?;
        } else {
            ensure!(item.is_file() && item.nlink() == 1, "indirect file");
        }
    }
    Ok(())
}

impl Step {
    /// # Errors
    /// Refuse anything outside a challenged private scratch tree.
    pub fn take() -> Result<Self> {
        let root = std::env::current_dir()?;
        let parent = root.parent().ok_or_else(|| anyhow::anyhow!("no scratch"))?;
        ensure!(
            parent
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with("matrix-drill-")),
            "not a rehearsal"
        );
        for path in [parent, root.as_path()] {
            let meta = fs::symlink_metadata(path)?;
            ensure!(
                meta.uid() == rustix::process::geteuid().as_raw() && meta.mode() & 0o777 == 0o700,
                "private scratch only"
            );
        }
        let challenge = std::env::var("MATRIX_DRILL")?;
        let guard = root.join(".drill");
        ensure!(
            challenge.len() == 64 && fs::read_to_string(&guard)? == challenge,
            "not started by rehearsal"
        );
        ensure!(
            !root.to_string_lossy().contains(['?', '#', '%']),
            "not a database path"
        );
        check_tree(&root)?;
        fs::remove_file(guard)?;
        Ok(Self {
            home: root.join("ledger"),
            floor: root.join("floor"),
            root,
            action: std::env::var("MATRIX_DRILL_ACTION")?,
            domain: std::env::var("MATRIX_DRILL_DOMAIN")?,
        })
    }

    /// Stop at a durable boundary with the writer still alive. Only the parent
    /// kills this process and checks the signal, so a panic cannot count as a kill.
    ///
    /// # Panics
    /// A failed result publication must fail the worker before the kill barrier.
    pub fn done(&self, result: &'static str) -> ! {
        fs::write(self.root.join(".report"), result).unwrap();
        fs::rename(self.root.join(".report"), self.root.join(".done")).unwrap();
        loop {
            std::thread::park();
        }
    }
}

#[must_use]
pub fn belongs(providers: &[String], group: &str) -> bool {
    let has = |name| providers.iter().any(|p| p == name);
    let kind = if has("claude-code")
        || has("claude")
        || has("claude-deepseek")
        || has("matrix-pi-anthropic")
    {
        "claude"
    } else if providers.len() == 1 && has("codex") {
        "codex"
    } else if has("antigravity") {
        "antigravity"
    } else {
        "other"
    };
    kind == group
}

impl Step {
    /// # Errors
    /// The private list of moved sessions could not be saved.
    pub fn remember(&self, ids: &[String]) -> Result<()> {
        fs::write(self.roster()?, serde_json::to_vec(ids)?)?;
        Ok(())
    }

    /// # Errors
    /// The private list of moved sessions is missing or invalid.
    pub fn remembered(&self) -> Result<Vec<String>> {
        Ok(serde_json::from_slice(&fs::read(self.roster()?)?)?)
    }

    fn roster(&self) -> Result<PathBuf> {
        ensure!(
            self.domain
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c == b'-'),
            "bad group"
        );
        Ok(self.root.join(format!("roster-{}", self.domain)))
    }
}

/// Only fixed labels may cross the worker boundary. Never copy error text.
#[must_use]
pub fn outcome(error: &anyhow::Error) -> &'static str {
    use crate::store::ledger_place::{ANOTHER_MOVE, NO_WITNESS, OLDER_COPY};

    for cause in error.chain() {
        let detail = cause.to_string();
        let reason = detail
            .split_once(" lost: ")
            .map_or(detail.as_str(), |(_, why)| why);
        match reason {
            NO_WITNESS => return "Home ledger missing or replaced",
            ANOTHER_MOVE => return "Home belongs to another move",
            OLDER_COPY => return "restored Home needs review",
            "move the account registry first" | "account_registry must move before supply" => {
                return "account registry must move first";
            }
            "a watch is not over" => return "a watch is still open",
            "unobserved database" => return "database restore history unavailable",
            "restored records require review" => return "restored records need review",
            _ if reason.starts_with("missing transcript image ") => {
                return "transcript image missing";
            }
            _ => {}
        }
    }
    let message = format!("{error:#}");
    for (fragment, reason) in [
        ("must move before", "predecessor missing"),
        ("rollback_release", "reader floor"),
        ("in flight", "in flight"),
        ("transcript_stays", "ineligible transcript"),
        ("differ", "different"),
        ("generation", "generation mismatch"),
        ("unavailable", "unavailable"),
    ] {
        if message.contains(fragment) {
            return reason;
        }
    }
    "operation failed"
}
