//! The move of the sign-ins on a copy, for a restore drill. A Service in use moves
//! them at a start and at the request of its owner, never with this.
//!
//! Everything is checked before the first write. The strongest check is the mark of
//! a backup: a copy has it, and a file that a Controller has opened never does.

use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};

use super::file::AuthFile;
use crate::core_security::ControllerLock;
use crate::file_origin::is_backup;
use crate::plugin_dir::PluginDir;
use crate::store::Store;

/// Move the sign-ins of the copy `main` into `auth.sqlite3` beside it, as a start
/// would after its migrations. `home` is the state directory of the restored Home.
/// Nothing at or below one of the `live` directories is touched.
///
/// Returns how many rows each table has, all equal in both files.
///
/// # Errors
/// When the copy could be in use, or when the move fails. No error has a row in it.
pub async fn move_a_copy(
    main: &Path,
    home: &Path,
    live: &[PathBuf],
) -> Result<Vec<(&'static str, u64)>> {
    let file = std::fs::symlink_metadata(main).context("looking for the main Store")?;
    ensure!(file.is_file(), "the main Store is a link or no plain file");
    ensure!(file.nlink() == 1, "the main Store has another name as well");
    private(&file)?;
    let dir = main.parent().context("the main Store has no directory")?;
    let dir = directory(dir, live)?;
    let home = directory(home, live)?;
    let main = dir.join(main.file_name().context("the main Store has no name")?);
    ensure!(
        is_backup(&main)?,
        "the main Store has no mark of a backup, so it can be the one in use"
    );
    ensure!(
        std::fs::symlink_metadata(dir.join("auth.sqlite3"))
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound),
        "there is an auth.sqlite3 already"
    );
    // Also against a Controller that starts now.
    let _lock = ControllerLock::acquire(&PluginDir::open(&dir)?)?;

    let url = format!("sqlite://{}", main.display());
    let store = Store::connect(&url, dir.join("artifacts")).await?;
    store.observe_origin(home).await?;
    store.migrate().await?;
    let origins = std::sync::Arc::clone(store.origins());
    drop(store);
    let moved = move || AuthFile::beside(&main, &origins).relocate();
    tokio::task::spawn_blocking(moved).await?
}

fn private(file: &std::fs::Metadata) -> Result<()> {
    ensure!(
        file.uid() == rustix::process::geteuid().as_raw()
            && file.mode() & 0o777 == file.mode() & 0o700,
        "the copy is not private to this user"
    );
    Ok(())
}

/// The real path of a private directory that is none of the `live` ones and in none
/// of them, under whatever name.
fn directory(path: &Path, live: &[PathBuf]) -> Result<PathBuf> {
    let path = path
        .canonicalize()
        .with_context(|| format!("looking for {}", path.display()))?;
    let found = std::fs::metadata(&path)?;
    ensure!(found.is_dir(), "{} is no directory", path.display());
    private(&found)?;
    for live in live {
        let at = match live.canonicalize() {
            Ok(at) => at,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error).context("looking for the live directories"),
        };
        ensure!(
            !is_below(&path, &std::fs::metadata(&at)?)?,
            "{} is where a Service keeps live data",
            path.display()
        );
        // Nor one that contains live data.
        ensure!(
            !at.starts_with(&path),
            "{} has live data below it",
            path.display()
        );
    }
    Ok(path)
}

/// Whether `path` is this directory or below it. By device and inode, which are the
/// same behind a bind mount as well.
fn is_below(path: &Path, dir: &std::fs::Metadata) -> std::io::Result<bool> {
    for above in path.ancestors() {
        let above = std::fs::metadata(above)?;
        if (above.dev(), above.ino()) == (dir.dev(), dir.ino()) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
#[path = "drill_tests.rs"]
mod tests;
