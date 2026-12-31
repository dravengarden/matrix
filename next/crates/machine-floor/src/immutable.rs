//! From components/machine/src/machine_floor/immutable.rs at 68e580ad7ad79c634f211474a3e522253b27a265.
use anyhow::{Result, ensure};
use std::path::{Path, PathBuf};
// Walk each link, including intermediate directories, before trusting the final store path.
#[cfg(unix)]
pub fn immutable_target(path: &Path) -> Result<PathBuf> {
    use std::{fs, os::unix::fs::MetadataExt, path::Component};
    ensure!(path.is_absolute(), "placement path must be absolute");
    let mut pending = path.to_path_buf();
    'resolve: for _ in 0..40 {
        let mut resolved = PathBuf::new();
        let mut parts = pending.components();
        while let Some(part) = parts.next() {
            if part == Component::ParentDir {
                resolved.pop();
                continue;
            }
            resolved.push(part);
            let meta = fs::symlink_metadata(&resolved)?;
            ensure!(meta.uid() == 0, "untrusted placement owner");
            if meta.is_symlink() {
                let link = fs::read_link(&resolved)?;
                resolved.pop();
                pending = resolved.join(link).join(parts.as_path());
                continue 'resolve;
            }
            // NixOS uses a sticky, group-writable store root. Only root can replace
            // its root-owned entries. All descendants must be immutable.
            let store = Path::new("/nix/store");
            let mode = meta.mode();
            ensure!(
                mode & 0o022 == 0 || (resolved == store && mode & 0o1002 == 0o1000),
                "writable placement path"
            );
            if resolved.starts_with(store) && resolved != store {
                ensure!(mode & 0o222 == 0, "mutable placement target");
            }
        }
        ensure!(
            resolved.starts_with("/nix/store") && resolved.is_file(),
            "expected immutable placement store file"
        );
        return Ok(resolved);
    }
    anyhow::bail!("too many placement links")
}

#[cfg(not(unix))]
pub fn immutable_target(_: &Path) -> Result<PathBuf> {
    anyhow::bail!("placement ownership unavailable")
}
